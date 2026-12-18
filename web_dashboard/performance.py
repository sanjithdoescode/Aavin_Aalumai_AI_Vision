"""Frame handoff and bounded timing samples for the inspection pipeline."""

from collections import defaultdict, deque
from dataclasses import dataclass
from threading import Condition, Lock
import time
from typing import Optional

import cv2
import numpy as np


@dataclass(frozen=True)
class CapturedFrame:
    # The producer publishes a new array for each frame. Consumers treat it as read-only.
    image: np.ndarray
    captured_at: float
    sequence: int
    epoch: int = 0
    hq_image: Optional[np.ndarray] = None


def read_bgr_frame(stream, width, height):
    """Read straight into the owned array that is published to the consumer."""
    image = np.empty((height, width, 3), dtype=np.uint8)
    view = memoryview(image).cast("B")
    offset = 0
    while offset < len(view):
        length = stream.readinto(view[offset:])
        if not length:
            return None
        offset += length
    return image


class LatestFrame:
    """Publish one live frame and wake a consumer only when it changes."""

    def __init__(self):
        self._condition = Condition()
        self._frame = None
        self._sequence = 0
        self._epoch = 0
        self._closed = False

    def publish(self, image, captured_at, hq_image: Optional[np.ndarray] = None):
        with self._condition:
            if self._closed:
                return
            self._sequence += 1
            self._frame = CapturedFrame(image, captured_at, self._sequence, self._epoch, hq_image=hq_image)
            self._condition.notify_all()

    def reconnect(self):
        with self._condition:
            self._epoch += 1
            self._frame = None

    def wait(self, after, timeout=0.25):
        with self._condition:
            self._condition.wait_for(
                lambda: self._closed or (self._frame is not None and self._frame.sequence > after),
                timeout=timeout,
            )
            if not self._closed and self._frame is not None and self._frame.sequence > after:
                return self._frame
            return None

    def close(self):
        with self._condition:
            self._closed = True
            self._condition.notify_all()


class PipelineTimings:
    def __init__(self):
        self._lock = Lock()
        self._samples = defaultdict(lambda: deque(maxlen=240))

    def record(self, stage, started_at, ended_at=None):
        end = time.perf_counter() if ended_at is None else ended_at
        with self._lock:
            self._samples[stage].append((end - started_at) * 1000)

    def snapshot(self):
        with self._lock:
            samples = {stage: list(values) for stage, values in self._samples.items()}
        result = {}
        for stage, values in samples.items():
            p50, p95 = np.percentile(values, [50, 95])
            result[stage] = {"p50": round(float(p50), 2), "p95": round(float(p95), 2), "samples": len(values)}
        return result


class BoundGpuInference:
    """Single-frame TensorRT I/O on the same CUDA stream as preprocessing."""

    def __init__(self, torch, session, stream, input_name, height, width, run_options):
        self.torch = torch
        self.session = session
        self.stream = stream
        self.run_options = run_options
        self.height = height
        self.width = width
        with torch.cuda.stream(stream):
            self.mean = torch.tensor([0.485, 0.456, 0.406], device="cuda").view(1, 3, 1, 1)
            self.std = torch.tensor([0.229, 0.224, 0.225], device="cuda").view(1, 3, 1, 1)
            self.input = torch.empty((1, 3, height, width), device="cuda", dtype=torch.float32)
            self.resized = torch.empty_like(self.input, memory_format=torch.channels_last)
            self.binding = session.io_binding()
            self._bind(self.binding.bind_input, input_name, self.input)
            self.outputs = []
            self.host_outputs = []
            for output in session.get_outputs():
                if output.type != "tensor(float)" or any(not isinstance(size, int) for size in output.shape):
                    raise ValueError(f"GPU binding needs fixed float32 output arrays: {output.name}")
                device = torch.empty(tuple(output.shape), device="cuda", dtype=torch.float32)
                self._bind(self.binding.bind_output, output.name, device)
                self.outputs.append(device)
                self.host_outputs.append(torch.empty_like(device, device="cpu", pin_memory=True))
        self._frame_buffers = {}

    @staticmethod
    def _bind(bind, name, tensor):
        bind(name, "cuda", tensor.device.index, np.float32, tuple(tensor.shape), tensor.data_ptr())

    def _get_frame_buffers(self, shape):
        torch = self.torch
        bufs = self._frame_buffers.get(shape)
        if bufs is None:
            if len(self._frame_buffers) >= 4:
                self._frame_buffers.clear()
            host_frame = torch.empty(shape, dtype=torch.uint8, pin_memory=True)
            device_frame = torch.empty_like(host_frame, device="cuda")
            float_frame = torch.empty_like(device_frame, dtype=torch.float32)
            bufs = (host_frame, device_frame, float_frame)
            self._frame_buffers[shape] = bufs
        return bufs

    def run(self, image, *, bgr=False):
        torch = self.torch
        with torch.cuda.stream(self.stream):
            host_frame, device_frame, float_frame = self._get_frame_buffers(tuple(image.shape))
            host = host_frame.numpy()
            np.copyto(host, image)
            device_frame.copy_(host_frame, non_blocking=True)
            src = device_frame.flip(2) if bgr else device_frame
            float_frame.copy_(src).mul_(1.0 / 255.0)
            pixels = float_frame.permute(2, 0, 1).unsqueeze(0)
            torch.ops.aten.upsample_bilinear2d.out(
                pixels, [self.height, self.width], False, out=self.resized,
            )
            self.input.copy_(self.resized)
            self.input.sub_(self.mean).div_(self.std)
            self.session.run_with_iobinding(self.binding, self.run_options)
            for host_out, device_out in zip(self.host_outputs, self.outputs):
                host_out.copy_(device_out, non_blocking=True)
        self.stream.synchronize()
        return [output.numpy() for output in self.host_outputs]


class CudaNv12ToBgrConverter:
    """Convert NV12 video frames to contiguous BGR uint8 arrays on CUDA."""

    def __init__(self, torch, width: int, height: int):
        self.torch = torch
        self.width = width
        self.height = height
        self.stream = torch.cuda.Stream(device=0)
        with torch.cuda.stream(self.stream):
            self.host_y = torch.empty((height, width), dtype=torch.uint8, pin_memory=True)
            self.host_uv = torch.empty((height // 2, width // 2, 2), dtype=torch.uint8, pin_memory=True)
            self.host_bgr = torch.empty((height, width, 3), dtype=torch.uint8, pin_memory=True)
            self.dev_y = torch.empty((height, width), dtype=torch.uint8, device="cuda")
            self.dev_uv = torch.empty((height // 2, width // 2, 2), dtype=torch.uint8, device="cuda")
            self.dev_uv_f = torch.empty((1, 2, height // 2, width // 2), dtype=torch.float32, device="cuda")
            self.dev_uv_up = torch.empty((1, 2, height, width), dtype=torch.float32, device="cuda")
            self.dev_yuv = torch.empty((height, width, 3), dtype=torch.float32, device="cuda")
            # BT.601 studio-swing (MPEG/limited range) and JPEG/full-range YUV -> BGR matrices
            self.mat_limited = torch.tensor(
                [
                    [1.16438356, 2.01723214, 0.0],
                    [1.16438356, -0.39176229, -0.81296765],
                    [1.16438356, 0.0, 1.59602679],
                ],
                device="cuda",
                dtype=torch.float32,
            ).t().contiguous()
            self.offset_limited = torch.tensor([16.0, 128.0, 128.0], device="cuda", dtype=torch.float32)
            self.mat_full = torch.tensor(
                [
                    [1.0, 1.772, 0.0],
                    [1.0, -0.344136, -0.714136],
                    [1.0, 0.0, 1.402],
                ],
                device="cuda",
                dtype=torch.float32,
            ).t().contiguous()
            self.offset_full = torch.tensor([0.0, 128.0, 128.0], device="cuda", dtype=torch.float32)

    def convert(self, y_plane: np.ndarray, uv_plane: np.ndarray, *, full_range: bool = False) -> np.ndarray:
        """Upload NV12 Y and interleaved UV planes, upsample chroma + convert to BGR on CUDA."""
        torch = self.torch
        mat = self.mat_full if full_range else self.mat_limited
        offset = self.offset_full if full_range else self.offset_limited
        with torch.inference_mode(), torch.cuda.stream(self.stream):
            np.copyto(self.host_y.numpy(), y_plane)
            np.copyto(self.host_uv.numpy(), uv_plane)
            self.dev_y.copy_(self.host_y, non_blocking=True)
            self.dev_uv.copy_(self.host_uv, non_blocking=True)
            self.dev_uv_f[0].copy_(self.dev_uv.permute(2, 0, 1))
            torch.ops.aten.upsample_bilinear2d.out(
                self.dev_uv_f, [self.height, self.width], False, out=self.dev_uv_up,
            )
            self.dev_yuv[..., 0].copy_(self.dev_y)
            self.dev_yuv[..., 1:3].copy_(self.dev_uv_up[0].permute(1, 2, 0))
            flat = self.dev_yuv.view(-1, 3) - offset
            bgr_dev = torch.matmul(flat, mat).clamp_(0, 255).to(torch.uint8).view(self.height, self.width, 3)
            self.host_bgr.copy_(bgr_dev, non_blocking=True)
        self.stream.synchronize()
        return self.host_bgr.numpy().copy()

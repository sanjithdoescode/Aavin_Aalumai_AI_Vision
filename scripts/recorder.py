"""Record one RTSP connection. The launcher owns the lock and reconnect loop."""

import os
from pathlib import Path
import shutil
import signal
import sys
import time


def enforce_limits(base: Path, cap: int, reserve: int, live: Path | None) -> bool:
    """Return False if even deleting every closed segment cannot restore space."""
    total = 0
    candidates = []
    for path in base.rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        st = path.stat()
        total += st.st_size
        if path.suffix == ".mkv" and path != live:
            candidates.append((st.st_mtime_ns, path, st.st_size))
    if total - sum(size for _, _, size in candidates) > cap:
        print("Active recording and non-media files alone exceed quota.", file=sys.stderr)
        return False
    for _, path, size in sorted(candidates):
        if total <= cap and shutil.disk_usage(base).free >= reserve:
            return True
        # The muxer may have opened the next fragment since the last bus message.
        opened = False
        for fd in Path("/proc/self/fd").iterdir():
            try:
                if os.path.samefile(fd, path):
                    opened = True
                    break
            except FileNotFoundError:
                continue  # A descriptor closed while enumerating.
        if opened:
            continue
        path.unlink()
        total -= size
    return total <= cap and shutil.disk_usage(base).free >= reserve


def finalize(pipeline, bus, gst, prior: int) -> int:
    """A clean stop requires both EOS acceptance and bus confirmation."""
    deadline = time.monotonic() + 5
    reason = "rejected"
    if pipeline.send_event(gst.Event.new_eos()):
        remaining = max(0, deadline - time.monotonic())
        message = bus.timed_pop_filtered(
            int(remaining * gst.SECOND), gst.MessageType.EOS | gst.MessageType.ERROR
        )
        if message is not None and message.type == gst.MessageType.EOS:
            return prior
        reason = "timeout" if message is None else "pipeline error"
    print(f"Recording EOS failed ({reason}).", file=sys.stderr)
    return prior or 3


def record(pattern: Path, seconds: int, cap: int, reserve: int) -> int:
    import gi
    gi.require_version("Gst", "1.0")
    from gi.repository import Gst

    Gst.init(None)
    # Set the URL as a property, keeping credentials out of argv and graph syntax.
    pipeline = Gst.parse_launch(
        "rtspsrc name=camera protocols=tcp latency=200 ! rtph265depay ! "
        "h265parse config-interval=-1 ! splitmuxsink name=segments muxer=matroskamux"
    )
    pipeline.get_by_name("camera").set_property("location", sys.stdin.readline().rstrip("\n"))
    sink = pipeline.get_by_name("segments")
    sink.set_property("location", str(pattern))
    sink.set_property("max-size-time", seconds * Gst.SECOND)
    bus = pipeline.get_bus()
    stopping = False

    def stop(*_args):
        nonlocal stopping
        stopping = True

    signal.signal(signal.SIGINT, stop)
    signal.signal(signal.SIGTERM, stop)
    base = pattern.parent.parent
    live = None
    next_check = time.monotonic() + 5
    result = 0
    try:
        if not enforce_limits(base, cap, reserve, None):
            return 2
        if pipeline.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            return 1
        while not stopping:
            msg = bus.timed_pop_filtered(250 * Gst.MSECOND,
                Gst.MessageType.ERROR | Gst.MessageType.EOS | Gst.MessageType.ELEMENT)
            if msg:
                if msg.type in (Gst.MessageType.ERROR, Gst.MessageType.EOS):
                    return 0 if stopping and msg.type == Gst.MessageType.EOS else 1
                structure = msg.get_structure()
                if structure and structure.get_name() == "splitmuxsink-fragment-opened":
                    live = Path(structure.get_string("location"))
                    next_check = 0
            if time.monotonic() >= next_check:
                try:
                    if not enforce_limits(base, cap, reserve, live):
                        result = 2
                        break
                except OSError:
                    result = 2
                    break
                next_check = time.monotonic() + 5
        return finalize(pipeline, bus, Gst, result)
    finally:
        pipeline.set_state(Gst.State.NULL)


if __name__ == "__main__":
    try:
        sys.exit(record(Path(sys.argv[1]), *map(int, sys.argv[2:])))
    except Exception as error:
        # Native errors may echo the camera URL.
        print(f"Recorder setup failed ({type(error).__name__}). Check GStreamer and python3-gi.", file=sys.stderr)
        sys.exit(2)

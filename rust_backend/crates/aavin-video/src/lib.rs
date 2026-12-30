pub mod cuda_mem;
pub mod diagnostics;
pub mod file;
pub mod jpeg;
pub mod overlay;
pub mod rtsp;
pub mod sim;
pub mod source;
pub mod webcam;

pub use cuda_mem::{GST_MAP_CUDA_READ, MappedCudaNv12};
pub use diagnostics::{
    check_cctv_online, check_gstreamer_capabilities, default_cctv_rtsp, get_gst_diagnostics,
    has_cctv_credentials, mask_rtsp_url, parse_rtsp_host_port, record_gst_diagnostic,
};
pub use file::{
    MAX_WORK_HEIGHT, MAX_WORK_WIDTH, VideoFileConfig, VideoFileReader, compute_work_dimensions,
};
pub use jpeg::{
    DEFAULT_JPEG_QUALITY, EncodedFrame, JpegStreamHub, JpegStreamMetrics, MjpegEncoder,
    SubscriberGuard, encode_bgr_jpeg,
};
pub use overlay::{
    CrateOverlayItem, DEFAULT_HUD_HEIGHT, HudOverlayInput, HudRenderer, PacketOverlayItem,
};
pub use rtsp::{GstRTSPReader, RtspConfig, RtspTelemetry, select_rtsp_decoder};
pub use sim::SimulationSource;
pub use source::{CapturedVideoFrame, FramePayload, LatestFrameSlot};
pub use webcam::{WebcamReader, detect_hardware_cameras};

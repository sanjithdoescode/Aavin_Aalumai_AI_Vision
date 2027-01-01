mod admission;
pub mod auth;
pub mod config;
pub mod kiosk_control;
pub mod pipeline;
pub mod routes;
pub mod shutdown;
pub mod state;
pub mod telemetry;

pub use auth::OperatorAuth;

pub use config::ServerConfig;
pub use pipeline::{
    VisionPipeline, compute_gate_coords, flush_auto_log_exits, flush_auto_log_exits_with_dir,
    step_tracking_for_frame, step_tracking_for_frame_with_gray_slice,
    step_tracking_for_frame_with_workspace,
};
pub use routes::build_router;
pub use state::{AppState, PipelineCmd, STAGING_CAPACITY, SseEvent, spawn_gpu_poller};

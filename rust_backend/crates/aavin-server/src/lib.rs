pub mod auth;
pub mod config;
pub mod pipeline;
pub mod routes;
pub mod state;
pub mod telemetry;

pub use auth::OperatorAuth;

pub use config::ServerConfig;
pub use pipeline::{
    AutoLogRetryState, VisionPipeline, compute_gate_coords, flush_auto_log_exits,
    step_tracking_for_frame,
};
pub use routes::build_router;
pub use state::{AppState, PipelineCmd, SseEvent};

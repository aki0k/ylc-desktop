//! Application-layer use cases, ports, and capture session supervision.
//!
//! This layer is independent of HTTP framework types (`axum`) and concrete storage implementations.

mod history_service;
mod ports;
pub(crate) mod rpc_service;
mod stream_service;
mod supervisor;

pub use history_service::{HistoryLease, HistoryPermitGuard, HistoryService};
pub use ports::{AssetStore, BlockUserRequest, BlockUserResponse, ChatStore, EmbeddedAsset, ModerationLists, ModerationPort, ModerationTestRequest, ModerationTestResult, NoopModerationPort, NoopTtsPort, StreamSubscription, TtsAudio, TtsPort};
pub use stream_service::{EventStream, SsePermitGuard, StreamMessage, StreamService};
pub use supervisor::{SessionContext, SessionHandles, SessionScopedSink, SessionSupervisor, SupervisorError};

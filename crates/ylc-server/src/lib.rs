//! Embedded HTTP and SSE server, bounded replay hub, and capture session supervisor.
//!
//! `ylc-server` separates HTTP controllers (`controller`), framework-independent use cases and
//! session supervision (`application`), replay/envelope invariants (`domain`), and concrete
//! in-memory/embedded-asset adapters (`infrastructure`).

pub mod application;
mod config;
pub mod controller;
pub mod domain;
pub mod infrastructure;
mod server;

pub use application::{AssetStore, BlockUserRequest, BlockUserResponse, ChatStore, EmbeddedAsset, EventStream, HistoryLease, HistoryPermitGuard, HistoryService, ModerationLists, ModerationPort, ModerationTestRequest, ModerationTestResult, NoopModerationPort, NoopTtsPort, SessionContext, SessionHandles, SessionScopedSink, SessionSupervisor, SsePermitGuard, StreamMessage, StreamService, StreamSubscription, SupervisorError, TtsAudio, TtsPort};
pub use config::{ServerConfig, ServerError};
pub use controller::{ApiController, AppState, SseController, StaticController, StaticFile};
pub use domain::{ApiError, BlockedUserRecord, ChatEnvelope, DensityBucket, HighlightKind, HighlightMarker, HistoryBounds, HistoryCursor, HistoryPage, HistoryQuery, HubMetrics, ModerationLogEntry, ModerationLogQuery, ResyncPayload, RetentionLimits, RevealResponse, SequencedEvent, SessionId, SessionSnapshot, TtsCue};
pub use infrastructure::{ChatHub, HubClock, ManualClock, RustEmbedStore, SystemClock, WebAssets};
pub use server::{OverlayServer, OverlayServerBuilder, ServerHandle};

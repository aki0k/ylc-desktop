//! Domain types and invariants for sessions, sequenced envelopes, replay bounds, and API errors.

mod envelope;
mod error;
mod history;
mod moderation;
mod retention;
pub(crate) mod rpc;
mod session;

pub use envelope::{ChatEnvelope, ResyncPayload, SequencedEvent, TtsCue};
pub use error::ApiError;
pub use history::{DensityBucket, HighlightKind, HighlightMarker, HistoryBounds, HistoryCursor, HistoryPage, HistoryQuery, HubMetrics, RevealResponse};
pub use moderation::{BlockedUserRecord, ModerationLogEntry, ModerationLogQuery};
pub use retention::RetentionLimits;
pub use rpc::{StreamTopic, SubscribeOptions, SubscribeResult};
pub use session::{SessionId, SessionSnapshot};

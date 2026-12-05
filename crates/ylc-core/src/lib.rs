//! Shared chat types and source-independent polling.
//! The crate provides serializable events, session state, and a generic
//! pipeline for callers to connect to their source and sink.

mod author;
mod event;
mod membership;
mod message;
mod moderation;
mod paid;
mod pipeline;
mod retry;
mod session;
mod sink;
mod source;
mod stream;

pub use author::{Author, ChannelId, Image, MemberBadge, Roles};
pub use event::ChatEvent;
pub use membership::{MembershipEvent, MembershipKind};
pub use message::{ChatMessage, MessageId, MessagePart};
pub use moderation::{ModerationAction, ModerationReason, ModerationVerdict, SpamKind, TextSpan, TopicGroup, ToxicityScore};
pub use paid::{ArgbColor, Paid, PaidColors, PaidTier, Sticker};
pub use pipeline::{ChatPipeline, ChatPipelineBuilder};
pub use retry::{ExponentialBackoff, FixedInterval, RetryPolicy};
pub use session::{SessionInput, SessionState};
pub use sink::{CaptureIssue, EventSink};
pub use source::{Batch, ChatSource, SourceFailure};
pub use stream::{StreamInfo, VideoId};

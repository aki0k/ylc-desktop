//! Server-side comment moderation: Vietnamese normalization, keywords, user blocking,
//! sensitive topics, and optional ONNX toxicity scoring.

mod keyword;
mod lists;
#[cfg(feature = "moderation-ml")]
pub mod ml;
mod normalize;
mod pipeline;
mod policy;
mod rule;
mod spam;
mod topic;
mod users;
mod verdict;

pub use keyword::KeywordFilter;
pub use lists::SeedLists;
pub use normalize::{NormalizedText, NormalizedToken};
pub use pipeline::{BatchWorker, ModerationAudit, ModerationPipeline, ModerationTestResult, NoopScorer, ToxicityScorer};
pub use policy::{ModerationConfig, Policy, SensitiveTopicMode};
pub use rule::{KeywordRule, MatchMode, ModerationLists, RuleParseError};
pub use spam::SpamFilter;
pub use topic::{TopicFilter, TopicGroupsConfig};
pub use users::BlockedUsers;
pub use verdict::{CommentFilter, Findings, KeywordHit, SensitiveHit, SpamHit};

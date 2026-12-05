use serde::{Deserialize, Serialize};

/// Persisted channel block and its review metadata.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockedUserRecord {
	/// Canonical channel identifier.
	pub channel_id:   String,
	/// Display name or handle captured when blocking.
	pub author_name:  Option<String>,
	/// Reason for blocking.
	pub reason:       Option<String>,
	/// Original text that prompted the block.
	pub last_message: Option<String>,
	/// Unix timestamp in milliseconds when the block was created.
	pub blocked_at:   i64,
	/// Unix timestamp in milliseconds of the last update.
	pub updated_at:   i64,
}

/// One retained chat moderation decision or automatic block.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModerationLogEntry {
	/// Stable log row identifier.
	pub id:            i64,
	/// Message identifier, when available.
	pub message_id:    Option<String>,
	/// Author channel identifier, when available.
	pub channel_id:    Option<String>,
	/// Author display name.
	pub author_name:   String,
	/// Original text before moderation.
	pub message_text:  String,
	/// Applied action.
	pub action:        String,
	/// Moderation reason category.
	pub reason_kind:   String,
	/// Serialized structured reason or rule detail.
	pub reason_detail: Option<String>,
	/// Unix timestamp in milliseconds of the decision.
	pub created_at:    i64,
}

/// Search and pagination options for the bounded moderation log.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
pub struct ModerationLogQuery {
	/// Maximum number of rows to return.
	pub limit:  Option<usize>,
	/// Case-insensitive substring search.
	pub q:      Option<String>,
	/// Exact moderation reason category.
	pub reason: Option<String>,
}

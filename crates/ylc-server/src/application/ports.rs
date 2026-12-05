use std::{borrow::Cow, collections::BTreeMap};

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;
use ylc_core::{CaptureIssue, ChatEvent, MessageId, ModerationVerdict, SessionState};

use crate::domain::{ApiError, BlockedUserRecord, HistoryBounds, HistoryPage, HistoryQuery, ModerationLogEntry, ModerationLogQuery, ResyncPayload, RevealResponse, SequencedEvent, SessionId, SessionSnapshot, SubscribeOptions, TtsCue};

/// Live broadcast receivers plus the initial bounded snapshot captured atomically before streaming.
pub struct StreamSubscription {
	/// Whether the requested resume cursor was retained.
	pub resumed:         bool,
	/// Session identifier active when the snapshot was taken.
	pub session:         SessionId,
	/// Highest sequence number included in or preceding `snapshot_events`.
	pub high_water_seq:  u64,
	/// Initial session status snapshot emitted first to the subscriber.
	pub status:          SessionSnapshot,
	/// Up to the newest `overlay_snapshot_entries` retained events from the ring.
	pub snapshot_events: Vec<SequencedEvent>,
	/// Broadcast receiver for sequenced chat events.
	pub chat_rx:         broadcast::Receiver<SequencedEvent>,
	/// Broadcast receiver for ephemeral session status updates.
	pub status_rx:       broadcast::Receiver<SessionSnapshot>,
	/// Broadcast receiver for ephemeral text-to-speech playback cues.
	pub tts_rx:          broadcast::Receiver<TtsCue>,
}

/// Port abstracting the session-scoped chat replay store and live fan-out hub.
pub trait ChatStore: Send + Sync + 'static {
	/// Returns the current application-scoped session snapshot and hub metrics.
	fn snapshot(&self) -> SessionSnapshot;

	/// Installs a fresh session identifier, clearing prior replay history and unfreezing the clock.
	fn start_session(&self, session: SessionId);

	/// Marks the active session as stopping and halts admission of further events for it.
	fn begin_stop(&self, session: &SessionId);

	/// Finishes an explicit stop by clearing replay history and returning the state to `Idle`.
	fn complete_stop(&self, session: &SessionId);

	/// Freezes the replay clock on a natural `Ended` or `Failed` session so its final window stays readable.
	fn freeze_session(&self, session: &SessionId, final_state: SessionState);

	/// Publishes a chat or status event scoped to `session`, discarding stale or stopping-session work.
	fn publish_for_session(&self, session: &SessionId, event: ChatEvent);

	/// Records a capture issue scoped to `session`, discarding stale-session diagnostics.
	fn capture_issue_for_session(&self, session: &SessionId, issue: CaptureIssue);

	/// Broadcasts an ephemeral TTS cue scoped to `session`, bypassing chat replay.
	fn publish_tts_for_session(&self, session: &SessionId, cue: TtsCue);

	/// Queries a bounded page of retained chat history.
	///
	/// # Errors
	///
	/// Returns typed [`ApiError`] codes for invalid cursors, stale sessions, or expired cursors.
	fn history(&self, query: &HistoryQuery) -> Result<HistoryPage, ApiError>;

	/// Returns current replay bounds, five-second density buckets, and recent highlight markers.
	fn bounds(&self) -> HistoryBounds;

	/// Reveals the original plain text of a retained hidden message for the reader UI.
	///
	/// # Errors
	///
	/// Returns a `404 Not Found` [`ApiError`] if the item is not retained or has no hidden text.
	fn reveal(&self, id: &MessageId) -> Result<RevealResponse, ApiError>;

	/// Subscribes to live broadcasts before capturing a bounded initial snapshot.
	fn subscribe(&self) -> StreamSubscription;

	/// Subscribes with optional replay and topic filters.
	fn subscribe_with(&self, opts: &SubscribeOptions) -> StreamSubscription {
		let mut sub = self.subscribe();
		if !opts.include_snapshot {
			sub.snapshot_events.clear();
		}
		sub
	}

	/// Captures a lightweight [`ResyncPayload`] describing current replay bounds.
	fn resync_payload(&self) -> ResyncPayload;

	/// Increments the subscriber lag counter by the number of skipped broadcast items.
	fn record_subscriber_lag(&self, skipped: u64);

	/// Adjusts the live active SSE connection gauge.
	fn adjust_active_sse(&self, delta: isize);

	/// Adjusts the live in-flight history response gauge.
	fn adjust_active_history(&self, delta: isize);
}

/// Editable moderation rule lists and policy settings exposed over HTTP.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModerationLists {
	/// Named rule lists (for example `vi_profanity`, `en_profanity`, `vi_sensitive`, `allowlist_vi`).
	#[serde(default)]
	pub lists:                 BTreeMap<String, Vec<String>>,
	/// Explicitly blocked channel identifiers.
	#[serde(default)]
	pub blocked_users:         Vec<String>,
	/// Review metadata for explicitly blocked channels.
	#[serde(default)]
	pub blocked_user_records:  Vec<BlockedUserRecord>,
	/// Automatically blocked channels in the current capture session.
	#[serde(default)]
	pub session_blocked_users: Vec<String>,
	/// Additional adapter-owned policy settings.
	#[serde(default)]
	pub settings:              serde_json::Value,
}

/// Request body for `POST /api/moderation/test`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModerationTestRequest {
	/// Sample message text to evaluate against the active moderation rules.
	pub text:       String,
	/// Optional channel identifier to check against blocked-user rules.
	#[serde(default)]
	pub channel_id: Option<String>,
}

/// Response body for `POST /api/moderation/test`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModerationTestResult {
	/// Resulting verdict when a rule matched, or `None` when allowed.
	pub verdict: Option<ModerationVerdict>,
}

/// Request body for `POST /api/moderation/block`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockUserRequest {
	/// Canonical channel identifier to block.
	pub channel_id:   String,
	/// Optional display name for the settings list.
	#[serde(default)]
	pub name:         Option<String>,
	/// Optional moderation reason for the review panel.
	#[serde(default)]
	pub reason:       Option<String>,
	/// Optional original message that prompted the block.
	#[serde(default)]
	pub message_text: Option<String>,
	/// Whether to block or unblock. Defaults to blocking.
	#[serde(default)]
	pub blocked:      Option<bool>,
}

/// Response body for `POST /api/moderation/block`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct BlockUserResponse {
	/// Canonical channel identifier that was blocked.
	pub channel_id: String,
	/// Whether the channel identifier was newly added to the blocklist.
	pub added:      bool,
}

/// Port decoupling HTTP moderation endpoints from the concrete moderation engine.
pub trait ModerationPort: Send + Sync + 'static {
	/// Returns the currently configured moderation rule lists and policy settings.
	///
	/// # Errors
	///
	/// Returns a typed [`ApiError`] if lists cannot be read.
	fn get_lists(&self) -> Result<ModerationLists, ApiError>;

	/// Replaces and reloads the active moderation rule lists and policy settings.
	///
	/// # Errors
	///
	/// Returns a typed [`ApiError`] if validation or persistence fails.
	fn update_lists(&self, lists: ModerationLists) -> Result<ModerationLists, ApiError>;

	/// Updates rules and settings while keeping channel blocks.
	///
	/// # Errors
	///
	/// Returns a typed error when rules cannot be read or updated.
	fn update_rules(&self, mut lists: ModerationLists) -> Result<ModerationLists, ApiError> {
		lists.blocked_users = self.get_lists()?.blocked_users;
		self.update_lists(lists)
	}

	/// Evaluates a sample message against the active moderation rules without mutating state.
	///
	/// # Errors
	///
	/// Returns a typed [`ApiError`] if evaluation fails.
	fn test_text(&self, req: ModerationTestRequest) -> Result<ModerationTestResult, ApiError>;

	/// Adds a canonical channel identifier to the blocked-user list.
	///
	/// # Errors
	///
	/// Returns a typed [`ApiError`] if the identifier is invalid or blocking is unavailable.
	fn block_user(&self, req: BlockUserRequest) -> Result<BlockUserResponse, ApiError>;

	/// Removes an explicit or session block, returning whether one existed.
	///
	/// # Errors
	///
	/// Returns an error if moderation is unavailable or the block cannot be removed.
	fn unblock_user(&self, _channel_id: &str) -> Result<bool, ApiError> {
		Err(ApiError::not_implemented("moderation.unavailable"))
	}

	/// Searches recent moderation decisions.
	///
	/// # Errors
	///
	/// Returns an error if the audit log cannot be read.
	fn moderation_log(
		&self,
		_query: &ModerationLogQuery,
	) -> Result<Vec<ModerationLogEntry>, ApiError> {
		Ok(Vec::new())
	}

	/// Clears the moderation audit log.
	///
	/// # Errors
	///
	/// Returns an error if moderation is unavailable or the log cannot be cleared.
	fn clear_moderation_log(&self) -> Result<(), ApiError> {
		Err(ApiError::not_implemented("moderation.unavailable"))
	}
}

/// Default moderation port used when no moderation engine is wired into the server.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopModerationPort;

impl ModerationPort for NoopModerationPort {
	fn get_lists(&self) -> Result<ModerationLists, ApiError> { Ok(ModerationLists::default()) }

	fn update_lists(&self, _lists: ModerationLists) -> Result<ModerationLists, ApiError> {
		Err(ApiError::not_implemented("moderation.unavailable"))
	}

	fn test_text(&self, _req: ModerationTestRequest) -> Result<ModerationTestResult, ApiError> {
		Ok(ModerationTestResult { verdict: None })
	}

	fn block_user(&self, _req: BlockUserRequest) -> Result<BlockUserResponse, ApiError> {
		Err(ApiError::not_implemented("moderation.unavailable"))
	}
}

/// Synthesized audio clip bytes and MIME type served for one TTS utterance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TtsAudio {
	/// Raw encoded audio bytes.
	pub bytes: Bytes,
	/// MIME content type (typically `audio/mpeg`).
	pub mime:  &'static str,
}

/// Port decoupling HTTP TTS audio and playback-acknowledgement endpoints from the TTS queue.
pub trait TtsPort: Send + Sync + 'static {
	/// Fetches cached audio bytes for `id`.
	///
	/// # Errors
	///
	/// Returns a `404 Not Found` [`ApiError`] if the clip is unknown or expired.
	fn get_audio(&self, id: &str) -> Result<TtsAudio, ApiError>;

	/// Acknowledges completion of clip playback so the TTS queue can advance.
	///
	/// # Errors
	///
	/// Returns a typed [`ApiError`] if the acknowledgement cannot be processed.
	fn ack_done(&self, id: &str) -> Result<(), ApiError>;
}

/// Default TTS port used when no TTS engine is wired into the server.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopTtsPort;

impl TtsPort for NoopTtsPort {
	fn get_audio(&self, id: &str) -> Result<TtsAudio, ApiError> {
		Err(ApiError::not_found("tts.not_found", json!({ "id": id })))
	}

	fn ack_done(&self, _id: &str) -> Result<(), ApiError> { Ok(()) }
}

/// Static asset payload retrieved from an embedded bundle.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmbeddedAsset {
	/// Raw asset bytes.
	pub data:         Cow<'static, [u8]>,
	/// MIME content type derived from the asset path.
	pub content_type: String,
	/// Quoted strong `ETag` derived from the embedded asset digest.
	pub etag:         String,
}

/// Port abstracting read-only embedded static web asset lookup.
pub trait AssetStore: Send + Sync + 'static {
	/// Fetches a normalized relative asset path from the embedded bundle.
	fn get(&self, path: &str) -> Option<EmbeddedAsset>;
}

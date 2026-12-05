use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use ylc_core::{MessageId, PaidTier};

use crate::domain::{ApiError, SequencedEvent, SessionId};

/// Cumulative diagnostic counters and live retention gauges tracked by the hub.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct HubMetrics {
	/// Total content events accepted into replay across the hub's lifetime.
	pub captured:         u64,
	/// Retained entries evicted because they exceeded the monotonic age limit.
	pub evicted_age:      u64,
	/// Retained entries evicted because the ring exceeded the entry count limit.
	pub evicted_count:    u64,
	/// Retained entries evicted because the ring exceeded the payload byte limit.
	pub evicted_bytes:    u64,
	/// Events rejected because they were invalid or exceeded the single-event byte cap.
	pub rejected_events:  u64,
	/// Upstream source failures reported by the capture pipeline.
	pub upstream_errors:  u64,
	/// Upstream failures flagged as potential capture gaps.
	pub capture_gaps:     u64,
	/// Cumulative broadcast messages skipped by lagging SSE subscribers.
	pub subscriber_lags:  u64,
	/// Number of entries currently held in the replay ring.
	pub retained_entries: usize,
	/// Total serialized payload bytes currently held in the replay ring.
	pub retained_bytes:   usize,
	/// Active SSE client streams currently holding permits.
	pub active_sse:       usize,
	/// In-flight history page responses currently holding permits.
	pub active_history:   usize,
}

/// Five-second capture density bucket returned by `/api/history/bounds`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct DensityBucket {
	/// Inclusive start of the bucket in Unix epoch milliseconds.
	pub start_t: i64,
	/// Exclusive end of the bucket in Unix epoch milliseconds.
	pub end_t:   i64,
	/// Number of retained chat events captured in this bucket.
	pub count:   u32,
}

/// Category of a highlight marker rendered on the reader scrub bar.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlightKind {
	/// Paid Super Chat message.
	SuperChat,
	/// Paid Super Sticker.
	SuperSticker,
	/// Membership announcement (new, milestone, gift purchase, or redeemed).
	Membership,
}

/// Recent paid or membership marker returned by `/api/history/bounds`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct HighlightMarker {
	/// Per-session sequence number of the highlighted event.
	pub seq:    u64,
	/// Capture timestamp in Unix epoch milliseconds.
	pub t:      i64,
	/// Message identifier of the highlighted event.
	pub id:     MessageId,
	/// Category of highlight event.
	pub kind:   HighlightKind,
	/// Formatted display amount for paid events, if applicable.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub amount: Option<String>,
	/// Recognized Super Chat / Super Sticker color tier, if applicable.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub tier:   Option<PaidTier>,
	/// Author display name for scrub-bar hover tooltips.
	pub author: String,
}

/// Current replay window bounds, density histogram, and highlight markers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct HistoryBounds {
	/// Session identifier owning this replay window.
	pub session:        SessionId,
	/// Whether the replay clock is frozen because capture ended or failed.
	pub frozen:         bool,
	/// Capture timestamp of the oldest retained event, or `None` when empty.
	pub oldest_t:       Option<i64>,
	/// Capture timestamp of the newest retained event, or `None` when empty.
	pub newest_t:       Option<i64>,
	/// Sequence number of the oldest retained event, or `None` when empty.
	pub oldest_seq:     Option<u64>,
	/// Sequence number of the newest retained event, or `None` when empty.
	pub newest_seq:     Option<u64>,
	/// Highest sequence number emitted so far in this session.
	pub high_water_seq: u64,
	/// Ordered density histogram buckets (at most `density_buckets`).
	pub buckets:        Vec<DensityBucket>,
	/// Most recent paid/membership markers (at most `highlight_markers`).
	pub markers:        Vec<HighlightMarker>,
}

/// Query parameters accepted by `GET /api/history`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
pub struct HistoryQuery {
	/// Optional session identifier; validated against the active session when supplied.
	pub session: Option<SessionId>,
	/// Optional inclusive lower capture timestamp bound in Unix epoch milliseconds.
	pub since:   Option<i64>,
	/// Optional inclusive upper capture timestamp bound in Unix epoch milliseconds.
	pub until:   Option<i64>,
	/// Optional per-page entry limit, clamped to the server's page limit.
	pub limit:   Option<usize>,
	/// Opaque pagination cursor returned by a previous page.
	pub cursor:  Option<String>,
}

/// Decoded pagination cursor scoping follow-up history requests to one snapshot view.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HistoryCursor {
	/// Session identifier captured when the initial page was requested.
	pub session:        SessionId,
	/// Original inclusive lower timestamp filter.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub since:          Option<i64>,
	/// Original inclusive upper timestamp filter.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub until:          Option<i64>,
	/// Snapshot high-water sequence captured when pagination started.
	pub high_water_seq: u64,
	/// First sequence number to resume from on the next page.
	pub next_seq:       u64,
	/// Effective entry limit carried across pages.
	pub limit:          usize,
}

impl HistoryCursor {
	/// Maximum accepted encoded cursor string length in bytes.
	pub const MAX_ENCODED_LEN: usize = 1024;

	/// Encodes this cursor into an opaque URL-safe base64 string.
	#[must_use]
	pub fn encode(&self) -> String {
		let bytes = serde_json::to_vec(self).unwrap_or_default();
		URL_SAFE_NO_PAD.encode(bytes)
	}

	/// Decodes an opaque cursor string supplied on `GET /api/history?cursor=...`.
	///
	/// # Errors
	///
	/// Returns a `400 Bad Request` [`ApiError`] with code `history.invalid_cursor`
	/// when the cursor exceeds length limits or cannot be decoded.
	pub fn decode(raw: &str) -> Result<Self, ApiError> {
		if raw.is_empty() || raw.len() > Self::MAX_ENCODED_LEN {
			return Err(ApiError::bad_request("history.invalid_cursor", json!({})));
		}
		let bytes = URL_SAFE_NO_PAD
			.decode(raw)
			.map_err(|_| ApiError::bad_request("history.invalid_cursor", json!({})))?;
		let cursor: Self = serde_json::from_slice(&bytes)
			.map_err(|_| ApiError::bad_request("history.invalid_cursor", json!({})))?;
		if cursor.limit == 0 || cursor.next_seq == 0 {
			return Err(ApiError::bad_request("history.invalid_cursor", json!({})));
		}
		Ok(cursor)
	}
}

/// Ordered page of retained events returned by `GET /api/history`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct HistoryPage {
	/// Session identifier owning this page.
	pub session:        SessionId,
	/// Ordered event envelopes within the requested bounds and page budget.
	pub items:          Vec<SequencedEvent>,
	/// Capture timestamp of the oldest retained event in the hub, if any.
	pub oldest_t:       Option<i64>,
	/// Capture timestamp of the newest retained event in the hub, if any.
	pub newest_t:       Option<i64>,
	/// Sequence number of the oldest retained event in the hub, if any.
	pub oldest_seq:     Option<u64>,
	/// Sequence number of the newest retained event in the hub, if any.
	pub newest_seq:     Option<u64>,
	/// Snapshot high-water sequence at which this pagination sequence was anchored.
	pub high_water_seq: u64,
	/// Opaque cursor for fetching the next page, or `None` when exhausted.
	pub next_cursor:    Option<String>,
}

impl HistoryPage {
	/// Encodes this page directly into JSON bytes by splicing each pre-encoded
	/// [`SequencedEvent::payload`] without re-parsing individual event JSON.
	#[must_use]
	pub fn to_json_bytes(&self) -> Vec<u8> {
		let payload_total: usize = self.items.iter().map(|item| item.payload.len() + 1).sum();
		let mut out = Vec::with_capacity(256 + payload_total);
		out.extend_from_slice(br#"{"session":"#);
		if let Ok(session_json) = serde_json::to_vec(&self.session) {
			out.extend_from_slice(&session_json);
		}
		out.extend_from_slice(br#","items":["#);
		for (idx, item) in self.items.iter().enumerate() {
			if idx > 0 {
				out.push(b',');
			}
			out.extend_from_slice(item.payload.as_bytes());
		}
		out.extend_from_slice(br#"],"oldest_t":"#);
		Self::push_opt_i64(&mut out, self.oldest_t);
		out.extend_from_slice(br#","newest_t":"#);
		Self::push_opt_i64(&mut out, self.newest_t);
		out.extend_from_slice(br#","oldest_seq":"#);
		Self::push_opt_u64(&mut out, self.oldest_seq);
		out.extend_from_slice(br#","newest_seq":"#);
		Self::push_opt_u64(&mut out, self.newest_seq);
		out.extend_from_slice(br#","high_water_seq":"#);
		out.extend_from_slice(self.high_water_seq.to_string().as_bytes());
		out.extend_from_slice(br#","next_cursor":"#);
		match &self.next_cursor {
			Some(cursor) => {
				if let Ok(encoded) = serde_json::to_vec(cursor) {
					out.extend_from_slice(&encoded);
				} else {
					out.extend_from_slice(b"null");
				}
			}
			None => out.extend_from_slice(b"null"),
		}
		out.push(b'}');
		out
	}

	fn push_opt_i64(out: &mut Vec<u8>, value: Option<i64>) {
		match value {
			Some(num) => out.extend_from_slice(num.to_string().as_bytes()),
			None => out.extend_from_slice(b"null"),
		}
	}

	fn push_opt_u64(out: &mut Vec<u8>, value: Option<u64>) {
		match value {
			Some(num) => out.extend_from_slice(num.to_string().as_bytes()),
			None => out.extend_from_slice(b"null"),
		}
	}
}

/// Original plain text returned by `GET /api/history/reveal/{id}` for a hidden retained item.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RevealResponse {
	/// Session identifier owning the retained item.
	pub session: SessionId,
	/// Message identifier of the revealed item.
	pub id:      MessageId,
	/// Original plain text stored before redaction.
	pub text:    String,
}

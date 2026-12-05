use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use ylc_core::Batch;

use crate::{YouTubeError, convert::ActionOutcome};

/// Decoded web chat response envelope, used for fixture parsing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatResponse {
	continuation_contents: ContinuationContents,
}

impl ChatResponse {
	/// Parses the body of a `get_live_chat` response.
	///
	/// # Errors
	///
	/// Returns a typed error if the response envelope is invalid.
	pub fn parse(raw: &str) -> Result<Self, YouTubeError> { Ok(serde_json::from_str(raw)?) }

	/// Converts the response to domain events and drops the cursor. Unknown renderers are skipped.
	#[must_use]
	pub fn into_batch(self) -> Batch { self.decode().batch }

	pub(crate) fn decode(self) -> DecodedBatch {
		let chat = self.continuation_contents.live_chat_continuation;
		let next = chat
			.continuations
			.unwrap_or_default()
			.into_iter()
			.filter_map(|candidate| serde_json::from_value::<Continuation>(candidate).ok())
			.find_map(Continuation::into_cursor);
		let retry_after = Duration::from_millis(
			next.as_ref().map_or(3_000, |(kind, cursor)| kind.delay(cursor.timeout(), 0)),
		);

		let mut unknown_renderers = 0;
		let mut rejected_events = 0;
		let mut events = Vec::new();
		for raw_action in chat.actions.unwrap_or_default() {
			match serde_json::from_value::<Action>(raw_action) {
				Ok(action) => match action.append_events(&mut events) {
					ActionOutcome::Accepted => {}
					ActionOutcome::UnknownRenderer => unknown_renderers += 1,
					ActionOutcome::RejectedEvent => rejected_events += 1,
				},
				Err(err) => {
					rejected_events += 1;
					tracing::warn!(error = %err, "Rejected malformed chat action");
				}
			}
		}
		if unknown_renderers > 0 {
			tracing::debug!(unknown_renderers, "Skipped unknown chat renderers");
		}
		if rejected_events > 0 {
			tracing::warn!(rejected_events, "Rejected invalid chat events");
		}
		DecodedBatch {
			batch: Batch { events, retry_after },
			kind: next.as_ref().map(|(kind, cursor)| (*kind, cursor.timeout())),
			next: next.map(|(_, cursor)| cursor.continuation),
			live_chat_reload: live_chat_reload(&chat.header),
			rejected_events,
		}
	}
}

pub(crate) struct DecodedBatch {
	pub batch:            Batch,
	pub next:             Option<String>,
	pub kind:             Option<(ContinuationKind, Option<u64>)>,
	pub live_chat_reload: Option<String>,
	pub rejected_events:  usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContinuationContents {
	live_chat_continuation: LiveChatContinuation,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LiveChatContinuation {
	continuations: Option<Vec<Value>>,
	actions:       Option<Vec<Value>>,
	header:        Value,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Continuation {
	#[serde(rename = "invalidationContinuationData")]
	invalidation: Option<Value>,
	#[serde(rename = "timedContinuationData")]
	timed:        Option<Value>,
	#[serde(rename = "reloadContinuationData")]
	reload:       Option<Value>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContinuationKind {
	Invalidation,
	Timed,
	Reload,
}

impl ContinuationKind {
	pub fn delay(self, timeout: Option<u64>, empty_batches: u8) -> u64 {
		match self {
			Self::Invalidation => {
				let cadence = 1_000 + 500 * u64::from(empty_batches.saturating_sub(1).min(3));
				cadence.min(timeout.unwrap_or(2_500).max(1_000))
			}
			Self::Timed => {
				timeout.unwrap_or(3_000).clamp(1_000, if empty_batches == 0 { 3_000 } else { 5_000 })
			}
			Self::Reload => 1_000,
		}
	}
}

impl Continuation {
	fn into_cursor(self) -> Option<(ContinuationKind, Cursor)> {
		[
			(ContinuationKind::Invalidation, self.invalidation),
			(ContinuationKind::Timed, self.timed),
			(ContinuationKind::Reload, self.reload),
		]
		.into_iter()
		.filter_map(|(kind, data)| Some((kind, serde_json::from_value::<Cursor>(data?).ok()?)))
		.find(|(_, cursor)| !cursor.continuation.is_empty())
	}
}

fn live_chat_reload(header: &Value) -> Option<String> {
	let items = header
		.pointer("/liveChatHeaderRenderer/viewSelector/sortFilterSubMenuRenderer/subMenuItems")?
		.as_array()?;
	let [top, live, ..] = items.as_slice() else { return None };
	if top["selected"] != true || live["selected"] == true {
		return None;
	}
	live
		.pointer("/continuation/reloadContinuationData/continuation")?
		.as_str()
		.filter(|cursor| !cursor.is_empty())
		.map(str::to_owned)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Cursor {
	continuation: String,
	timeout_ms:   Option<Value>,
}

impl Cursor {
	fn timeout(&self) -> Option<u64> {
		let timeout = self.timeout_ms.as_ref()?;
		timeout.as_u64().or_else(|| timeout.as_str()?.parse().ok())
	}
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Action {
	#[serde(rename = "addChatItemAction")]
	pub add:          Option<AddItem>,
	#[serde(rename = "removeChatItemAction")]
	pub remove:       Option<RemoveItem>,
	#[serde(rename = "markChatItemAsDeletedAction")]
	pub mark_deleted: Option<RemoveItem>,
	#[serde(rename = "replaceChatItemAction")]
	pub replace:      Option<ReplaceItem>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct AddItem {
	pub item: Value,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RemoveItem {
	pub target_item_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ReplaceItem {
	pub target_item_id:   String,
	pub replacement_item: Value,
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn distinguishes_timed_from_invalidation_delays() {
		assert_eq!(ContinuationKind::Timed.delay(Some(2_200), 0), 2_200);
		assert_eq!(ContinuationKind::Timed.delay(Some(10_000), 0), 3_000);
		assert_eq!(ContinuationKind::Timed.delay(Some(10_000), 4), 5_000);
		assert_eq!(ContinuationKind::Invalidation.delay(Some(1_750), 4), 1_750);
	}

	#[test]
	fn accepts_a_reload_cursor_after_malformed_candidates() {
		let raw = r#"{"continuationContents":{"liveChatContinuation":{"continuations":[
            null,
            {"timedContinuationData":{"continuation":false,"timeoutMs":13}},
            {"invalidationContinuationData":{},"reloadContinuationData":{"continuation":"reload","timeoutMs":"6300"}}
        ]}}}"#;
		let decoded = ChatResponse::parse(raw).unwrap().decode();
		assert_eq!(decoded.next.as_deref(), Some("reload"));
		assert_eq!(decoded.kind, Some((ContinuationKind::Reload, Some(6_300))));
		assert_eq!(decoded.batch.retry_after, Duration::from_secs(1));
	}

	#[test]
	fn counts_malformed_known_actions_as_rejected_while_keeping_valid_actions() {
		let raw = r#"{"continuationContents":{"liveChatContinuation":{"actions":[
			{"removeChatItemAction":{"targetItemId":12345}},
			{"removeChatItemAction":{"targetItemId":"msg-ok"}}
		]}}}"#;
		let decoded = ChatResponse::parse(raw).unwrap().decode();
		assert_eq!(decoded.rejected_events, 1);
		assert_eq!(decoded.batch.events.len(), 1);
		assert_eq!(
			decoded.batch.events[0].message_id().map(ylc_core::MessageId::as_str),
			Some("msg-ok")
		);
	}
}

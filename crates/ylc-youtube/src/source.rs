use std::time::{Duration, Instant};

use reqwest::StatusCode;
use ylc_core::{Batch, CaptureIssue, ChatSource, SourceFailure, StreamInfo};

use crate::{ChatResponse, InnertubeClient, LiveTarget, YouTubeError, page::LivePage, wire::DecodedBatch};

/// Polls one public live video using the web chat protocol. Use one source per session.
pub struct YouTubeSource {
	target:                    LiveTarget,
	client:                    InnertubeClient,
	page:                      Option<LivePage>,
	refreshed:                 bool,
	rejected_events:           usize,
	possible_gap:              bool,
	switched_to_live_chat:     bool,
	consecutive_empty_batches: u8,
	cooldown_until:            Option<Instant>,
}

/// Configures a live target and an optional shared connection pool.
#[derive(Default)]
pub struct YouTubeSourceBuilder {
	target: Option<LiveTarget>,
	client: Option<InnertubeClient>,
}

impl YouTubeSourceBuilder {
	/// Sets the video or channel to connect to.
	#[must_use]
	pub fn target(mut self, target: LiveTarget) -> Self {
		self.target = Some(target);
		self
	}

	/// Uses an existing HTTP connection pool.
	#[must_use]
	pub fn client(mut self, client: InnertubeClient) -> Self {
		self.client = Some(client);
		self
	}

	/// # Errors
	///
	/// Returns an error if the target was omitted or the default HTTP client cannot initialize.
	pub fn build(self) -> Result<YouTubeSource, YouTubeError> {
		Ok(YouTubeSource {
			target:                    self.target.ok_or(YouTubeError::InvalidTarget)?,
			client:                    match self.client {
				Some(client) => client,
				None => InnertubeClient::new()?,
			},
			page:                      None,
			refreshed:                 false,
			rejected_events:           0,
			possible_gap:              false,
			switched_to_live_chat:     false,
			consecutive_empty_batches: 0,
			cooldown_until:            None,
		})
	}
}

impl YouTubeSource {
	/// Creates a builder for one video or channel.
	///
	/// ```
	/// use ylc_youtube::YouTubeSource;
	/// let source = YouTubeSource::builder().target("@LofiGirl".parse()?).build()?;
	/// # Ok::<(), ylc_youtube::YouTubeError>(())
	/// ```
	#[must_use]
	pub fn builder() -> YouTubeSourceBuilder { YouTubeSourceBuilder::default() }

	/// Polls once and returns the raw response alongside its decoded batch.
	///
	/// # Errors
	///
	/// Returns a typed failure if the source is disconnected, the request fails,
	/// or the response cannot be parsed.
	pub async fn capture_batch(&mut self) -> Result<(String, Batch), YouTubeError> {
		let mut refreshed_cursor = false;
		let fetched = match self.fetch_current().await {
			Err(YouTubeError::ExpiredContinuation) => {
				refreshed_cursor = self.page.as_ref().is_some_and(|page| !page.continuation.is_empty());
				self.refresh().await?;
				self.fetch_current().await
			}
			result => result,
		};
		let mut raw = fetched?;
		let mut decoded = ChatResponse::parse(&raw)?.decode();
		if self.select_live_view(decoded.live_chat_reload.take())? {
			raw = self.fetch_current().await?;
			decoded = ChatResponse::parse(&raw)?.decode();
		}
		Ok((raw, self.accept_batch(decoded, refreshed_cursor)?))
	}

	fn select_live_view(&mut self, reload: Option<String>) -> Result<bool, YouTubeError> {
		if self.switched_to_live_chat {
			return Ok(false);
		}
		let Some(reload) = reload else { return Ok(false) };
		self.page.as_mut().ok_or(YouTubeError::NotConnected)?.continuation = reload;
		self.switched_to_live_chat = true;
		Ok(true)
	}

	fn accept_batch(
		&mut self,
		mut decoded: DecodedBatch,
		refreshed_cursor: bool,
	) -> Result<Batch, YouTubeError> {
		let page = self.page.as_mut().ok_or(YouTubeError::NotConnected)?;
		self.rejected_events = decoded.rejected_events;
		self.possible_gap = refreshed_cursor || decoded.next.is_none();
		if self.possible_gap {
			tracing::warn!("YouTube continuation recovery may skip chat events");
		}
		if let Some(next) = decoded.next {
			page.continuation = next;
			self.refreshed = false;
		} else {
			// Deliver the last actions before trying to recover the cursor.
			page.continuation.clear();
		}
		self.consecutive_empty_batches = if decoded.batch.events.is_empty() {
			self.consecutive_empty_batches.saturating_add(1)
		} else {
			0
		};
		if let Some((kind, timeout)) = decoded.kind {
			decoded.batch.retry_after =
				Duration::from_millis(kind.delay(timeout, self.consecutive_empty_batches));
		}
		if self.cooldown_until.is_some_and(|until| until > Instant::now()) {
			decoded.batch.retry_after = decoded.batch.retry_after.max(Duration::from_millis(2_500));
		}
		Ok(decoded.batch)
	}

	async fn fetch_current(&mut self) -> Result<String, YouTubeError> {
		let page = self.page.as_ref().ok_or(YouTubeError::NotConnected)?;
		if page.continuation.is_empty() {
			return Err(YouTubeError::ExpiredContinuation);
		}
		let result = self.client.fetch_chat(page).await;
		match &result {
			Err(YouTubeError::Http(StatusCode::TOO_MANY_REQUESTS)) => {
				self.cooldown_until = Some(Instant::now() + Duration::from_secs(60));
			}
			Err(YouTubeError::ResponseTooLarge { limit }) => {
				// Reconnect to this video after backoff and report the skipped batch.
				self.page.as_mut().ok_or(YouTubeError::NotConnected)?.continuation.clear();
				self.refreshed = false;
				tracing::warn!(limit, "Oversized YouTube chat response may have caused a capture gap");
			}
			_ => {}
		}
		result
	}

	async fn refresh(&mut self) -> Result<(), YouTubeError> {
		if self.refreshed {
			return Err(YouTubeError::ExpiredContinuation);
		}
		let page = self.page.as_ref().ok_or(YouTubeError::NotConnected)?;
		let target = LiveTarget::Video(page.video_id.clone());
		self.page = Some(match self.client.fetch_live_page(&target).await {
			Err(YouTubeError::NoLiveChat) => return Err(YouTubeError::Ended),
			result => result?,
		});
		self.refreshed = true;
		self.switched_to_live_chat = false;
		self.consecutive_empty_batches = 0;
		Ok(())
	}
}

impl ChatSource for YouTubeSource {
	type Error = YouTubeError;

	async fn connect(&mut self) -> Result<StreamInfo, Self::Error> {
		let page = self.client.fetch_live_page(&self.target).await?;
		let info = StreamInfo {
			video_id: page.video_id.clone(),
			title:    page.title.clone(),
			channel:  page.channel.clone(),
		};
		self.page = Some(page);
		self.refreshed = false;
		self.rejected_events = 0;
		self.possible_gap = false;
		self.switched_to_live_chat = false;
		self.consecutive_empty_batches = 0;
		self.cooldown_until = None;
		Ok(info)
	}

	async fn next_batch(&mut self) -> Result<Batch, Self::Error> {
		self.capture_batch().await.map(|(_, batch)| batch)
	}

	fn take_capture_issues(&mut self) -> impl Iterator<Item = CaptureIssue> {
		std::iter::repeat_n(CaptureIssue::RejectedEvent, std::mem::take(&mut self.rejected_events))
			.chain(
				std::mem::take(&mut self.possible_gap)
					.then_some(CaptureIssue::UpstreamError { possible_gap: true }),
			)
	}

	fn classify_error(&self, error: &Self::Error) -> SourceFailure {
		match error {
			YouTubeError::ResponseTooLarge { .. } if self.page.is_some() => SourceFailure::CaptureGap,

			YouTubeError::Ended => SourceFailure::Ended,
			YouTubeError::NoLiveChat => SourceFailure::Failed("youtube.no_live_chat"),
			YouTubeError::InvalidTarget => SourceFailure::Failed("target.invalid"),
			YouTubeError::NotConnected => SourceFailure::Failed("youtube.not_connected"),
			YouTubeError::PageField(_) => SourceFailure::Failed("youtube.page_changed"),
			YouTubeError::ExpiredContinuation => SourceFailure::Failed("youtube.continuation_expired"),
			YouTubeError::Http(status)
				if status.is_client_error()
					&& !matches!(*status, StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT) =>
			{
				SourceFailure::Failed("youtube.http")
			}
			_ => SourceFailure::Retry,
		}
	}
}

#[cfg(test)]
mod tests {
	use ylc_core::VideoId;

	use super::*;

	fn connected_source() -> YouTubeSource {
		let mut source =
			YouTubeSource::builder().target("abcdefghijk".parse().unwrap()).build().unwrap();
		source.page = Some(LivePage {
			video_id:       VideoId::parse("abcdefghijk").unwrap(),
			title:          None,
			channel:        None,
			api_key:        String::new(),
			client_version: String::new(),
			continuation:   "old".into(),
		});
		source
	}

	#[test]
	fn switches_once_and_adapts_polling_as_chat_goes_idle() {
		let fixture = include_str!("../tests/fixtures/live-view-selector.json");
		let mut source = connected_source();
		assert!(!source.select_live_view(None).unwrap());
		let decoded = ChatResponse::parse(fixture).unwrap().decode();
		assert!(source.select_live_view(decoded.live_chat_reload).unwrap());
		assert_eq!(source.page.as_ref().unwrap().continuation, "live-reload");
		assert!(!source.select_live_view(Some("another".into())).unwrap());

		for delay in [1_000, 1_500, 2_000, 2_500, 2_500] {
			let batch =
				source.accept_batch(ChatResponse::parse(fixture).unwrap().decode(), false).unwrap();
			assert_eq!(batch.retry_after, Duration::from_millis(delay));
		}
		let mut active = serde_json::from_str::<serde_json::Value>(fixture).unwrap();
		active["continuationContents"]["liveChatContinuation"]["actions"] =
			serde_json::json!([{ "removeChatItemAction": { "targetItemId": "old-message" } }]);
		let active = ChatResponse::parse(&active.to_string()).unwrap().decode();
		assert_eq!(source.accept_batch(active, false).unwrap().retry_after, Duration::from_secs(1));
		assert_eq!(source.consecutive_empty_batches, 0);
	}

	#[test]
	fn delivers_valid_events_but_reports_invalid_items_and_missing_cursors() {
		let raw = r#"{"continuationContents":{"liveChatContinuation":{"actions":[
            {"addChatItemAction":{"item":{"liveChatPaidStickerRenderer":{"id":"sticker-without-image"}}}},
            {"addChatItemAction":{"item":{"liveChatTextMessageRenderer":{"id":42}}}},
            {"addChatItemAction":{"item":{"unsupportedRenderer":{}}}},
            {"replaceChatItemAction":{"replacementItem":{"liveChatTextMessageRenderer":{"id":"orphan"}}}},
            {"addChatItemAction":{"item":{"liveChatTextMessageRenderer":{"id":"valid","message":{"simpleText":"retained"}}}}}
        ]}}}"#;
		let mut source = connected_source();
		let decoded = ChatResponse::parse(raw).unwrap().decode();
		let events = source.accept_batch(decoded, false).unwrap().events;
		assert_eq!(events.len(), 1);
		assert!(source.page.as_ref().unwrap().continuation.is_empty());
		assert_eq!(source.take_capture_issues().collect::<Vec<_>>(), [
			CaptureIssue::RejectedEvent,
			CaptureIssue::RejectedEvent,
			CaptureIssue::RejectedEvent,
			CaptureIssue::UpstreamError { possible_gap: true },
		]);
		assert_eq!(source.take_capture_issues().count(), 0);
	}
}

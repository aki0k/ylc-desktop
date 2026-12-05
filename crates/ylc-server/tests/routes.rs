//! Integration tests for `ylc-server`: replay hub, retention, paging, moderation/TTS ports,
//! static asset serving, SSE streaming/lag/caps, and `SessionSupervisor` lifecycle invariants.

use std::{collections::{HashMap, VecDeque}, io, net::SocketAddr, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}}, time::Duration};

use axum::{Router, body::{Body, to_bytes}, http::{Request, StatusCode, header}, routing::get};
use bytes::Bytes;
use futures::{SinkExt as _, StreamExt as _};
use rust_embed::RustEmbed;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message as WsMessage};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;
use ylc_core::{ArgbColor, Author, Batch, ChannelId, ChatEvent, ChatMessage, ChatPipeline, ChatSource, EventSink, FixedInterval, MessageId, MessagePart, ModerationAction, ModerationReason, ModerationVerdict, Paid, PaidColors, PaidTier, Roles, SessionState, SourceFailure, StreamInfo, TextSpan, VideoId};
use ylc_server::{ApiError, AppState, BlockUserRequest, BlockUserResponse, ChatHub, ChatStore, HistoryQuery, ManualClock, ModerationLists, ModerationPort, ModerationTestRequest, ModerationTestResult, OverlayServer, RetentionLimits, ServerConfig, ServerError, SessionHandles, SessionSupervisor, SupervisorError, TtsAudio, TtsCue, TtsPort, WebAssets};
use ylc_youtube::ChatResponse;

type TestWebSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(RustEmbed)]
#[folder = "tests/fixtures/web"]
struct TestAssets;

/// Test-only `ChatSource` replaying Phase 3 `YouTube` fixtures through `ChatPipeline`.
struct FixtureSource {
	info:    StreamInfo,
	batches: VecDeque<Batch>,
}

#[derive(Debug, thiserror::Error)]
enum FixtureError {
	#[error("fixture stream ended")]
	Ended,
}

impl FixtureSource {
	fn from_youtube_fixtures() -> Self {
		let fixtures = [
			include_str!("../../ylc-youtube/tests/fixtures/live-captured.json"),
			include_str!("../../ylc-youtube/tests/fixtures/renderer-cases.json"),
			include_str!("../../ylc-youtube/tests/fixtures/replay-captured.json"),
		];
		let mut batches = VecDeque::new();
		for raw in fixtures {
			let mut batch = ChatResponse::parse(raw).expect("valid fixture").into_batch();
			batch.retry_after = Duration::from_millis(1);
			batches.push_back(batch);
		}
		Self { info: StreamInfo::new(VideoId::parse("dQw4w9WgXcQ").expect("valid video id")), batches }
	}
}

impl ChatSource for FixtureSource {
	type Error = FixtureError;

	fn connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> {
		std::future::ready(Ok(self.info.clone()))
	}

	fn next_batch(&mut self) -> impl Future<Output = Result<Batch, Self::Error>> {
		std::future::ready(self.batches.pop_front().ok_or(FixtureError::Ended))
	}

	fn classify_error(&self, error: &Self::Error) -> SourceFailure {
		match error {
			FixtureError::Ended => SourceFailure::Ended,
		}
	}
}

struct MockModerationPort {
	lists:   Mutex<ModerationLists>,
	blocked: Mutex<Vec<String>>,
}

impl MockModerationPort {
	fn new() -> Self {
		Self { lists: Mutex::new(ModerationLists::default()), blocked: Mutex::new(Vec::new()) }
	}
}

impl ModerationPort for MockModerationPort {
	fn get_lists(&self) -> Result<ModerationLists, ApiError> {
		Ok(self.lists.lock().unwrap().clone())
	}

	fn update_lists(&self, lists: ModerationLists) -> Result<ModerationLists, ApiError> {
		*self.lists.lock().unwrap() = lists.clone();
		Ok(lists)
	}

	fn test_text(&self, req: ModerationTestRequest) -> Result<ModerationTestResult, ApiError> {
		let verdict = req.text.contains("badword").then(|| ModerationVerdict {
			action: ModerationAction::Hide,
			reason: ModerationReason::Profanity,
			spans:  vec![TextSpan { start: 0, end: 7 }],
			score:  None,
		});
		Ok(ModerationTestResult { verdict })
	}

	fn block_user(&self, req: BlockUserRequest) -> Result<BlockUserResponse, ApiError> {
		let mut blocked = self.blocked.lock().unwrap();
		let added = !blocked.contains(&req.channel_id);
		if added {
			blocked.push(req.channel_id.clone());
		}
		Ok(BlockUserResponse { channel_id: req.channel_id, added })
	}
}

struct MockTtsPort {
	clips: Mutex<HashMap<String, Bytes>>,
	acked: Mutex<Vec<String>>,
}

impl MockTtsPort {
	fn new() -> Self {
		let mut clips = HashMap::new();
		clips.insert("clip-1".to_owned(), Bytes::from_static(b"ID3-fake-mp3-data"));
		Self { clips: Mutex::new(clips), acked: Mutex::new(Vec::new()) }
	}
}

impl TtsPort for MockTtsPort {
	fn get_audio(&self, id: &str) -> Result<TtsAudio, ApiError> {
		self
			.clips
			.lock()
			.unwrap()
			.get(id)
			.cloned()
			.map(|bytes| TtsAudio { bytes, mime: "audio/mpeg" })
			.ok_or_else(|| ApiError::not_found("tts.not_found", json!({ "id": id })))
	}

	fn ack_done(&self, id: &str) -> Result<(), ApiError> {
		self.acked.lock().unwrap().push(id.to_owned());
		Ok(())
	}
}

fn sample_author(name: &str) -> Author {
	Author {
		name:       name.to_owned(),
		channel_id: ChannelId::parse("UCabcdefghijklmnopqrstuv"),
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn sample_message(id: &str, text: &str) -> ChatEvent {
	ChatEvent::Message(ChatMessage {
		id:         MessageId::parse(id).expect("valid id"),
		author:     sample_author("@viewer"),
		t:          Some(1_700_000_000_000),
		parts:      vec![MessagePart::Text { text: text.to_owned() }],
		moderation: None,
	})
}

fn sample_super_chat(id: &str, amount: &str, text: &str) -> ChatEvent {
	ChatEvent::SuperChat(Paid {
		amount: amount.to_owned(),
		colors: PaidColors {
			header:      Some(ArgbColor::new(0xff15_65c0)),
			body:        Some(ArgbColor::new(0xff1e_88e5)),
			text:        Some(ArgbColor::new(0xffff_ffff)),
			header_text: Some(ArgbColor::new(0xffff_ffff)),
		},
		tier:   Some(PaidTier::Blue),
		inner:  ChatMessage {
			id:         MessageId::parse(id).expect("valid id"),
			author:     sample_author("@donor"),
			t:          Some(1_700_000_000_000),
			parts:      vec![MessagePart::Text { text: text.to_owned() }],
			moderation: None,
		},
	})
}

async fn read_json(resp: axum::response::Response) -> Value {
	let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.expect("read body");
	serde_json::from_slice(&bytes).expect("valid json")
}

async fn read_sse_until(
	body: axum::body::BodyDataStream,
	predicate: impl Fn(&str) -> bool,
) -> String {
	read_sse_until_within(body, Duration::from_secs(3), predicate).await
}

/// Like [`read_sse_until`] with a caller-chosen cap. The cap only bounds a hung stream: the
/// reader returns as soon as `predicate` matches, so a generous cap does not slow passing runs.
async fn read_sse_until_within(
	mut body: axum::body::BodyDataStream,
	cap: Duration,
	predicate: impl Fn(&str) -> bool,
) -> String {
	let mut buf = String::new();
	let deadline = tokio::time::Instant::now() + cap;
	while tokio::time::Instant::now() < deadline {
		match tokio::time::timeout(Duration::from_millis(250), body.next()).await {
			Ok(Some(Ok(chunk))) => {
				buf.push_str(&String::from_utf8_lossy(&chunk));
				if predicate(&buf) {
					return buf;
				}
			}
			Ok(None | Some(Err(_))) => break,
			Err(_) => {
				if predicate(&buf) {
					return buf;
				}
			}
		}
	}
	buf
}

async fn connect_ws(addr: SocketAddr, query: &str) -> TestWebSocket {
	let url = format!("ws://{addr}/api/ws{query}");
	let (socket, response) = connect_async(&url).await.expect("connect local WebSocket");
	assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
	socket
}

async fn send_ws_json(socket: &mut TestWebSocket, value: &Value) {
	socket.send(WsMessage::Text(value.to_string().into())).await.expect("send WebSocket text");
}

async fn read_ws_json(socket: &mut TestWebSocket) -> Value {
	let text = tokio::time::timeout(Duration::from_secs(3), async {
		loop {
			match socket.next().await {
				Some(Ok(WsMessage::Text(text))) => return text,
				Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
				Some(Ok(other)) => panic!("unexpected WebSocket frame: {other:?}"),
				Some(Err(err)) => panic!("WebSocket read failed: {err}"),
				None => panic!("WebSocket closed before JSON frame"),
			}
		}
	})
	.await
	.expect("timed out waiting for WebSocket JSON");
	serde_json::from_str(text.as_ref()).expect("valid WebSocket JSON")
}

async fn call_ws_rpc(socket: &mut TestWebSocket, id: u64, method: &str, params: Value) -> Value {
	send_ws_json(
		socket,
		&json!({
			"jsonrpc": "2.0",
			"id": id,
			"method": method,
			"params": params,
		}),
	)
	.await;
	loop {
		let frame = read_ws_json(socket).await;
		if frame["id"] == id {
			return frame;
		}
	}
}

#[tokio::test]
async fn fixture_source_replays_through_pipeline_into_hub() {
	let clock = Arc::new(ManualClock::new(1_700_000_000_000));
	let hub = Arc::new(ChatHub::with_clock(RetentionLimits::default(), clock));
	let pipeline = ChatPipeline::builder()
		.source(FixtureSource::from_youtube_fixtures())
		.sink(hub.scoped_sink())
		.retry_policy(FixedInterval::new(Duration::from_millis(1), 3))
		.build()
		.expect("pipeline built");

	let final_state = pipeline.run(CancellationToken::new()).await;
	assert_eq!(final_state, SessionState::Ended);

	let snap = hub.snapshot();
	assert_eq!(snap.app, "ylc");
	assert_eq!(snap.state, SessionState::Ended);
	assert!(
		snap.metrics.captured >= 5,
		"expected captured fixture events, got {}",
		snap.metrics.captured
	);
	assert!(snap.metrics.retained_entries >= 4);

	let bounds = hub.bounds();
	assert!(bounds.frozen);
	assert!(!bounds.markers.is_empty(), "fixtures include Super Chat and memberships");
	assert!(!bounds.buckets.is_empty());
}

#[tokio::test]
async fn age_eviction_trims_during_idle_reads_and_respects_frozen_ended_session() {
	let clock = Arc::new(ManualClock::new(1_700_000_000_000));
	let limits = RetentionLimits { max_age: Duration::from_secs(60), ..RetentionLimits::default() };
	let hub = ChatHub::with_clock(limits, Arc::clone(&clock) as Arc<dyn ylc_server::HubClock>);

	hub.publish(sample_message("m1", "first"));
	clock.advance(Duration::from_secs(30));
	hub.publish(sample_message("m2", "second"));

	assert_eq!(hub.snapshot().metrics.retained_entries, 2);

	// Advance 35s with NO new writes: m1 is 65s old (>= 60s) and must expire on read.
	clock.advance(Duration::from_secs(35));
	let snap = hub.snapshot();
	assert_eq!(snap.metrics.retained_entries, 1);
	assert_eq!(snap.metrics.evicted_age, 1);
	assert_eq!(snap.metrics.evicted_count, 0);
	assert_eq!(snap.metrics.evicted_bytes, 0);

	// End session: replay clock freezes so m2 remains readable indefinitely.
	hub.publish(ChatEvent::Status(SessionState::Ended));
	clock.advance(Duration::from_secs(3_600));
	let bounds = hub.bounds();
	assert!(bounds.frozen);
	assert_eq!(bounds.oldest_seq, Some(2));
	assert_eq!(bounds.newest_seq, Some(2));
	assert_eq!(hub.snapshot().metrics.retained_entries, 1);
	assert_eq!(hub.snapshot().metrics.evicted_age, 1);
}

#[tokio::test]
async fn count_byte_eviction_and_oversized_rejection_are_counted_independently() {
	// 1. Count eviction independently
	let limits_count = RetentionLimits { max_entries: 3, ..RetentionLimits::default() };
	let hub_count = ChatHub::new(limits_count);
	for i in 1..=5 {
		hub_count.publish(sample_message(&format!("c-{i}"), "hello"));
	}
	let m = hub_count.snapshot().metrics;
	assert_eq!(m.retained_entries, 3);
	assert_eq!(m.evicted_count, 2);
	assert_eq!(m.evicted_age, 0);
	assert_eq!(m.evicted_bytes, 0);
	assert_eq!(m.rejected_events, 0);

	// 2. Byte eviction independently
	let sample_env_size = ylc_server::SequencedEvent::encode(
		hub_count.session_id(),
		1,
		1_700_000_000_000,
		&sample_message("b-1", &"x".repeat(200)),
	)
	.unwrap()
	.payload_bytes();

	let limits_bytes = RetentionLimits {
		max_entries: 100,
		max_bytes: sample_env_size * 2 + 20,
		..RetentionLimits::default()
	};
	let hub_bytes = ChatHub::new(limits_bytes);
	for i in 1..=4 {
		hub_bytes.publish(sample_message(&format!("b-{i}"), &"x".repeat(200)));
	}
	let mb = hub_bytes.snapshot().metrics;
	assert_eq!(mb.retained_entries, 2);
	assert_eq!(mb.evicted_bytes, 2);
	assert_eq!(mb.evicted_count, 0);
	assert_eq!(mb.evicted_age, 0);
	assert!(mb.retained_bytes <= limits_bytes.max_bytes);

	// 3. Oversized single event rejection does not evict existing entries
	let limits_cap = RetentionLimits { max_event_bytes: 512, ..RetentionLimits::default() };
	let hub_cap = ChatHub::new(limits_cap);
	hub_cap.publish(sample_message("ok-1", "short"));
	hub_cap.publish(sample_message("too-big", &"z".repeat(1_000)));
	let mc = hub_cap.snapshot().metrics;
	assert_eq!(mc.retained_entries, 1);
	assert_eq!(mc.rejected_events, 1);
	assert_eq!(mc.evicted_age, 0);
	assert_eq!(mc.evicted_count, 0);
	assert_eq!(mc.evicted_bytes, 0);
}

#[tokio::test]
async fn history_paging_cursors_bounds_stale_session_and_expired_cursor() {
	let clock = Arc::new(ManualClock::new(1_700_000_000_000));
	let limits = RetentionLimits {
		max_entries: 10,
		history_page_entries: 3,
		history_page_bytes: 2_048,
		density_buckets: 120,
		highlight_markers: 50,
		..RetentionLimits::default()
	};
	let hub =
		Arc::new(ChatHub::with_clock(limits, Arc::clone(&clock) as Arc<dyn ylc_server::HubClock>));

	// Empty history returns empty bounds.
	let empty_bounds = hub.bounds();
	assert!(empty_bounds.oldest_t.is_none());
	assert!(empty_bounds.newest_t.is_none());
	assert!(empty_bounds.buckets.is_empty());
	assert!(empty_bounds.markers.is_empty());

	// Populate 7 events spanning 2 density buckets including 1 Super Chat.
	for i in 1..=7 {
		if i == 4 {
			hub.publish(sample_super_chat("sc-4", "$5.00", "nice stream"));
		} else {
			hub.publish(sample_message(&format!("m-{i}"), &format!("msg {i}")));
		}
		clock.advance(Duration::from_secs(2));
	}

	let bounds = hub.bounds();
	assert_eq!(bounds.oldest_seq, Some(1));
	assert_eq!(bounds.newest_seq, Some(7));
	assert_eq!(bounds.markers.len(), 1);
	assert_eq!(bounds.markers[0].seq, 4);
	assert!(!bounds.buckets.is_empty());

	// Walk all pages via opaque cursors.
	let session = hub.session_id();
	let mut collected = Vec::new();
	let mut cursor: Option<String> = None;
	loop {
		let query = if let Some(c) = cursor.take() {
			HistoryQuery { cursor: Some(c), ..HistoryQuery::default() }
		} else {
			HistoryQuery { session: Some(session.clone()), limit: Some(3), ..HistoryQuery::default() }
		};
		let page = hub.history(&query).expect("page ok");
		assert!(page.items.len() <= 3);
		for item in &page.items {
			collected.push(item.seq);
		}
		cursor = page.next_cursor;
		if cursor.is_none() {
			break;
		}
	}
	assert_eq!(collected, vec![1, 2, 3, 4, 5, 6, 7]);

	// Capture a cursor pointing at seq 4, then force eviction past seq 4.
	let first_page =
		hub.history(&HistoryQuery { limit: Some(3), ..HistoryQuery::default() }).expect("first page");
	let stale_cursor = first_page.next_cursor.expect("cursor to seq 4");

	for i in 8..=20 {
		hub.publish(sample_message(&format!("m-{i}"), &format!("msg {i}")));
	}
	let err = hub
		.history(&HistoryQuery { cursor: Some(stale_cursor.clone()), ..HistoryQuery::default() })
		.expect_err("cursor should expire");
	assert_eq!(err.status, StatusCode::GONE);
	assert_eq!(err.code, "history.cursor_expired");
	assert_eq!(err.params["session"], json!(session));
	assert!(err.params["oldest_seq"].as_u64().unwrap() > 4);

	// Switching session invalidates old cursors with 409 history.stale_session.
	let new_session = ylc_server::SessionId::generate();
	hub.start_session(new_session.clone());
	let stale_err = hub
		.history(&HistoryQuery { cursor: Some(stale_cursor), ..HistoryQuery::default() })
		.expect_err("old session should fail");
	assert_eq!(stale_err.status, StatusCode::CONFLICT);
	assert_eq!(stale_err.code, "history.stale_session");
	assert_eq!(stale_err.params["session"], json!(new_session));
}

#[tokio::test]
async fn replay_projection_applies_removed_replacements_and_moderation_verdicts() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	hub.publish(sample_message("m-remove", "delete me"));
	hub.publish(sample_message("m-hide", "secret offensive words"));
	hub.publish(sample_super_chat("sc-mask", "$10.00", "hello badword world"));
	hub.publish(sample_message("m-replace", "version 1"));

	// Remove m-remove
	hub.publish(ChatEvent::Removed { id: MessageId::parse("m-remove").unwrap() });

	// Replace m-replace
	hub.publish(ChatEvent::Removed { id: MessageId::parse("m-replace").unwrap() });
	hub.publish(sample_message("m-replace", "version 2"));

	// Hide ordinary message m-hide
	hub.publish(ChatEvent::Moderated {
		id:      MessageId::parse("m-hide").unwrap(),
		verdict: ModerationVerdict {
			action: ModerationAction::Hide,
			reason: ModerationReason::Profanity,
			spans:  Vec::new(),
			score:  None,
		},
	});

	// Mask Super Chat sc-mask (offset 6..13 = "badword")
	hub.publish(ChatEvent::Moderated {
		id:      MessageId::parse("sc-mask").unwrap(),
		verdict: ModerationVerdict {
			action: ModerationAction::Mask,
			reason: ModerationReason::Profanity,
			spans:  vec![TextSpan { start: 6, end: 13 }],
			score:  None,
		},
	});

	let page = hub.history(&HistoryQuery::default()).expect("history");
	let payloads: Vec<Value> =
		page.items.iter().map(|e| serde_json::from_str::<Value>(&e.payload).unwrap()).collect();

	// Removed message must not appear in replay projection.
	assert!(!payloads.iter().any(|p| p["event"]["id"] == "m-remove"));

	// Replacement appears once with version 2.
	let replaced: Vec<&Value> = payloads.iter().filter(|p| p["event"]["id"] == "m-replace").collect();
	assert_eq!(replaced.len(), 1);
	assert_eq!(replaced[0]["event"]["parts"][0]["text"], "version 2");

	// Hidden message has empty parts + hide verdict; reveal returns original plain text.
	let hidden = payloads.iter().find(|p| p["event"]["id"] == "m-hide").expect("hidden stub");
	assert_eq!(hidden["event"]["parts"], json!([]));
	assert_eq!(hidden["event"]["moderation"]["action"], "hide");
	let revealed = hub.reveal(&MessageId::parse("m-hide").unwrap()).expect("reveal hidden");
	assert_eq!(revealed.text, "secret offensive words");

	// Masked Super Chat preserves amount & author while masking the matched span.
	let masked = payloads.iter().find(|p| p["event"]["id"] == "sc-mask").expect("masked superchat");
	assert_eq!(masked["event"]["amount"], "$10.00");
	assert_eq!(masked["event"]["author"]["name"], "@donor");
	assert_eq!(masked["event"]["parts"][0]["text"], "hello ******* world");
	assert_eq!(masked["event"]["moderation"]["action"], "mask");

	// Clearing session removes hidden reveal data too.
	let current = hub.session_id();
	hub.complete_stop(&current);
	let gone = hub.reveal(&MessageId::parse("m-hide").unwrap()).expect_err("cleared");
	assert_eq!(gone.status, StatusCode::NOT_FOUND);
	assert_eq!(gone.code, "history.not_found");
}

#[tokio::test]
async fn routes_static_redirect_etag_304_404_and_extra_routes() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let extra: Router<AppState> = Router::new().route("/api/custom/ping", get(|| async { "pong" }));

	let app = OverlayServer::builder()
		.hub(hub)
		.assets::<TestAssets>()
		.build()
		.expect("server built")
		.with_routes(extra)
		.router();

	// 1. GET / -> redirect to /control/
	let resp = app.clone().oneshot(Request::get("/").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(resp.status(), StatusCode::TEMPORARY_REDIRECT);
	assert_eq!(resp.headers().get(header::LOCATION).unwrap(), "/control/");

	// 2. Static file MIME, ETag, Cache-Control, and 304 Not Modified
	let resp =
		app.clone().oneshot(Request::get("/overlay").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert!(
		resp.headers().get(header::CONTENT_TYPE).unwrap().to_str().unwrap().starts_with("text/html")
	);
	let etag = resp.headers().get(header::ETAG).unwrap().to_str().unwrap().to_owned();
	assert!(etag.starts_with('"') && etag.ends_with('"'));

	let not_mod = app
		.clone()
		.oneshot(
			Request::get("/overlay").header(header::IF_NONE_MATCH, &etag).body(Body::empty()).unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);

	// 3. Unknown HTML route serves embedded 404.html with 404 status
	let resp = app
		.clone()
		.oneshot(Request::get("/nonexistent-page").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::NOT_FOUND);
	let body_404 = to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
	assert!(String::from_utf8_lossy(&body_404).contains("Custom Embedded 404"));

	// 4. Unknown API route returns JSON error code (never prose)
	let resp = app
		.clone()
		.oneshot(Request::get("/api/does-not-exist").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::NOT_FOUND);
	let err_json = read_json(resp).await;
	assert_eq!(err_json["code"], "route.not_found");
	assert_eq!(err_json["params"]["path"], "/api/does-not-exist");

	// 5. Extra route merged before fallback works
	let resp =
		app.oneshot(Request::get("/api/custom/ping").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(to_bytes(resp.into_body(), 16).await.unwrap(), "pong");

	// 6. Real WebAssets embeds the repository font files with immutable Cache-Control
	let prod_router =
		OverlayServer::builder().assets::<WebAssets>().build().expect("prod server").router();
	let font_resp = prod_router
		.oneshot(
			Request::get("/shared/fonts/lexend-deca-vietnamese-wght-normal.woff2")
				.body(Body::empty())
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(font_resp.status(), StatusCode::OK);
	assert!(
		font_resp.headers().get(header::CACHE_CONTROL).unwrap().to_str().unwrap().contains("immutable")
	);
}

#[tokio::test]
async fn routes_api_state_reveal_moderation_and_tts() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	hub.publish(sample_message("m1", "xin chào"));
	hub.publish(ChatEvent::Moderated {
		id:      MessageId::parse("m1").unwrap(),
		verdict: ModerationVerdict {
			action: ModerationAction::Hide,
			reason: ModerationReason::Profanity,
			spans:  Vec::new(),
			score:  None,
		},
	});

	let app = OverlayServer::builder()
		.hub(Arc::clone(&hub))
		.moderation(Arc::new(MockModerationPort::new()))
		.tts(Arc::new(MockTtsPort::new()))
		.assets::<TestAssets>()
		.build()
		.expect("server built")
		.router();

	let resp =
		app.clone().oneshot(Request::get("/api/state").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(read_json(resp).await["app"], "ylc");

	let resp = app
		.clone()
		.oneshot(Request::get("/api/history/reveal/m1").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(read_json(resp).await["text"], "xin chào");

	let put_body = serde_json::to_vec(&json!({
		"lists": { "vi_profanity": ["badword"] },
		"blocked_users": [],
		"settings": { "mode": "strict" }
	}))
	.unwrap();
	let resp = app
		.clone()
		.oneshot(
			Request::put("/api/moderation/lists")
				.header(header::CONTENT_TYPE, "application/json")
				.body(Body::from(put_body))
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);

	let resp = app
		.clone()
		.oneshot(Request::get("/api/moderation/lists").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(read_json(resp).await["lists"]["vi_profanity"][0], "badword");

	let resp = app
		.clone()
		.oneshot(
			Request::post("/api/moderation/test")
				.header(header::CONTENT_TYPE, "application/json")
				.body(Body::from(r#"{"text":"badword here"}"#))
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(read_json(resp).await["verdict"]["action"], "hide");

	let resp = app
		.clone()
		.oneshot(
			Request::post("/api/moderation/block")
				.header(header::CONTENT_TYPE, "application/json")
				.body(Body::from(r#"{"channel_id":"not-a-channel"}"#))
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
	assert_eq!(read_json(resp).await["code"], "moderation.invalid_channel_id");

	let resp = app
		.oneshot(
			Request::post("/api/moderation/block")
				.header(header::CONTENT_TYPE, "application/json")
				.body(Body::from(r#"{"channel_id":"UCabcdefghijklmnopqrstuv"}"#))
				.unwrap(),
		)
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(read_json(resp).await["added"], true);
}

#[tokio::test]
async fn routes_tts_audio_and_ack() {
	let app = OverlayServer::builder()
		.tts(Arc::new(MockTtsPort::new()))
		.assets::<TestAssets>()
		.build()
		.expect("server built")
		.router();

	let resp = app
		.clone()
		.oneshot(Request::get("/api/tts/clip-1.mp3").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::OK);
	assert_eq!(resp.headers().get(header::CONTENT_TYPE).unwrap(), "audio/mpeg");
	assert_eq!(to_bytes(resp.into_body(), 1024).await.unwrap(), "ID3-fake-mp3-data");

	let resp = app
		.clone()
		.oneshot(Request::get("/api/tts/missing.mp3").body(Body::empty()).unwrap())
		.await
		.unwrap();
	assert_eq!(resp.status(), StatusCode::NOT_FOUND);
	assert_eq!(read_json(resp).await["code"], "tts.not_found");

	let resp =
		app.oneshot(Request::post("/api/tts/clip-1/done").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(resp.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn ws_rpc_validates_requests_and_dispatches_supported_methods() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	hub.publish(sample_message("rpc-hidden", "secret text"));
	hub.publish(ChatEvent::Moderated {
		id:      MessageId::parse("rpc-hidden").unwrap(),
		verdict: ModerationVerdict {
			action: ModerationAction::Hide,
			reason: ModerationReason::Profanity,
			spans:  Vec::new(),
			score:  None,
		},
	});
	let moderation = Arc::new(MockModerationPort::new());
	let server = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.hub(Arc::clone(&hub))
		.moderation(moderation)
		.assets::<TestAssets>()
		.build()
		.expect("server");
	let handle = server.serve(CancellationToken::new()).await.expect("bind server");
	let mut ws = connect_ws(handle.local_addr(), "?topics=status&snapshot=0").await;

	assert_eq!(read_ws_json(&mut ws).await["event"], "status");

	let state = call_ws_rpc(&mut ws, 1, "state.get", json!({})).await;
	assert_eq!(state["result"]["app"], "ylc");

	let bounds = call_ws_rpc(&mut ws, 2, "history.bounds", json!({})).await;
	assert_eq!(bounds["result"]["high_water_seq"], 2);

	let page = call_ws_rpc(&mut ws, 3, "history.page", json!({ "limit": 10 })).await;
	assert!(!page["result"]["items"].as_array().unwrap().is_empty());

	let reveal = call_ws_rpc(&mut ws, 4, "history.reveal", json!({ "id": "rpc-hidden" })).await;
	assert_eq!(reveal["result"]["text"], "secret text");

	let lists = call_ws_rpc(&mut ws, 5, "moderation.lists.get", json!({})).await;
	assert!(lists["result"]["blocked_users"].as_array().unwrap().is_empty());

	let blocked = call_ws_rpc(
		&mut ws,
		6,
		"moderation.block",
		json!({ "channel_id": "UCabcdefghijklmnopqrstuv" }),
	)
	.await;
	assert_eq!(blocked["result"]["added"], true);

	let ping = call_ws_rpc(&mut ws, 7, "ping", json!({})).await;
	assert!(ping["result"]["server_time_ms"].as_u64().is_some());

	let subscribe = call_ws_rpc(
		&mut ws,
		8,
		"stream.subscribe",
		json!({ "topics": ["chat"], "include_snapshot": false }),
	)
	.await;
	assert_eq!(subscribe["result"]["session"], hub.session_id().as_str());
	assert_eq!(subscribe["result"]["high_water_seq"], 2);
	assert_eq!(subscribe["result"]["resumed"], false);

	let unknown = call_ws_rpc(&mut ws, 9, "not.a.method", json!({})).await;
	assert_eq!(unknown["error"]["code"], "rpc.method_not_found");

	send_ws_json(&mut ws, &json!({ "jsonrpc": "1.0", "id": 10, "method": "ping", "params": {} }))
		.await;
	let invalid = read_ws_json(&mut ws).await;
	assert_eq!(invalid["id"], 10);
	assert_eq!(invalid["error"]["code"], "rpc.invalid_request");

	ws.send(WsMessage::Text("{".into())).await.expect("send malformed JSON");
	let malformed = read_ws_json(&mut ws).await;
	assert!(malformed["id"].is_null());
	assert_eq!(malformed["error"]["code"], "rpc.parse_error");

	let oversized = json!({
		"jsonrpc": "2.0",
		"id": 11,
		"method": "ping",
		"params": { "padding": "x".repeat(64 * 1024) },
	})
	.to_string();
	ws.send(WsMessage::Text(oversized.into())).await.expect("send oversized RPC");
	let too_large = read_ws_json(&mut ws).await;
	assert!(too_large["id"].is_null());
	assert_eq!(too_large["error"]["code"], "rpc.payload_too_large");
	assert_eq!(too_large["error"]["status"], 413);

	ws.close(None).await.expect("close WebSocket");
	handle.stop().await.expect("stop server");
}

#[tokio::test]
async fn ws_topic_filter_emits_status_without_chat() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let server = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server");
	let handle = server.serve(CancellationToken::new()).await.expect("bind server");
	let mut ws = connect_ws(handle.local_addr(), "?topics=status&snapshot=0").await;
	assert_eq!(read_ws_json(&mut ws).await["event"], "status");

	hub.publish(sample_message("filtered-chat", "must not be sent"));
	let next_session = ylc_server::SessionId::generate();
	hub.start_session(next_session.clone());
	loop {
		let frame = read_ws_json(&mut ws).await;
		assert_ne!(frame["event"], "chat");
		if frame["event"] == "status" && frame["data"]["session"] == next_session.as_str() {
			break;
		}
	}

	ws.close(None).await.expect("close WebSocket");
	handle.stop().await.expect("stop server");
}

#[tokio::test]
async fn ws_delivers_500_event_burst_without_subscriber_lag() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let server = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server");
	let handle = server.serve(CancellationToken::new()).await.expect("bind server");
	let mut ws = connect_ws(handle.local_addr(), "?topics=chat&snapshot=0").await;

	for i in 1..=500 {
		hub.publish(sample_message(&format!("ws-burst-{i}"), &format!("line {i}")));
	}

	let mut sequences = Vec::with_capacity(500);
	while sequences.len() < 500 {
		let frame = read_ws_json(&mut ws).await;
		assert_ne!(frame["event"], "resync", "500 events must fit the transport buffers");
		if frame["event"] == "chat" {
			sequences.push(frame["data"]["seq"].as_u64().expect("chat sequence"));
		}
	}
	assert_eq!(sequences, (1..=500).collect::<Vec<_>>());
	assert_eq!(hub.snapshot().metrics.subscriber_lags, 0);

	ws.close(None).await.expect("close WebSocket");
	handle.stop().await.expect("stop server");
}

#[tokio::test]
async fn ws_reconnect_replays_only_events_after_matching_session_cursor() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let server = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server");
	let handle = server.serve(CancellationToken::new()).await.expect("bind server");
	let mut first = connect_ws(handle.local_addr(), "?topics=chat&snapshot=0").await;

	for i in 1..=3 {
		hub.publish(sample_message(&format!("resume-{i}"), &format!("line {i}")));
	}
	for expected in 1..=3 {
		let frame = read_ws_json(&mut first).await;
		assert_eq!(frame["data"]["seq"], expected);
	}
	first.close(None).await.expect("close first WebSocket");

	for i in 4..=6 {
		hub.publish(sample_message(&format!("resume-{i}"), &format!("line {i}")));
	}
	let query = format!("?topics=chat&snapshot=1&since_seq=3&session={}", hub.session_id().as_str());
	let mut resumed = connect_ws(handle.local_addr(), &query).await;
	let mut replayed = Vec::new();
	for _ in 0..3 {
		let frame = read_ws_json(&mut resumed).await;
		assert_eq!(frame["event"], "chat");
		assert_eq!(frame["replay"], true);
		replayed.push(frame["data"]["seq"].as_u64().unwrap());
	}
	assert_eq!(replayed, vec![4, 5, 6]);

	resumed.close(None).await.expect("close resumed WebSocket");
	handle.stop().await.expect("stop server");
}

#[tokio::test]
async fn ws_drops_queued_old_session_chat_after_new_session_status() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let old_session = hub.session_id();
	let server = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server");
	let handle = server.serve(CancellationToken::new()).await.expect("bind server");
	let mut ws = connect_ws(handle.local_addr(), "?topics=status,chat&snapshot=0").await;
	assert_eq!(read_ws_json(&mut ws).await["event"], "status");

	// No await between these operations: both broadcasts are queued before the current-thread
	// runtime can poll the stream pump, forcing its status-before-chat session transition path.
	hub.publish(sample_message("stale-session-chat", "must be discarded"));
	let new_session = ylc_server::SessionId::generate();
	hub.start_session(new_session.clone());

	let mut saw_new_status = false;
	loop {
		let frame = read_ws_json(&mut ws).await;
		if frame["event"] == "status" && frame["data"]["session"] == new_session.as_str() {
			saw_new_status = true;
			hub.publish(sample_message("fresh-session-chat", "must be delivered"));
			continue;
		}
		if saw_new_status && frame["event"] == "chat" {
			assert_ne!(frame["data"]["session"], old_session.as_str());
			assert_eq!(frame["data"]["event"]["id"], "fresh-session-chat");
			break;
		}
	}

	ws.close(None).await.expect("close WebSocket");
	handle.stop().await.expect("stop server");
}

#[tokio::test]
async fn sse_live_delivery_and_lag_resync_isolate_healthy_client() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let app = OverlayServer::builder()
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server")
		.router();

	let healthy_resp =
		app.clone().oneshot(Request::get("/api/events").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(healthy_resp.status(), StatusCode::OK);
	let healthy_stream = healthy_resp.into_body().into_data_stream();

	let lagged_resp =
		app.oneshot(Request::get("/api/events").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(lagged_resp.status(), StatusCode::OK);

	// 2,560 frames through a debug build can exceed the default cap on a slow CI runner.
	let healthy_reader = tokio::spawn(async move {
		read_sse_until_within(healthy_stream, Duration::from_secs(30), |buf| {
			buf.contains("\"id\":\"burst-2560\"")
		})
		.await
	});

	hub.publish_tts(TtsCue {
		id:       "tts-1".to_owned(),
		event_id: MessageId::parse("burst-1").unwrap(),
		session:  hub.session_id(),
		url:      "/api/tts/tts-1.mp3".to_owned(),
	});
	// The delayed subscriber's 256-frame client queue fills first; the remaining events then
	// exceed the hub's 2,048-frame broadcast ring and force a deterministic lag notification.
	for i in 1..=2_560 {
		hub.publish(sample_message(&format!("burst-{i}"), &format!("line {i}")));
		if i % 32 == 0 {
			tokio::task::yield_now().await;
		}
	}

	let healthy_text = healthy_reader.await.expect("healthy task");
	assert!(healthy_text.contains("event: status"));
	assert!(healthy_text.contains("event: tts"));
	assert!(healthy_text.contains("\"id\":\"burst-2560\""));
	assert!(!healthy_text.contains("event: resync"), "healthy client should not lag");

	let lagged_text =
		read_sse_until(lagged_resp.into_body().into_data_stream(), |buf| buf.contains("event: resync"))
			.await;
	assert!(lagged_text.contains("event: resync"), "lagged client must get resync: {lagged_text}");
	assert!(hub.snapshot().metrics.subscriber_lags > 0);
}

#[tokio::test]
async fn sse_and_history_concurrency_caps_return_busy_and_release_on_drop() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let config = ServerConfig {
		max_sse_clients: 8,
		max_history_inflight: 2,
		sse_write_timeout: Duration::from_secs(5),
		..ServerConfig::default()
	};
	let app = OverlayServer::builder()
		.config(config)
		.hub(Arc::clone(&hub))
		.assets::<TestAssets>()
		.build()
		.expect("server")
		.router();

	let mut held = Vec::new();
	for _ in 0..8 {
		let r =
			app.clone().oneshot(Request::get("/api/events").body(Body::empty()).unwrap()).await.unwrap();
		assert_eq!(r.status(), StatusCode::OK);
		held.push(r);
	}
	assert_eq!(hub.snapshot().metrics.active_sse, 8);

	let busy =
		app.clone().oneshot(Request::get("/api/events").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
	let busy_json = read_json(busy).await;
	assert_eq!(busy_json["code"], "server.busy");
	assert_eq!(busy_json["params"]["resource"], "sse");

	drop(held.pop());
	assert_eq!(hub.snapshot().metrics.active_sse, 7);

	let recovered =
		app.clone().oneshot(Request::get("/api/events").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(recovered.status(), StatusCode::OK);

	let h1 =
		app.clone().oneshot(Request::get("/api/history").body(Body::empty()).unwrap()).await.unwrap();
	let h2 =
		app.clone().oneshot(Request::get("/api/history").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(h1.status(), StatusCode::OK);
	assert_eq!(h2.status(), StatusCode::OK);
	assert_eq!(hub.snapshot().metrics.active_history, 2);

	let h_busy =
		app.oneshot(Request::get("/api/history").body(Body::empty()).unwrap()).await.unwrap();
	assert_eq!(h_busy.status(), StatusCode::SERVICE_UNAVAILABLE);
	assert_eq!(read_json(h_busy).await["code"], "server.busy");

	drop(h1);
	assert_eq!(hub.snapshot().metrics.active_history, 1);
}

#[tokio::test]
async fn serve_binds_ephemeral_port_and_maps_port_in_use() {
	let cancel = CancellationToken::new();
	let server1 = OverlayServer::builder()
		.bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.assets::<TestAssets>()
		.build()
		.expect("server1");

	let handle = server1.serve(cancel.clone()).await.expect("bind ephemeral");
	let bound = handle.local_addr();
	assert_ne!(bound.port(), 0);

	// Attempting to bind the exact same port must surface ServerError::PortInUse(port).
	let server2 =
		OverlayServer::builder().bind(bound).assets::<TestAssets>().build().expect("server2");
	let err = server2.serve(CancellationToken::new()).await.err().expect("duplicate port must fail");
	assert!(matches!(err, ServerError::PortInUse(port) if port == bound.port()));

	handle.stop().await.expect("clean shutdown");
}

struct WaitingSource {
	connect_count: Arc<AtomicUsize>,
	connected:     Arc<Notify>,
	emit_once:     bool,
	msg_prefix:    String,
}

impl ChatSource for WaitingSource {
	type Error = io::Error;

	fn connect(&mut self) -> impl Future<Output = Result<StreamInfo, Self::Error>> {
		self.connect_count.fetch_add(1, Ordering::SeqCst);
		self.connected.notify_waiters();
		std::future::ready(Ok(StreamInfo::new(VideoId::parse("dQw4w9WgXcQ").unwrap())))
	}

	async fn next_batch(&mut self) -> Result<Batch, Self::Error> {
		if !self.emit_once {
			self.emit_once = true;
			return Ok(Batch {
				events:      vec![sample_message(&format!("{}-1", self.msg_prefix), "live")],
				retry_after: Duration::from_secs(60),
			});
		}
		std::future::pending().await
	}
}

#[tokio::test]
async fn supervisor_concurrent_start_and_explicit_stop() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let supervisor =
		Arc::new(SessionSupervisor::with_grace_period(Arc::clone(&hub), Duration::from_millis(100)));

	let connect_count = Arc::new(AtomicUsize::new(0));
	let connected = Arc::new(Notify::new());
	let (r1, r2) = tokio::join!(
		supervisor.start(
			WaitingSource {
				connect_count: Arc::clone(&connect_count),
				connected:     Arc::clone(&connected),
				emit_once:     false,
				msg_prefix:    "s1".to_owned(),
			},
			FixedInterval::new(Duration::from_millis(5), 3),
		),
		supervisor.start(
			WaitingSource {
				connect_count: Arc::clone(&connect_count),
				connected:     Arc::clone(&connected),
				emit_once:     false,
				msg_prefix:    "s2".to_owned(),
			},
			FixedInterval::new(Duration::from_millis(5), 3),
		),
	);

	assert!(matches!(
		(r1, r2),
		(Ok(_), Err(SupervisorError::AlreadyRunning(_)))
			| (Err(SupervisorError::AlreadyRunning(_)), Ok(_))
	));

	tokio::time::timeout(Duration::from_secs(2), async {
		while hub.snapshot().metrics.retained_entries == 0 {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("first message captured");
	assert_eq!(connect_count.load(Ordering::SeqCst), 1);

	supervisor.stop().await.expect("stop ok");
	let after_stop = hub.snapshot();
	assert_eq!(after_stop.state, SessionState::Idle);
	assert!(!after_stop.stopping);
	assert_eq!(after_stop.metrics.retained_entries, 0);
}

#[tokio::test]
async fn supervisor_natural_end_freezes_and_repeat_cycles_discard_stale_events() {
	let clock = Arc::new(ManualClock::new(1_700_000_000_000));
	let limits = RetentionLimits { max_age: Duration::from_secs(30), ..RetentionLimits::default() };
	let hub =
		Arc::new(ChatHub::with_clock(limits, Arc::clone(&clock) as Arc<dyn ylc_server::HubClock>));
	let supervisor =
		SessionSupervisor::with_grace_period(Arc::clone(&hub), Duration::from_millis(100));

	let worker_done = Arc::new(AtomicBool::new(false));
	let worker_flag = Arc::clone(&worker_done);
	let ended_session = supervisor
		.start_with(move |ctx| {
			let pipeline_cancel = ctx.cancel.child_token();
			let pipeline = ChatPipeline::builder()
				.source(FixtureSource::from_youtube_fixtures())
				.sink(ctx.sink)
				.retry_policy(FixedInterval::new(Duration::from_millis(1), 3))
				.build()
				.unwrap();
			let pipeline_handle = tokio::spawn(pipeline.run(pipeline_cancel));
			let worker_cancel = ctx.cancel.child_token();
			let worker_handle = tokio::spawn(async move {
				worker_cancel.cancelled().await;
				worker_flag.store(true, Ordering::Release);
			});
			SessionHandles::from_pipeline(pipeline_handle).with_cancellable(worker_handle)
		})
		.await
		.expect("start fixture session");

	tokio::time::timeout(Duration::from_secs(2), async {
		while hub.snapshot().state != SessionState::Ended || !worker_done.load(Ordering::Acquire) {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("natural end and worker reap");

	let count_before_advance = hub.snapshot().metrics.retained_entries;
	assert!(count_before_advance > 0);
	assert!(hub.bounds().frozen);

	clock.advance(Duration::from_secs(600));
	assert_eq!(hub.snapshot().metrics.retained_entries, count_before_advance);
	assert_eq!(hub.bounds().session, ended_session);

	for cycle in 1..=3 {
		let stale_sink_slot = Arc::new(Mutex::new(None));
		let slot_clone = Arc::clone(&stale_sink_slot);

		let sid = supervisor
			.start_with(move |ctx| {
				*slot_clone.lock().unwrap() = Some(ctx.sink.clone());
				ctx.sink.publish(sample_message(&format!("cycle-{cycle}-live"), "ok"));
				let cancel = ctx.cancel.child_token();
				let handle = tokio::spawn(async move {
					cancel.cancelled().await;
					SessionState::Ended
				});
				SessionHandles::from_pipeline(handle)
			})
			.await
			.expect("cycle start");

		assert_eq!(hub.session_id(), sid);
		assert_eq!(hub.snapshot().metrics.retained_entries, 1);

		supervisor.stop().await.expect("cycle stop");
		assert_eq!(hub.snapshot().metrics.retained_entries, 0);

		let old_sink = stale_sink_slot.lock().unwrap().take().unwrap();
		old_sink.publish(sample_message("stale-after-stop", "must be ignored"));
		assert_eq!(hub.snapshot().metrics.retained_entries, 0);
	}

	supervisor.shutdown().await.expect("shutdown");
	assert!(supervisor.is_shutting_down());
	let rejected = supervisor
		.start(FixtureSource::from_youtube_fixtures(), FixedInterval::new(Duration::from_millis(1), 3))
		.await
		.expect_err("shutdown rejects starts");
	assert_eq!(rejected, SupervisorError::ShuttingDown);
}

#[tokio::test]
async fn production_web_assets_embed_all_required_pages_and_fonts() {
	use ylc_server::AssetStore as _;

	let store = ylc_server::RustEmbedStore::<WebAssets>::new();
	for path in [
		"index.html",
		"shared/fonts/lexend-deca-vietnamese-wght-normal.woff2",
		"shared/fonts/lexend-deca-latin-wght-normal.woff2",
		"shared/fonts/lexend-deca-latin-ext-wght-normal.woff2",
	] {
		let asset = store.get(path).unwrap_or_else(|| panic!("missing embedded asset: {path}"));
		assert!(!asset.data.is_empty(), "embedded asset must be non-empty: {path}");
	}

	let server = OverlayServer::builder().build().expect("build production server");
	let router = server.router();
	for route in ["/overlay", "/reader/", "/control/", "/control/settings.html", "/control/settings"]
	{
		let resp = router
			.clone()
			.oneshot(Request::builder().uri(route).body(Body::empty()).expect("request"))
			.await
			.expect("response");
		assert_eq!(resp.status(), StatusCode::OK, "expected 200 OK for {route}");
	}
	let not_found = router
		.oneshot(Request::builder().uri("/does-not-exist").body(Body::empty()).expect("request"))
		.await
		.expect("response");
	assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
}

#[test]
fn rejects_semaphore_limits_above_max_permits_and_invalid_injected_hub_limits() {
	let over_sse = ServerConfig {
		max_sse_clients: tokio::sync::Semaphore::MAX_PERMITS + 1,
		..ServerConfig::default()
	};
	assert!(matches!(over_sse.validate(), Err(ServerError::InvalidConfig(_))));

	let over_hist = ServerConfig {
		max_history_inflight: tokio::sync::Semaphore::MAX_PERMITS + 1,
		..ServerConfig::default()
	};
	assert!(matches!(over_hist.validate(), Err(ServerError::InvalidConfig(_))));

	// Direct public service constructors clamp without panicking.
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let _ =
		ylc_server::HistoryService::new(Arc::clone(&hub), tokio::sync::Semaphore::MAX_PERMITS + 10);
	let _ = ylc_server::StreamService::new(
		Arc::clone(&hub),
		tokio::sync::Semaphore::MAX_PERMITS + 10,
		Duration::from_secs(1),
	);

	// Injected hub with invalid retention limits (e.g. history_page_entries = 0 or density_bucket_ms = 0)
	// must be rejected by OverlayServerBuilder::build().
	let bad_page_hub = Arc::new(ChatHub::new(RetentionLimits {
		history_page_entries: 0,
		..RetentionLimits::default()
	}));
	assert!(matches!(
		OverlayServer::builder().hub(bad_page_hub).build(),
		Err(ServerError::InvalidConfig(_))
	));

	let bad_bucket_hub =
		Arc::new(ChatHub::new(RetentionLimits { density_bucket_ms: 0, ..RetentionLimits::default() }));
	assert!(matches!(
		OverlayServer::builder().hub(bad_bucket_hub).build(),
		Err(ServerError::InvalidConfig(_))
	));
}

#[tokio::test]
async fn supervisor_clamps_extreme_grace_period_without_overflow_panic() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let supervisor = SessionSupervisor::with_grace_period(Arc::clone(&hub), Duration::MAX);
	let _ = supervisor
		.start_with(|ctx| {
			let cancel = ctx.cancel.child_token();
			let handle = tokio::spawn(async move {
				cancel.cancelled().await;
				SessionState::Ended
			});
			SessionHandles::from_pipeline(handle)
		})
		.await
		.expect("start ok");
	supervisor.stop().await.expect("stop with Duration::MAX must not panic");
	assert_eq!(hub.snapshot().state, SessionState::Idle);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_publishers_preserve_strict_sse_sequence_order() {
	use futures::StreamExt as _;

	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let stream_service = ylc_server::StreamService::new(Arc::clone(&hub), 4, Duration::from_secs(5));
	let shutdown = CancellationToken::new();
	let mut stream = stream_service.open_stream(shutdown.clone()).expect("open SSE stream");

	// Consume initial status frame.
	let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
		.await
		.expect("initial frame")
		.expect("stream open");
	assert!(matches!(first, ylc_server::StreamMessage::Status(_)));

	let total_per_producer = 80_usize;
	let hub_a = Arc::clone(&hub);
	let hub_b = Arc::clone(&hub);
	let prod_a = tokio::spawn(async move {
		for idx in 0..total_per_producer {
			hub_a.publish(sample_message(&format!("a-{idx}"), "from a"));
			tokio::task::yield_now().await;
		}
	});
	let prod_b = tokio::spawn(async move {
		for idx in 0..total_per_producer {
			hub_b.publish(sample_message(&format!("b-{idx}"), "from b"));
			tokio::task::yield_now().await;
		}
	});

	let mut received_seqs = Vec::with_capacity(total_per_producer * 2);
	while received_seqs.len() < total_per_producer * 2 {
		let msg = tokio::time::timeout(Duration::from_secs(5), stream.next())
			.await
			.expect("chat event arrives without drops")
			.expect("stream stays open");
		if let ylc_server::StreamMessage::Chat(env) = msg {
			received_seqs.push(env.seq);
		}
	}

	prod_a.await.expect("producer A");
	prod_b.await.expect("producer B");
	let expected: Vec<u64> = (1..=(total_per_producer * 2) as u64).collect();
	assert_eq!(received_seqs, expected, "SSE must deliver every sequence strictly in order");
	shutdown.cancel();
}

#[tokio::test]
async fn cancelled_stop_future_retains_worker_ownership_until_reaped() {
	let hub = Arc::new(ChatHub::new(RetentionLimits::default()));
	let supervisor =
		Arc::new(SessionSupervisor::with_grace_period(Arc::clone(&hub), Duration::from_secs(5)));

	let release_blocking = Arc::new(Notify::new());
	let blocking_finished = Arc::new(AtomicBool::new(false));
	let release_clone = Arc::clone(&release_blocking);
	let finished_clone = Arc::clone(&blocking_finished);

	let _sid = supervisor
		.start_with(move |ctx| {
			let cancel = ctx.cancel.child_token();
			let pipeline = tokio::spawn(async move {
				cancel.cancelled().await;
				SessionState::Ended
			});
			let blocking = tokio::spawn(async move {
				release_clone.notified().await;
				finished_clone.store(true, Ordering::Release);
			});
			SessionHandles::from_pipeline(pipeline).with_blocking(blocking)
		})
		.await
		.expect("start session");

	// Start stop(), then drop/cancel the stop() future before the blocking worker finishes.
	let timed_out = tokio::time::timeout(Duration::from_millis(30), supervisor.stop()).await;
	assert!(timed_out.is_err(), "stop future cancelled mid-drain");
	assert!(!blocking_finished.load(Ordering::Acquire));

	// Replacement start MUST be rejected while the old blocking worker is still owned & draining.
	let start_err = supervisor
		.start_with(|ctx| {
			let cancel = ctx.cancel.child_token();
			let handle = tokio::spawn(async move {
				cancel.cancelled().await;
				SessionState::Ended
			});
			SessionHandles::from_pipeline(handle)
		})
		.await
		.expect_err("cannot start new session while previous stop is still draining");
	assert_eq!(start_err, SupervisorError::Stopping);

	// Release the blocking worker; a follow-up stop() must reap it and return cleanly to Idle.
	release_blocking.notify_waiters();
	supervisor.stop().await.expect("follow-up stop reaps retained blocking worker");
	assert!(blocking_finished.load(Ordering::Acquire));
	assert_eq!(hub.snapshot().state, SessionState::Idle);
	assert!(!hub.snapshot().stopping);
}

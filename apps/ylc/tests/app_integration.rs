//! Integration tests for YLC desktop preferences, i18n parity, control API, moderation hot-reload,
//! TTS gating, and supervised session lifecycles.

use std::{collections::{BTreeMap, BTreeSet, VecDeque}, fs, io, net::{Ipv4Addr, SocketAddr}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicU64, Ordering}}, time::Duration};

use axum::{Router, body::Body};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use ylc::{AppCommand, AppPrefs, ControlApi, DesktopController, OverlayAlign, OverlayLayout, OverlayOnly, OverlayPrefsPatch, OverlayTheme, PrefsStore, PrefsUpdatePayload, RuntimeScorer, TrayController, UiLang, UiText};
use ylc_core::{Author, Batch, ChannelId, ChatEvent, ChatMessage, ChatSource, FixedInterval, MessageId, MessagePart, ModerationAction, ModerationReason, Paid, PaidColors, PaidTier, Roles, SessionState, SourceFailure, StreamInfo, VideoId};
use ylc_server::{ChatHub, ChatStore, ModerationPort, OverlayServer, RetentionLimits, TtsPort};

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
	path: PathBuf,
}

impl TempDirGuard {
	fn new(label: &str) -> Self {
		let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
		let path =
			std::env::temp_dir().join(format!("ylc-app-test-{label}-{}-{seq}", std::process::id()));
		fs::create_dir_all(&path).expect("create temp dir");
		Self { path }
	}

	fn path(&self) -> &Path { &self.path }
}

impl Drop for TempDirGuard {
	fn drop(&mut self) { let _ = fs::remove_dir_all(&self.path); }
}

#[derive(Debug)]
enum FixtureError {
	Ended,
}

impl std::fmt::Display for FixtureError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Ended => f.write_str("fixture stream ended"),
		}
	}
}

impl std::error::Error for FixtureError {}

struct FixtureSource {
	video_id: VideoId,
	batches:  VecDeque<Vec<ChatEvent>>,
	hold:     Option<Arc<Notify>>,
}

impl FixtureSource {
	fn ending(batches: Vec<Vec<ChatEvent>>) -> Self {
		Self {
			video_id: VideoId::parse("dQw4w9WgXcQ").expect("valid video id"),
			batches:  batches.into(),
			hold:     None,
		}
	}

	fn holding(batches: Vec<Vec<ChatEvent>>, hold: Arc<Notify>) -> Self {
		Self {
			video_id: VideoId::parse("dQw4w9WgXcQ").expect("valid video id"),
			batches:  batches.into(),
			hold:     Some(hold),
		}
	}
}

impl ChatSource for FixtureSource {
	type Error = FixtureError;

	fn connect(
		&mut self,
	) -> impl std::future::Future<Output = Result<StreamInfo, Self::Error>> + Send {
		std::future::ready(Ok(StreamInfo::new(self.video_id.clone())))
	}

	async fn next_batch(&mut self) -> Result<Batch, Self::Error> {
		if let Some(events) = self.batches.pop_front() {
			return Ok(Batch { events, retry_after: Duration::from_millis(5) });
		}
		if let Some(hold) = &self.hold {
			hold.notified().await;
		}
		Err(FixtureError::Ended)
	}

	fn classify_error(&self, error: &Self::Error) -> SourceFailure {
		match error {
			FixtureError::Ended => SourceFailure::Ended,
		}
	}
}

fn build_test_app(dir: &Path) -> (Arc<DesktopController>, Router) {
	let store = PrefsStore::in_dir(dir);
	let (scorer, status) = RuntimeScorer::disabled("test_disabled");
	let controller = Arc::new(
		DesktopController::with_components(
			store,
			Arc::new(ChatHub::new(RetentionLimits::default())),
			scorer,
			status,
		)
		.expect("test controller initializes"),
	);
	let moderation: Arc<dyn ModerationPort> = Arc::clone(&controller) as Arc<dyn ModerationPort>;
	let tts: Arc<dyn TtsPort> = Arc::clone(&controller) as Arc<dyn TtsPort>;
	let router = OverlayServer::builder()
		.hub(Arc::clone(controller.hub()))
		.moderation(moderation)
		.tts(tts)
		.build()
		.expect("build overlay server")
		.with_routes(ControlApi::router(Arc::clone(&controller)))
		.router();
	(controller, router)
}

async fn send_json(
	router: &Router,
	method: &str,
	uri: &str,
	body: Option<Value>,
) -> (StatusCode, Value) {
	let mut builder = Request::builder().method(method).uri(uri);
	let req_body = if let Some(payload) = body {
		builder = builder.header("content-type", "application/json");
		Body::from(payload.to_string())
	} else {
		Body::empty()
	};
	let response = router
		.clone()
		.oneshot(builder.body(req_body).expect("build request"))
		.await
		.expect("oneshot request");
	let status = response.status();
	let bytes =
		axum::body::to_bytes(response.into_body(), 1024 * 1024).await.expect("read response body");
	let parsed = if bytes.is_empty() {
		Value::Null
	} else {
		serde_json::from_slice(&bytes).expect("parse json response")
	};
	(status, parsed)
}

fn make_author(name: &str, channel_id: Option<&str>) -> Author {
	Author {
		name:       name.to_owned(),
		channel_id: channel_id.and_then(ChannelId::parse),
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn make_message(id: &str, author: &str, channel_id: Option<&str>, text: &str) -> ChatEvent {
	ChatEvent::Message(ChatMessage {
		id:         MessageId::parse(id).expect("valid msg id"),
		author:     make_author(author, channel_id),
		t:          Some(1_700_000_000_000),
		parts:      vec![MessagePart::Text { text: text.to_owned() }],
		moderation: None,
	})
}

fn make_super_chat(id: &str, author: &str, amount: &str, text: &str) -> ChatEvent {
	ChatEvent::SuperChat(Paid {
		inner:  ChatMessage {
			id:         MessageId::parse(id).expect("valid msg id"),
			author:     make_author(author, Some("UC_SUPER_CHAT_0000000001")),
			t:          Some(1_700_000_000_500),
			parts:      vec![MessagePart::Text { text: text.to_owned() }],
			moderation: None,
		},
		amount: amount.to_owned(),
		colors: PaidColors {
			header:      None,
			body:        None,
			text:        None,
			header_text: None,
		},
		tier:   Some(PaidTier::Green),
	})
}

fn extract_placeholders(template: &str) -> BTreeSet<String> {
	let mut vars = BTreeSet::new();
	let mut chars = template.chars().peekable();
	while let Some(ch) = chars.next() {
		if ch == '{' {
			let mut name = String::new();
			let mut closed = false;
			for next in chars.by_ref() {
				if next == '}' {
					closed = true;
					break;
				}
				name.push(next);
			}
			if closed && !name.is_empty() {
				vars.insert(name);
			}
		}
	}
	vars
}

#[test]
fn i18n_catalogs_match_keys_placeholders_and_have_no_sovereignty_keys() {
	let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
	let vi_path = manifest_dir.join("../../web/src/i18n/vi.json");
	let en_path = manifest_dir.join("../../web/src/i18n/en.json");

	let vi_raw = fs::read_to_string(&vi_path).expect("read vi.json");
	let en_raw = fs::read_to_string(&en_path).expect("read en.json");

	let vi_map: BTreeMap<String, String> = serde_json::from_str(&vi_raw).expect("parse vi.json");
	let en_map: BTreeMap<String, String> = serde_json::from_str(&en_raw).expect("parse en.json");

	let vi_keys: BTreeSet<&String> = vi_map.keys().collect();
	let en_keys: BTreeSet<&String> = en_map.keys().collect();
	assert_eq!(vi_keys, en_keys, "vi.json and en.json must contain identical key sets");

	for (key, vi_val) in &vi_map {
		assert!(
			!key.to_ascii_lowercase().contains("sovereignty"),
			"unexpected sovereignty i18n key found: {key}"
		);
		let en_val = &en_map[key];
		assert!(!vi_val.trim().is_empty(), "empty vi translation for {key}");
		assert!(!en_val.trim().is_empty(), "empty en translation for {key}");
		let vi_vars = extract_placeholders(vi_val);
		let en_vars = extract_placeholders(en_val);
		assert_eq!(
			vi_vars, en_vars,
			"placeholder mismatch for key `{key}`: vi={vi_vars:?}, en={en_vars:?}"
		);
	}

	assert_eq!(UiLang::from_locale("vi_VN.UTF-8"), UiLang::Vi);
	assert_eq!(UiLang::from_locale("en_US.UTF-8"), UiLang::En);
	for variant in [
		UiText::OpenControl,
		UiText::OpenReader,
		UiText::CopyObsUrl,
		UiText::Quit,
		UiText::StatusIdle,
		UiText::StatusConnecting,
		UiText::StatusLive,
		UiText::StatusReconnecting,
		UiText::StatusEnded,
		UiText::StatusFailed,
		UiText::StatusStopping,
		UiText::PortInUseTitle,
		UiText::PortInUseBody,
	] {
		assert!(!variant.text().is_empty());
		assert!(!variant.text().starts_with("Status:"));
	}
}

#[test]
fn tray_embedded_icon_decodes_and_menu_ids_map_commands() {
	let icon = TrayController::decode_embedded_icon().expect("embedded icon PNG must decode");
	let _ = icon;
	assert_eq!(
		TrayController::command_for_menu_id(&muda::MenuId::new("ylc.open_control")),
		Some(AppCommand::OpenControl)
	);
	assert_eq!(
		TrayController::command_for_menu_id(&muda::MenuId::new("ylc.open_reader")),
		Some(AppCommand::OpenReader)
	);
	assert_eq!(
		TrayController::command_for_menu_id(&muda::MenuId::new("ylc.copy_obs_url")),
		Some(AppCommand::CopyObsUrl)
	);
	assert_eq!(
		TrayController::command_for_menu_id(&muda::MenuId::new("ylc.quit")),
		Some(AppCommand::Quit)
	);
	assert_eq!(TrayController::command_for_menu_id(&muda::MenuId::new("ylc.status")), None);
}

#[tokio::test]
async fn prefs_and_secrets_atomic_persistence_masking_and_permissions() {
	let temp = TempDirGuard::new("prefs");
	let (controller, router) = build_test_app(temp.path());
	let secret_key = "AIzaSyTestSecretKeyValue1234567890ABCD";

	// Update preferences + secret key through PUT /api/prefs
	let update = PrefsUpdatePayload {
		lang: Some(UiLang::En),
		port: Some(8181),
		open_browser_on_start: Some(false),
		auto_reconnect: Some(true),
		overlay: Some(OverlayPrefsPatch {
			max: Some(10),
			align: Some(OverlayAlign::Right),
			only: Some(OverlayOnly::Paid),
			theme: Some(OverlayTheme::HighContrast),
			layout: Some(OverlayLayout::Big),
			..OverlayPrefsPatch::default()
		}),
		cloud_api_key: Some(secret_key.to_owned()),
		..PrefsUpdatePayload::default()
	};

	// Verify Debug redacts the cloud API key
	let debug_str = format!("{update:?}");
	assert!(!debug_str.contains(secret_key), "Debug output must never contain raw API key");
	assert!(debug_str.contains("[REDACTED]"));

	let (status, put_body) = send_json(
		&router,
		"PUT",
		"/api/prefs",
		Some(serde_json::to_value(&update).expect("serialize update")),
	)
	.await;
	assert_eq!(status, StatusCode::OK);
	let raw_json = put_body.to_string();
	assert!(!raw_json.contains(secret_key), "PUT /api/prefs response must never contain raw API key");

	let parsed: AppPrefs = serde_json::from_value(put_body).expect("deserialize AppPrefs");
	assert_eq!(parsed.lang, UiLang::En);
	assert_eq!(parsed.port, 8181);
	assert!(!parsed.open_browser_on_start);
	assert!(parsed.auto_reconnect);
	assert_eq!(parsed.overlay.align, OverlayAlign::Right);
	assert_eq!(parsed.overlay.only, OverlayOnly::Paid);
	assert_eq!(parsed.overlay.theme, OverlayTheme::HighContrast);
	assert_eq!(parsed.overlay.layout, OverlayLayout::Big);
	assert!(parsed.has_cloud_api_key);
	assert_eq!(parsed.cloud_api_key_masked.as_deref(), Some("AIza••••ABCD"));

	// Verify GET /api/prefs also masks and omits raw key
	let (get_status, get_body) = send_json(&router, "GET", "/api/prefs", None).await;
	assert_eq!(get_status, StatusCode::OK);
	assert!(!get_body.to_string().contains(secret_key));

	// Verify prefs.json never stores the raw key
	let prefs_file_raw =
		fs::read_to_string(controller.store().prefs_path()).expect("read prefs.json");
	assert!(!prefs_file_raw.contains(secret_key), "prefs.json must never contain cloud API key");

	// Verify secrets.json exists with mode 0600 on Unix
	let secrets_path = controller.store().secrets_path();
	assert!(secrets_path.is_file(), "secrets.json must be created");
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let mode = fs::metadata(&secrets_path).expect("stat secrets.json").permissions().mode() & 0o777;
		assert_eq!(mode, 0o600, "secrets.json must have 0600 permissions, got {mode:o}");
	}

	// Reload from disk into a fresh PrefsStore and verify persistence
	let reloaded_store = PrefsStore::in_dir(temp.path());
	let reloaded_prefs = reloaded_store.load();
	assert_eq!(reloaded_prefs.lang, UiLang::En);
	assert_eq!(reloaded_prefs.port, 8181);
	let overlay_query = reloaded_prefs.overlay.to_query_string(UiLang::En);
	assert!(overlay_query.contains("max=10"));
	assert!(!overlay_query.contains("scale="));
	assert_eq!(reloaded_store.load_cloud_api_key().as_deref(), Some(secret_key));

	// Reset via POST /api/prefs/reset clears secrets and restores defaults
	let (reset_status, reset_body) = send_json(&router, "POST", "/api/prefs/reset", None).await;
	assert_eq!(reset_status, StatusCode::OK);
	let reset_prefs: AppPrefs = serde_json::from_value(reset_body).expect("parse reset AppPrefs");
	assert_eq!(reset_prefs.port, 7878);
	assert!(!reset_prefs.has_cloud_api_key);
	assert!(reset_prefs.cloud_api_key_masked.is_none());
	assert!(!secrets_path.exists(), "secrets.json should be removed after reset");
}

#[tokio::test]
async fn control_api_rejects_invalid_target_and_hot_reloads_moderation() {
	let temp = TempDirGuard::new("api-mod");
	let (_controller, router) = build_test_app(temp.path());

	// 1. Invalid target returns 400 { "code": "target.invalid", "params": { ... } }
	let (status, err_body) = send_json(
		&router,
		"POST",
		"/api/session",
		Some(json!({ "input": "https://example.com/not-youtube" })),
	)
	.await;
	assert_eq!(status, StatusCode::BAD_REQUEST);
	assert_eq!(err_body["code"], "target.invalid");
	assert_eq!(err_body["params"]["input"], "https://example.com/not-youtube");

	// 2. GET /api/moderation/lists returns seeded lists & settings
	let (get_status, mut mod_payload) =
		send_json(&router, "GET", "/api/moderation/lists", None).await;
	assert_eq!(get_status, StatusCode::OK);
	assert!(mod_payload["lists"]["vi_profanity"].as_array().is_some_and(|a| !a.is_empty()));
	assert_eq!(mod_payload["settings"]["hide_links"], true);
	assert_eq!(mod_payload["settings"]["max_message_chars"], 300);

	// 3. Test built-in spam link, long text, profanity, and clean safe phrase
	let (s1, r1) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "xem ngay https://spam.example.com/win" })),
	)
	.await;
	assert_eq!(s1, StatusCode::OK);
	assert_eq!(r1["verdict"]["action"], "hide");
	assert_eq!(r1["verdict"]["reason"]["kind"], "spam");
	assert_eq!(r1["verdict"]["reason"]["spam_kind"], "link");

	let (s2, r2) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "chủ tịch xã mình hiền lắm" })),
	)
	.await;
	assert_eq!(s2, StatusCode::OK);
	assert!(r2["verdict"].is_null());

	let (s3, r3) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "customphrase_xyz chưa bị chặn" })),
	)
	.await;
	assert_eq!(s3, StatusCode::OK);
	assert!(r3["verdict"].is_null());

	// 4. Hot-reload via PUT /api/moderation/lists adding a custom rule and shorter max_message_chars
	mod_payload["lists"]["custom"] = json!(["~customphrase_xyz"]);
	mod_payload["settings"]["max_message_chars"] = json!(20);
	let (put_status, _) = send_json(&router, "PUT", "/api/moderation/lists", Some(mod_payload)).await;
	assert_eq!(put_status, StatusCode::OK);

	let (s4, r4) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "customphrase_xyz đã bị chặn" })),
	)
	.await;
	assert_eq!(s4, StatusCode::OK);
	assert_eq!(r4["verdict"]["action"], "hide");
	assert_eq!(r4["verdict"]["reason"]["kind"], "profanity");

	let (s5, r5) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "tin nhắn này dài hơn hai mươi ký tự rất nhiều" })),
	)
	.await;
	assert_eq!(s5, StatusCode::OK);
	assert_eq!(r5["verdict"]["reason"]["kind"], "spam");
	assert_eq!(r5["verdict"]["reason"]["spam_kind"], "long_text");

	// 5. Block user via POST /api/moderation/block and verify immediate enforcement
	let channel = "UC_BLOCKED_TEST_00000001";
	let (blk_status, blk_body) =
		send_json(&router, "POST", "/api/moderation/block", Some(json!({ "channel_id": channel })))
			.await;
	assert_eq!(blk_status, StatusCode::OK);
	assert_eq!(blk_body["channel_id"], channel);
	assert_eq!(blk_body["added"], true);

	let (s6, r6) = send_json(
		&router,
		"POST",
		"/api/moderation/test",
		Some(json!({ "text": "xin chào các bạn", "channel_id": channel })),
	)
	.await;
	assert_eq!(s6, StatusCode::OK);
	assert_eq!(r6["verdict"]["action"], "hide");
	assert_eq!(r6["verdict"]["reason"]["kind"], "blocked_user");
}

#[tokio::test]
async fn session_streams_through_moderation_masks_paid_skips_tts_and_manages_lifecycle() {
	let temp = TempDirGuard::new("session-lifecycle");
	let (controller, _router) = build_test_app(temp.path());

	let mut tts_rx = controller.hub().subscribe().tts_rx;

	// Session 1: natural end with clean message, regular profanity, and paid Super Chat with profanity
	let events = vec![
		make_message("m-clean", "An", Some("UC_USER_CLEAN_0000000001"), "xin chào các bạn"),
		make_message("m-profane", "Bad", Some("UC_USER_BAD_000000000001"), "đ.m mày"),
		make_super_chat("sc-profane", "Donor", "₫50.000", "đm donate ly trà sữa"),
	];
	let source1 = FixtureSource::ending(vec![events]);
	let snap1 = controller
		.start_custom_session(source1, FixedInterval::new(Duration::from_millis(5), 1))
		.await
		.expect("start session 1");
	let session1 = snap1.session;

	// Wait until the fixture naturally finishes and freezes the replay window
	let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
	while tokio::time::Instant::now() < deadline {
		if matches!(controller.hub().snapshot().state, SessionState::Ended)
			&& controller.hub().bounds().frozen
		{
			break;
		}
		tokio::time::sleep(Duration::from_millis(15)).await;
	}

	assert!(matches!(controller.hub().snapshot().state, SessionState::Ended));
	assert!(controller.hub().bounds().frozen, "natural end must freeze retained history");

	let page =
		controller.hub().history(&ylc_server::HistoryQuery::default()).expect("query frozen history");
	assert_eq!(page.session, session1);
	assert_eq!(page.items.len(), 3);

	let decoded: Vec<Value> = page
		.items
		.iter()
		.map(|env| serde_json::from_str(&env.payload).expect("parse envelope"))
		.collect();

	// Clean message has no moderation verdict
	assert_eq!(decoded[0]["event"]["id"], "m-clean");
	assert!(
		decoded[0]["event"].get("moderation").is_none() || decoded[0]["event"]["moderation"].is_null()
	);

	// Regular profanity is hidden
	assert_eq!(decoded[1]["event"]["id"], "m-profane");
	assert_eq!(decoded[1]["event"]["moderation"]["action"], "hide");
	assert_eq!(decoded[1]["event"]["moderation"]["reason"]["kind"], "profanity");

	// Paid Super Chat with profanity is downgraded to mask (preserving author/amount) and skips TTS
	assert_eq!(decoded[2]["event"]["id"], "sc-profane");
	assert_eq!(decoded[2]["event"]["amount"], "₫50.000");
	assert_eq!(decoded[2]["event"]["moderation"]["action"], "mask");
	assert_eq!(decoded[2]["event"]["moderation"]["reason"]["kind"], "profanity");
	assert!(tts_rx.try_recv().is_err(), "moderated Super Chat must never emit a TTS cue");

	// Explicit Stop clears retained history and returns to Idle
	let stopped = controller.stop_session().await.expect("stop session 1");
	assert_eq!(stopped.state, SessionState::Idle);
	assert_eq!(stopped.metrics.retained_entries, 0);

	// Session 2: hold open, verify active events, then stop & restart leaving zero old-session events
	let hold = Arc::new(Notify::new());
	let source2 = FixtureSource::holding(
		vec![vec![make_message("m-s2", "Binh", Some("UC_USER_BINH_00000000001"), "chào buổi tối")]],
		Arc::clone(&hold),
	);
	let snap2 = controller
		.start_custom_session(source2, FixedInterval::new(Duration::from_millis(5), 1))
		.await
		.expect("start session 2");
	let session2 = snap2.session;
	assert_ne!(session1, session2);

	let deadline2 = tokio::time::Instant::now() + Duration::from_secs(3);
	while tokio::time::Instant::now() < deadline2 {
		if controller.hub().snapshot().metrics.retained_entries >= 1 {
			break;
		}
		tokio::time::sleep(Duration::from_millis(15)).await;
	}

	let page2 = controller
		.hub()
		.history(&ylc_server::HistoryQuery::default())
		.expect("query session 2 history");
	assert_eq!(page2.session, session2);
	assert_eq!(page2.items.len(), 1);
	let item2: Value = serde_json::from_str(&page2.items[0].payload).expect("parse item 2");
	assert_eq!(item2["event"]["id"], "m-s2");
	assert_ne!(item2["event"]["id"], "m-clean");

	let after_stop = controller.stop_session().await.expect("stop session 2");
	assert_eq!(after_stop.state, SessionState::Idle);
	assert_eq!(after_stop.metrics.retained_entries, 0);

	controller.shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn probe_existing_instance_detects_ylc_and_rejects_foreign_listener() -> io::Result<()> {
	let temp = TempDirGuard::new("probe");
	let store = PrefsStore::in_dir(temp.path());
	let (scorer, status) = RuntimeScorer::disabled("test");
	let controller = Arc::new(
		DesktopController::with_components(
			store,
			Arc::new(ChatHub::new(RetentionLimits::default())),
			scorer,
			status,
		)
		.expect("test controller initializes"),
	);
	let cancel = CancellationToken::new();
	let handle = OverlayServer::builder()
		.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
		.hub(Arc::clone(controller.hub()))
		.build()
		.expect("build server")
		.with_routes(ControlApi::router(controller))
		.serve(cancel)
		.await
		.expect("serve ephemeral server");

	let ylc_port = handle.local_addr().port();
	assert!(
		DesktopController::probe_existing_instance(ylc_port).await,
		"probe must recognize a running YLC server"
	);
	handle.stop().await.expect("stop server");

	// Foreign HTTP server returning different JSON
	let listener = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
	let foreign_port = listener.local_addr()?.port();
	let foreign_task = tokio::spawn(async move {
		if let Ok((mut socket, _)) = listener.accept().await {
			use tokio::io::{AsyncReadExt, AsyncWriteExt};
			let mut buf = [0_u8; 512];
			let _ = socket.read(&mut buf).await;
			let _ = socket
				.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 17\r\n\r\n{\"app\":\"foreign\"}")
				.await;
		}
	});
	assert!(
		!DesktopController::probe_existing_instance(foreign_port).await,
		"probe must reject non-YLC HTTP services"
	);
	let _ = foreign_task.await;

	// Unused closed port returns false
	assert!(!DesktopController::probe_existing_instance(ylc_port).await);
	Ok(())
}

#[test]
fn moderation_verdict_enum_sanity() {
	assert_ne!(ModerationAction::Hide, ModerationAction::Mask);
	assert_ne!(ModerationReason::Profanity, ModerationReason::BlockedUser);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_prefs_writes_never_regress_on_disk() {
	let temp = TempDirGuard::new("prefs-race");
	let store = PrefsStore::in_dir(temp.path());
	let (scorer, status) = RuntimeScorer::disabled("test");
	let controller = Arc::new(
		DesktopController::with_components(
			store.clone(),
			Arc::new(ChatHub::new(RetentionLimits::default())),
			scorer,
			status,
		)
		.expect("controller initializes"),
	);

	let mut tasks = Vec::new();
	for idx in 0..16_u16 {
		let ctrl = Arc::clone(&controller);
		tasks.push(tokio::task::spawn_blocking(move || {
			let mut patch = PrefsUpdatePayload::default();
			if idx % 2 == 0 {
				patch.port = Some(7900 + idx);
			} else {
				patch.last_url = Some(format!("https://www.youtube.com/watch?v=dQw4w9WgX{idx:02}"));
			}
			ctrl.update_prefs(&patch).expect("update prefs succeeds");
		}));
	}
	for task in tasks {
		task.await.expect("writer task joined");
	}

	let expected = controller.prefs_snapshot();
	let on_disk = store.load();
	assert_eq!(on_disk.port, expected.port, "disk prefs.json port must match final in-memory state");
	assert_eq!(
		on_disk.last_url, expected.last_url,
		"disk prefs.json last_url must match final in-memory state"
	);
}

#[tokio::test]
async fn reader_prefs_patch_round_trips_through_http_and_restart() {
	let temp = TempDirGuard::new("reader-prefs");
	let (_controller, router) = build_test_app(temp.path());

	let (put_status, put_body) = send_json(
		&router,
		"PUT",
		"/api/prefs",
		Some(json!({
			"reader": {
				"font_size": 31,
				"rail_auto_collapse_sec": 45,
				"density": "compact",
				"theme": "dark",
				"rate": 2.0,
				"only_members": true,
				"only_mentions": true,
				"only_questions": false,
				"mention_handle": "@ylc",
				"hide_commands": true,
				"merge_repeats": false,
				"pause_on_hover": false,
				"highlight_keywords": "rust, vietnam",
				"rail_locked": true,
				"show_timeline": true
			}
		})),
	)
	.await;
	assert_eq!(put_status, StatusCode::OK);
	assert_eq!(put_body["reader"]["font_size"], 31);
	assert_eq!(put_body["reader"]["density"], "compact");
	assert_eq!(put_body["reader"]["mention_handle"], "@ylc");

	let (patch_status, patch_body) = send_json(
		&router,
		"PUT",
		"/api/prefs",
		Some(json!({ "reader": { "font_size": 27, "only_questions": true } })),
	)
	.await;
	assert_eq!(patch_status, StatusCode::OK);
	assert_eq!(patch_body["reader"]["font_size"], 27);
	assert_eq!(patch_body["reader"]["only_questions"], true);
	assert_eq!(patch_body["reader"]["theme"], "dark", "partial patch must preserve other fields");
	assert_eq!(patch_body["reader"]["rate"], 2.0);

	drop(router);
	let (_restarted_controller, restarted_router) = build_test_app(temp.path());
	let (get_status, get_body) = send_json(&restarted_router, "GET", "/api/prefs", None).await;
	assert_eq!(get_status, StatusCode::OK);
	assert_eq!(get_body["reader"], patch_body["reader"]);
}

#[tokio::test]
async fn blocked_user_metadata_persists_across_restart_and_unblock_deletes_it() {
	let temp = TempDirGuard::new("blocked-restart");
	let channel = "UC_BLOCK_RESTART_0000001";
	let reason = "manual_from_reader";
	let message = "triggering message retained for review";

	{
		let (_controller, router) = build_test_app(temp.path());
		let (status, _) = send_json(
			&router,
			"POST",
			"/api/moderation/block",
			Some(json!({
				"channel_id": channel,
				"name": "Restart User",
				"reason": reason,
				"message_text": message
			})),
		)
		.await;
		assert_eq!(status, StatusCode::OK);
	}

	{
		let (_controller, router) = build_test_app(temp.path());
		let (status, body) = send_json(&router, "GET", "/api/moderation/lists", None).await;
		assert_eq!(status, StatusCode::OK);
		let records = body["blocked_user_records"].as_array().expect("blocked_user_records array");
		let record = records
			.iter()
			.find(|record| record["channel_id"] == channel)
			.expect("blocked record survives restart");
		assert_eq!(record["author_name"], "Restart User");
		assert_eq!(record["reason"], reason);
		assert_eq!(record["last_message"], message);
		let blocked_at = record["blocked_at"].as_i64().expect("blocked_at timestamp");
		let updated_at = record["updated_at"].as_i64().expect("updated_at timestamp");
		assert!(blocked_at > 0);
		assert!(updated_at >= blocked_at);

		let (delete_status, _) =
			send_json(&router, "DELETE", &format!("/api/moderation/block/{channel}"), None).await;
		assert_eq!(delete_status, StatusCode::NO_CONTENT);
	}

	let (_controller, router) = build_test_app(temp.path());
	let (status, body) = send_json(&router, "GET", "/api/moderation/lists", None).await;
	assert_eq!(status, StatusCode::OK);
	assert!(
		body["blocked_user_records"]
			.as_array()
			.expect("blocked_user_records array")
			.iter()
			.all(|record| record["channel_id"] != channel),
		"unblocked record must stay deleted after restart"
	);
}

#[tokio::test]
async fn legacy_prefs_blocklist_is_imported_once_then_removed_from_prefs() {
	let temp = TempDirGuard::new("legacy-blocked");
	let channel = "UC_LEGACY_BLOCK_00000001";
	let store = PrefsStore::in_dir(temp.path());
	fs::write(
		store.prefs_path(),
		serde_json::to_vec_pretty(&json!({ "blocked_users": [channel] }))
			.expect("serialize legacy prefs"),
	)
	.expect("write legacy prefs.json");

	{
		let (_controller, router) = build_test_app(temp.path());
		let (status, body) = send_json(&router, "GET", "/api/moderation/lists", None).await;
		assert_eq!(status, StatusCode::OK);
		assert!(
			body["blocked_user_records"]
				.as_array()
				.expect("blocked_user_records array")
				.iter()
				.any(|record| record["channel_id"] == channel),
			"legacy block must be imported into SQLite"
		);
	}

	let migrated_prefs: Value =
		serde_json::from_slice(&fs::read(store.prefs_path()).expect("read migrated prefs.json"))
			.expect("parse migrated prefs.json");
	assert!(
		migrated_prefs.get("blocked_users").is_none()
			|| migrated_prefs["blocked_users"].as_array().is_some_and(Vec::is_empty),
		"legacy blocked_users must be cleared after successful import"
	);

	let (_controller, router) = build_test_app(temp.path());
	let (status, body) = send_json(&router, "GET", "/api/moderation/lists", None).await;
	assert_eq!(status, StatusCode::OK);
	assert!(
		body["blocked_user_records"]
			.as_array()
			.expect("blocked_user_records array")
			.iter()
			.any(|record| record["channel_id"] == channel),
		"imported block must survive a later restart without the legacy source field"
	);
}

#[tokio::test]
async fn reset_prefs_preserves_sqlite_blocks_and_moderation_log_but_clear_log_does_not_unblock() {
	let temp = TempDirGuard::new("reset-sqlite-state");
	let (controller, router) = build_test_app(temp.path());
	let channel = "UC_RESET_BLOCK_000000001";

	let (block_status, _) = send_json(
		&router,
		"POST",
		"/api/moderation/block",
		Some(json!({
			"channel_id": channel,
			"name": "Persistent User",
			"reason": "manual",
			"message_text": "keep this metadata"
		})),
	)
	.await;
	assert_eq!(block_status, StatusCode::OK);

	let (prefs_status, _) = send_json(
		&router,
		"PUT",
		"/api/prefs",
		Some(json!({ "reader": { "font_size": 35, "theme": "dark", "show_timeline": true } })),
	)
	.await;
	assert_eq!(prefs_status, StatusCode::OK);

	let source = FixtureSource::ending(vec![vec![
		make_message("m-log-hide", "Logged User", Some(channel), "message from blocked user"),
		make_super_chat("m-log-mask", "Masked Donor", "₫20.000", "đm masked paid text"),
	]]);
	controller
		.start_custom_session(source, FixedInterval::new(Duration::from_millis(5), 1))
		.await
		.expect("start moderation log fixture");

	let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
	let log_body = loop {
		let (status, body) = send_json(&router, "GET", "/api/moderation/log?limit=100", None).await;
		assert_eq!(status, StatusCode::OK);
		if body.as_array().is_some_and(|entries| entries.len() >= 2) {
			break body;
		}
		assert!(tokio::time::Instant::now() < deadline, "moderation log writer timed out");
		tokio::time::sleep(Duration::from_millis(20)).await;
	};
	let entries = log_body.as_array().expect("moderation log response array");
	assert!(entries.iter().any(|entry| {
		entry["message_id"] == "m-log-hide"
			&& entry["action"] == "hide"
			&& entry["message_text"] == "message from blocked user"
	}));
	assert!(entries.iter().any(|entry| {
		entry["message_id"] == "m-log-mask"
			&& entry["action"] == "mask"
			&& entry["message_text"] == "đm masked paid text"
	}));

	drop(router);
	controller.stop_session().await.expect("stop fixture session");
	drop(controller);
	let (_controller, router) = build_test_app(temp.path());
	let (status, after_restart) = send_json(&router, "GET", "/api/moderation/log", None).await;
	assert_eq!(status, StatusCode::OK);
	assert_eq!(after_restart, log_body);

	let (reset_status, reset_body) = send_json(&router, "POST", "/api/prefs/reset", None).await;
	assert_eq!(reset_status, StatusCode::OK);
	assert_eq!(reset_body["reader"]["font_size"], 24);
	assert_eq!(reset_body["reader"]["theme"], "light");
	assert_eq!(reset_body["reader"]["show_timeline"], false);

	let (lists_status, lists_body) = send_json(&router, "GET", "/api/moderation/lists", None).await;
	assert_eq!(lists_status, StatusCode::OK);
	assert!(
		lists_body["blocked_user_records"]
			.as_array()
			.expect("blocked_user_records array")
			.iter()
			.any(|record| record["channel_id"] == channel),
		"preference reset must preserve SQLite blocks"
	);
	let (log_status, log_after_reset) =
		send_json(&router, "GET", "/api/moderation/log?limit=100", None).await;
	assert_eq!(log_status, StatusCode::OK);
	assert!(
		log_after_reset.as_array().is_some_and(|entries| entries.len() >= 2),
		"preference reset must preserve SQLite moderation log"
	);

	let (clear_status, _) = send_json(&router, "DELETE", "/api/moderation/log", None).await;
	assert_eq!(clear_status, StatusCode::NO_CONTENT);
	let (_, cleared_body) = send_json(&router, "GET", "/api/moderation/log?limit=100", None).await;
	assert_eq!(cleared_body, json!([]));
	let (_, lists_after_clear) = send_json(&router, "GET", "/api/moderation/lists", None).await;
	assert!(
		lists_after_clear["blocked_user_records"]
			.as_array()
			.expect("blocked_user_records array")
			.iter()
			.any(|record| record["channel_id"] == channel),
		"clearing the log must not unblock users"
	);
}

//! Integration tests for providers, fallback, LRU caching, audio store, and sequential playback queue.

use std::{io::{BufRead, BufReader, Read, Write}, net::TcpListener, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, thread, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use ylc_tts::{ApiKey, Audio, AudioStore, Cached, CloudVoice, Fallback, FallbackError, GoogleCloudTts, GoogleTranslateTts, TtsError, TtsLang, TtsProvider, TtsQueue, TtsQueueConfig, Utterance};

struct FakeProvider {
	fail_times: AtomicUsize,
	calls:      AtomicUsize,
	max_chars:  usize,
	delay:      Duration,
	payload:    Mutex<Vec<u8>>,
	error_kind: Mutex<fn() -> TtsError>,
}

impl FakeProvider {
	fn succeeding(payload: &[u8]) -> Arc<Self> {
		Arc::new(Self {
			fail_times: AtomicUsize::new(0),
			calls:      AtomicUsize::new(0),
			max_chars:  200,
			delay:      Duration::ZERO,
			payload:    Mutex::new(payload.to_vec()),
			error_kind: Mutex::new(|| TtsError::RateLimited),
		})
	}

	fn failing_times(fail_times: usize, payload: &[u8], error_kind: fn() -> TtsError) -> Arc<Self> {
		Arc::new(Self {
			fail_times: AtomicUsize::new(fail_times),
			calls:      AtomicUsize::new(0),
			max_chars:  200,
			delay:      Duration::ZERO,
			payload:    Mutex::new(payload.to_vec()),
			error_kind: Mutex::new(error_kind),
		})
	}

	fn slow(delay: Duration, payload: &[u8]) -> Arc<Self> {
		Arc::new(Self {
			fail_times: AtomicUsize::new(0),
			calls: AtomicUsize::new(0),
			max_chars: 200,
			delay,
			payload: Mutex::new(payload.to_vec()),
			error_kind: Mutex::new(|| TtsError::Timeout),
		})
	}

	fn calls(&self) -> usize { self.calls.load(Ordering::SeqCst) }
}

impl TtsProvider for FakeProvider {
	type Error = TtsError;

	fn max_chars(&self) -> usize { self.max_chars }

	fn error_code(&self, error: &Self::Error) -> &'static str { error.code() }

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		self.calls.fetch_add(1, Ordering::SeqCst);
		if !self.delay.is_zero() {
			tokio::time::sleep(self.delay).await;
		}
		if self.fail_times.load(Ordering::SeqCst) > 0 {
			let prev = self.fail_times.fetch_sub(1, Ordering::SeqCst);
			if prev > 0 {
				let make_err = *self.error_kind.lock().unwrap();
				return Err(make_err());
			}
		}
		let mut bytes = self.payload.lock().unwrap().clone();
		if bytes.is_empty() {
			bytes.extend_from_slice(text.as_bytes());
		}
		Audio::mpeg(bytes)
	}
}

fn utterance(id: &str, text: &str) -> Utterance {
	Utterance { event_id: id.to_owned(), text: text.to_owned(), lang: TtsLang::Vi }
}

#[tokio::test]
async fn fallback_uses_secondary_on_primary_failure_and_reports_errors() {
	let primary = FakeProvider::failing_times(1, b"primary", || TtsError::RateLimited);
	let secondary = FakeProvider::succeeding(b"secondary");
	let fallback = Fallback::new(Arc::clone(&primary), Some(Arc::clone(&secondary)));

	let first = fallback.synthesize("xin chào").await.unwrap();
	assert_eq!(first.bytes().as_ref(), b"secondary");
	assert_eq!(primary.calls(), 1);
	assert_eq!(secondary.calls(), 1);

	let second = fallback.synthesize("xin chào").await.unwrap();
	assert_eq!(second.bytes().as_ref(), b"primary");
	assert_eq!(primary.calls(), 2);
	assert_eq!(secondary.calls(), 1);

	let failing_primary = FakeProvider::failing_times(5, b"p", || TtsError::RateLimited);
	let failing_secondary = FakeProvider::failing_times(5, b"s", || TtsError::Unauthorized);
	let both_fail = Fallback::new(failing_primary, Some(failing_secondary));
	let err = both_fail.synthesize("test").await.unwrap_err();
	assert!(matches!(err, FallbackError::BothFailed {
		primary:   TtsError::RateLimited,
		secondary: TtsError::Unauthorized,
	}));
	assert_eq!(both_fail.error_code(&err), "tts.unauthorized");

	let no_secondary = Fallback::<Arc<FakeProvider>, Arc<FakeProvider>>::new(
		FakeProvider::failing_times(1, b"p", || TtsError::RateLimited),
		None,
	);
	let err = no_secondary.synthesize("test").await.unwrap_err();
	assert!(matches!(err, FallbackError::PrimaryOnly(TtsError::RateLimited)));
}

#[tokio::test]
async fn cached_provider_deduplicates_evicts_lru_and_skips_oversized_clips() {
	let inner = FakeProvider::succeeding(b"");
	let cached = Cached::with_limits(Arc::clone(&inner), 2, 16).with_max_clip_bytes(8);

	// Cache hit avoids second inner call.
	let a1 = cached.synthesize("aaaa").await.unwrap();
	let a2 = cached.synthesize("aaaa").await.unwrap();
	assert_eq!(a1, a2);
	assert_eq!(inner.calls(), 1);
	assert_eq!(cached.len(), 1);
	assert_eq!(cached.total_bytes(), 4);

	// Insert second entry, touch first so second is LRU, then insert third -> second evicted.
	let _ = cached.synthesize("bbbb").await.unwrap();
	let _ = cached.synthesize("aaaa").await.unwrap();
	let _ = cached.synthesize("cccc").await.unwrap();
	assert_eq!(inner.calls(), 3);
	assert_eq!(cached.len(), 2);

	// "aaaa" is still cached, "bbbb" was evicted.
	let _ = cached.synthesize("aaaa").await.unwrap();
	assert_eq!(inner.calls(), 3);
	let _ = cached.synthesize("bbbb").await.unwrap();
	assert_eq!(inner.calls(), 4);

	// Clips larger than max_clip_bytes are returned but not cached.
	let big = cached.synthesize("123456789").await.unwrap();
	assert_eq!(big.len(), 9);
	assert_eq!(inner.calls(), 5);
	let _ = cached.synthesize("123456789").await.unwrap();
	assert_eq!(inner.calls(), 6);
}

#[tokio::test]
async fn queue_plays_sequentially_ignores_stale_acks_dedups_and_replays_last() {
	let provider = FakeProvider::succeeding(b"");
	let config = TtsQueueConfig {
		backlog_limit:     20,
		dedup_capacity:    256,
		synthesis_timeout: Duration::from_secs(2),
		playback_timeout:  Duration::from_secs(5),
		budget_bytes:      AudioStore::DEFAULT_BUDGET_BYTES,
		url_prefix:        "/api/tts".to_owned(),
	};
	let (queue, mut rx) = TtsQueue::spawn("sess-1", Arc::clone(&provider), config);

	assert!(queue.enqueue(utterance("evt-1", "first")));
	assert!(!queue.enqueue(utterance("evt-1", "duplicate ignored")));
	assert!(queue.enqueue(utterance("evt-2", "second")));

	let first = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(first.event_id, "evt-1");
	assert_eq!(first.session_id, "sess-1");
	assert_eq!(first.url, format!("/api/tts/{}.mp3", first.id));
	assert_eq!(queue.store().get(&first.id).unwrap().bytes().as_ref(), b"first");

	// Second utterance must NOT start before first is acknowledged.
	assert!(tokio::time::timeout(Duration::from_millis(80), rx.recv()).await.is_err());

	// Stale acks from wrong session or wrong clip ID are ignored.
	assert!(!queue.ack_done("sess-old", &first.id));
	assert!(!queue.ack_done("sess-1", "wrong-clip-id"));
	assert!(tokio::time::timeout(Duration::from_millis(50), rx.recv()).await.is_err());

	// Valid ack advances to the second utterance.
	assert!(queue.ack_done("sess-1", &first.id));
	let second = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(second.event_id, "evt-2");
	assert_eq!(queue.store().get(&second.id).unwrap().bytes().as_ref(), b"second");
	assert!(queue.ack_done("sess-1", &second.id));

	// Wait briefly for worker to finish clip 2 and become idle.
	tokio::time::sleep(Duration::from_millis(20)).await;
	let calls_before_replay = provider.calls();
	assert_eq!(calls_before_replay, 2);

	// Replay last reuses cached bytes without calling the provider again.
	assert!(queue.replay_last());
	let replay = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(replay.event_id, "evt-2");
	assert_eq!(queue.store().get(&replay.id).unwrap().bytes().as_ref(), b"second");
	assert_eq!(provider.calls(), calls_before_replay);
	assert!(queue.ack_done("sess-1", &replay.id));

	// enqueue_test bypasses dedup even with repeated event ID.
	assert!(queue.enqueue_test(utterance("tts-test", "sample")));
	assert!(queue.enqueue_test(utterance("tts-test", "sample")));
	let t1 = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert!(queue.ack_done("sess-1", &t1.id));
	let t2 = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert!(queue.ack_done("sess-1", &t2.id));

	queue.shutdown().await;
}

#[tokio::test]
async fn queue_enforces_backlog_cap_records_errors_and_clears_on_cancel() {
	let provider = FakeProvider::failing_times(1, b"ok-bytes", || TtsError::RateLimited);
	let config = TtsQueueConfig {
		backlog_limit:     2,
		dedup_capacity:    256,
		synthesis_timeout: Duration::from_secs(1),
		playback_timeout:  Duration::from_secs(5),
		budget_bytes:      AudioStore::DEFAULT_BUDGET_BYTES,
		url_prefix:        "/api/tts".to_owned(),
	};
	let (queue, mut rx) = TtsQueue::spawn("sess-cap", Arc::clone(&provider), config);

	// First fails with rate_limited; next arrives cleanly.
	assert!(queue.enqueue(utterance("fail-1", "fail")));
	assert!(queue.enqueue(utterance("ok-1", "active")));

	let active = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(active.event_id, "ok-1");

	// While ok-1 is active, fill backlog beyond limit 2: b-1 should be dropped, keeping b-2 and b-3.
	assert!(queue.enqueue(utterance("b-1", "one")));
	assert!(queue.enqueue(utterance("b-2", "two")));
	assert!(queue.enqueue(utterance("b-3", "three")));
	assert_eq!(queue.pending_len(), 2);

	assert!(queue.ack_done("sess-cap", &active.id));
	let next = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap().unwrap();
	assert_eq!(next.event_id, "b-2");

	// Cancel clears store and backlog cleanly.
	queue.cancel();
	assert!(queue.store().is_empty());
	assert_eq!(queue.store().used_bytes(), 0);
	assert_eq!(queue.pending_len(), 0);
	assert!(!queue.enqueue(utterance("after-cancel", "ignored")));
	queue.shutdown().await;
}

#[tokio::test]
async fn queue_records_synthesis_timeout_error_code() {
	let slow = FakeProvider::slow(Duration::from_millis(250), b"late");
	let config = TtsQueueConfig {
		synthesis_timeout: Duration::from_millis(30),
		playback_timeout: Duration::from_secs(1),
		..TtsQueueConfig::default()
	};
	let (queue, _rx) = TtsQueue::spawn("sess-timeout", slow, config);

	assert!(queue.enqueue(utterance("slow-1", "slow")));
	tokio::time::sleep(Duration::from_millis(90)).await;
	assert_eq!(queue.last_error().as_deref(), Some("tts.timeout"));
	queue.shutdown().await;
}

#[test]
fn audio_store_enforces_8_mib_budget_and_1_mib_clip_cap() {
	let store = AudioStore::new();
	assert_eq!(store.budget_bytes(), 8 * 1024 * 1024);

	// 1 MiB + 1 byte is rejected by Audio::mpeg.
	let too_big = Audio::mpeg(Bytes::from(vec![0u8; Audio::MAX_CLIP_BYTES + 1]));
	assert!(matches!(too_big, Err(TtsError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES })));

	// Insert 10 distinct 1 MiB clips: store evicts oldest non-active clips to stay <= 8 MiB.
	for i in 0..10u8 {
		let mut data = vec![i; Audio::MAX_CLIP_BYTES];
		data[0] = i;
		let clip = Audio::mpeg(Bytes::from(data)).unwrap();
		store.insert_active(format!("clip-{i}"), format!("evt-{i}"), clip).unwrap();
		assert!(store.used_bytes() <= 8 * 1024 * 1024);
		store.mark_finished(&format!("clip-{i}"));
	}
	assert_eq!(store.used_bytes(), 8 * 1024 * 1024);
	assert!(store.get("clip-0").is_none());
	assert!(store.get("clip-1").is_none());
	assert!(store.get("clip-9").is_some());
	assert_eq!(store.last_clip().unwrap().id, "clip-9");

	// Re-inserting identical bytes under a new clip ID does not double-count memory.
	let replay_bytes = store.last_clip().unwrap().audio;
	store.insert_active("clip-replay".to_owned(), "evt-9".to_owned(), replay_bytes).unwrap();
	assert_eq!(store.used_bytes(), 8 * 1024 * 1024);

	store.clear();
	assert!(store.is_empty());
	assert_eq!(store.used_bytes(), 0);
	assert!(store.last_clip().is_none());
}

#[test]
fn api_key_redacts_debug_and_validates_format() {
	let valid_raw = "AIzaSyD-ExampleKey1234567890_abcdef";
	assert!(ApiKey::validate_format(valid_raw));
	let key = ApiKey::new(valid_raw).unwrap();
	let debug = format!("{key:?}");
	assert_eq!(debug, "ApiKey(\"[REDACTED]\")");
	assert!(!debug.contains("AIza"));

	assert!(!ApiKey::validate_format("short"));
	assert!(!ApiKey::validate_format("BAD_PREFIX_12345678901234567890"));
	assert!(matches!(ApiKey::new("invalid"), Err(TtsError::Unauthorized)));

	assert!(CloudVoice::presets(TtsLang::Vi).contains(&"vi-VN-Standard-A"));
	assert!(CloudVoice::presets(TtsLang::En).contains(&"en-US-Standard-C"));
}

fn spawn_one_shot_http(response: Vec<u8>) -> (String, thread::JoinHandle<String>) {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let addr = listener.local_addr().unwrap();
	let handle = thread::spawn(move || {
		let (mut stream, _) = listener.accept().unwrap();
		stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
		let mut reader = BufReader::new(stream.try_clone().unwrap());
		let mut request = String::new();
		let mut content_length = 0usize;
		loop {
			let mut line = String::new();
			let read = reader.read_line(&mut line).unwrap();
			if read == 0 || line == "\r\n" {
				break;
			}
			if let Some(val) = line.to_ascii_lowercase().strip_prefix("content-length:") {
				content_length = val.trim().parse().unwrap_or(0);
			}
			request.push_str(&line);
		}
		if content_length > 0 {
			let mut body = vec![0u8; content_length];
			reader.read_exact(&mut body).unwrap();
			request.push_str(&String::from_utf8_lossy(&body));
		}
		stream.write_all(&response).unwrap();
		request
	});
	(format!("http://{addr}/tts"), handle)
}

#[tokio::test]
async fn google_translate_and_cloud_http_contracts() {
	// Google Translate TTS success + headers/query verification.
	let (url, server) = spawn_one_shot_http(
		b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: 4\r\nConnection: close\r\n\r\nMP3!".to_vec(),
	);
	let translate = GoogleTranslateTts::new(TtsLang::Vi).unwrap().with_endpoint(url);
	let audio = translate.synthesize("xin chào").await.unwrap();
	assert_eq!(audio.bytes().as_ref(), b"MP3!");
	assert_eq!(audio.mime(), "audio/mpeg");
	let req = server.join().unwrap();
	assert!(req.contains("ie=UTF-8&tl=vi&client=tw-ob&q=xin%20ch%C3%A0o"));
	assert!(req.to_ascii_lowercase().contains("referer: https://translate.google.com/"));

	// Google Cloud TTS POST JSON + X-Goog-Api-Key + base64 audioContent decoding.
	let encoded = STANDARD.encode(b"CLOUD-MP3");
	let body = format!(r#"{{"audioContent":"{encoded}"}}"#);
	let response = format!(
		"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
		body.len()
	);
	let (cloud_url, cloud_server) = spawn_one_shot_http(response.into_bytes());
	let key = ApiKey::new("AIzaSyTestKey12345678901234567890").unwrap();
	let cloud = GoogleCloudTts::new(key, TtsLang::Vi, CloudVoice::default_for(TtsLang::Vi), 1.1)
		.unwrap()
		.with_endpoint(cloud_url);
	let cloud_audio = cloud.synthesize("chào bạn").await.unwrap();
	assert_eq!(cloud_audio.bytes().as_ref(), b"CLOUD-MP3");
	let cloud_req = cloud_server.join().unwrap();
	assert!(
		cloud_req.to_ascii_lowercase().contains("x-goog-api-key: aizasytestkey12345678901234567890")
	);
	assert!(cloud_req.contains(r#""languageCode":"vi-VN""#));
	assert!(cloud_req.contains(r#""name":"vi-VN-Standard-A""#));
	assert!(cloud_req.contains(r#""audioEncoding":"MP3""#));
}

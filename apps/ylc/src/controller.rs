//! Desktop session controller bridging `YouTube` capture, moderation, TTS, and preferences.

use std::{collections::BTreeMap, fmt, str::FromStr, sync::{Arc, Mutex, PoisonError, RwLock, atomic::{AtomicU64, Ordering}}, time::Duration};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::mpsc;
use ylc_core::{Author, CaptureIssue, ChannelId, ChatEvent, ChatPipeline, ChatSource, EventSink, ExponentialBackoff, MessageId, ModerationAction, RetryPolicy, Roles};
use ylc_moderation::{BlockedUsers, KeywordRule, ModerationAudit, ModerationConfig, ModerationLists as EngineModerationLists, ModerationPipeline, NoopScorer, ToxicityScorer};
use ylc_server::{ApiError, BlockUserRequest, BlockUserResponse, ChatHub, ChatStore, ModerationLists as ApiModerationLists, ModerationLogEntry, ModerationLogQuery, ModerationPort, ModerationTestRequest, ModerationTestResult, RetentionLimits, SessionHandles, SessionId, SessionScopedSink, SessionSnapshot, SessionSupervisor, SupervisorError, TtsAudio, TtsCue, TtsPort};
use ylc_tts::{ApiKey, Audio, AudioStore, Cached, ChunkError, Chunked, CloudVoice, Fallback, FallbackError, GoogleCloudTts, GoogleTranslateTts, SpeechComposer, TtsError, TtsLang, TtsNotification, TtsProvider, TtsProviderChoice, TtsQueue, TtsQueueConfig, TtsQueueHandle, TtsRules, Utterance};
use ylc_youtube::{InnertubeClient, LiveTarget, YouTubeSource};

use crate::{db::{AuditWriter, SqliteStore, epoch_ms}, prefs::{AppPrefs, MlStatus, Prefs, PrefsStore, PrefsUpdatePayload}};

static IDLE_TTS_SEQ: AtomicU64 = AtomicU64::new(1);

/// Error produced by [`RuntimeScorer`] when local ONNX toxicity inference fails.
#[derive(Debug, Error)]
pub enum RuntimeScorerError {
	/// Local ONNX Runtime inference or tokenization returned an error.
	#[error("{0}")]
	Backend(String),
}

/// Process-scoped toxicity scorer wrapping either `NoopScorer` or an optional `ylc_moderation::ml::OrtScorer`.
pub struct RuntimeScorer {
	#[cfg(feature = "moderation-ml")]
	ort:   Option<ylc_moderation::ml::OrtScorer>,
	#[cfg(not(feature = "moderation-ml"))]
	_noop: NoopScorer,
}

impl RuntimeScorer {
	/// Attempts to load the bundled ONNX toxicity model once at startup.
	///
	/// Always succeeds: if the `moderation-ml` feature is disabled, or if the model/tokenizer/dylib
	/// files are absent or unloadable, logs a warning and returns an unavailable [`MlStatus`] so
	/// keyword, sensitive-topic, and spam moderation continue working normally.
	#[must_use]
	pub fn load_default() -> (Arc<Self>, MlStatus) {
		#[cfg(feature = "moderation-ml")]
		{
			Self::load_with_ort()
		}
		#[cfg(not(feature = "moderation-ml"))]
		{
			(Arc::new(Self { _noop: NoopScorer }), MlStatus::unavailable("feature_disabled"))
		}
	}

	/// Creates an explicitly inert scorer (useful for deterministic tests without ONNX assets).
	#[must_use]
	pub fn disabled(reason: impl Into<String>) -> (Arc<Self>, MlStatus) {
		#[cfg(feature = "moderation-ml")]
		let scorer = Self { ort: None };
		#[cfg(not(feature = "moderation-ml"))]
		let scorer = Self { _noop: NoopScorer };
		(Arc::new(scorer), MlStatus::unavailable(reason))
	}

	/// Returns whether a real ONNX toxicity scorer is loaded and available.
	#[must_use]
	pub const fn is_available(&self) -> bool {
		#[cfg(feature = "moderation-ml")]
		{
			self.ort.is_some()
		}
		#[cfg(not(feature = "moderation-ml"))]
		{
			false
		}
	}

	#[cfg(feature = "moderation-ml")]
	fn load_with_ort() -> (Arc<Self>, MlStatus) {
		use ylc_moderation::ml::{ModelAssets, OrtScorer};

		let dirs = Self::candidate_resource_dirs();
		let mut last_reason = String::from("model_assets_missing");

		for dir in &dirs {
			let assets = ModelAssets::from_resources_dir(dir);
			if !assets.is_complete() {
				continue;
			}
			match OrtScorer::load(&assets) {
				Ok(scorer) => {
					tracing::info!(dir = %dir.display(), "loaded local ONNX toxicity model");
					return (Arc::new(Self { ort: Some(scorer) }), MlStatus::available());
				}
				Err(err) => {
					tracing::warn!(
						dir = %dir.display(),
						error = %err,
						"failed to load ONNX toxicity model; falling back to rule-based moderation"
					);
					last_reason = err.to_string();
				}
			}
		}

		tracing::warn!(
			reason = %last_reason,
			"local ONNX toxicity model unavailable; keyword, topic, and spam moderation remain active"
		);
		(Arc::new(Self { ort: None }), MlStatus::unavailable(last_reason))
	}

	#[cfg(feature = "moderation-ml")]
	fn candidate_resource_dirs() -> Vec<std::path::PathBuf> {
		use std::{env, path::PathBuf};

		let mut dirs = Vec::new();
		if let Some(explicit) = env::var_os("YLC_RESOURCES_DIR")
			&& !explicit.is_empty()
		{
			dirs.push(PathBuf::from(explicit));
		}
		if let Ok(exe) = env::current_exe()
			&& let Some(exe_dir) = exe.parent()
		{
			// macOS `.app/Contents/MacOS/ylc` -> `.app/Contents/Resources`
			if let Some(contents_dir) = exe_dir.parent() {
				dirs.push(contents_dir.join("Resources"));
			}
			// Windows NSIS/MSI installs and the portable zip place `model/` and the runtime next to the exe
			dirs.push(exe_dir.to_path_buf());
			// Windows / Linux portable bundle layout
			dirs.push(exe_dir.join("resources"));
			// Workspace `target/{debug,release}/ylc` launched from any working directory
			if let Some(workspace_root) = exe_dir.parent().and_then(std::path::Path::parent) {
				dirs.push(workspace_root.join("apps/ylc/resources"));
			}
		}
		// Development workspace layouts
		dirs.push(PathBuf::from("apps/ylc/resources"));
		dirs.push(PathBuf::from("resources"));
		dirs
	}
}

impl ToxicityScorer for RuntimeScorer {
	type Error = RuntimeScorerError;

	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error> {
		#[cfg(feature = "moderation-ml")]
		{
			if let Some(ort) = &self.ort {
				return ort.score_batch(texts).map_err(|err| RuntimeScorerError::Backend(err.to_string()));
			}
		}
		Ok(vec![0.0; texts.len()])
	}
}

/// Error returned by the dynamic desktop TTS provider chain.
#[derive(Debug, Error)]
pub enum DynamicTtsError {
	/// Provider synthesis failed with a stable machine-readable error code.
	#[error("{message}")]
	Failed {
		/// Stable error key (for example `tts.rate_limited` or `tts.unauthorized`).
		code:    &'static str,
		/// Diagnostic summary without secrets.
		message: String,
	},
}

impl DynamicTtsError {
	/// Returns the stable machine-readable error code.
	#[must_use]
	pub const fn code(&self) -> &'static str {
		match self {
			Self::Failed { code, .. } => code,
		}
	}

	fn from_chunk_error(err: &ChunkError<TtsError>) -> Self {
		let code = match err {
			ChunkError::EmptyText => TtsError::EmptyText.code(),
			ChunkError::ClipTooLarge { limit } => TtsError::ClipTooLarge { limit: *limit }.code(),
			ChunkError::Provider(inner) => inner.code(),
		};
		Self::Failed { code, message: err.to_string() }
	}

	fn from_fallback_error(err: &FallbackError<ChunkError<TtsError>, ChunkError<TtsError>>) -> Self {
		let code = match err {
			FallbackError::PrimaryOnly(primary) => Self::from_chunk_error(primary).code(),
			FallbackError::BothFailed { secondary, .. } => Self::from_chunk_error(secondary).code(),
		};
		Self::Failed { code, message: err.to_string() }
	}
}

#[derive(Clone, Eq, PartialEq)]
struct ProviderFingerprint {
	lang:                  TtsLang,
	provider:              TtsProviderChoice,
	fallback_to_translate: bool,
	voice:                 String,
	rate_bits:             u32,
	api_key_hash:          Option<u64>,
}

enum BuiltProvider {
	TranslateOnly(Cached<Chunked<GoogleTranslateTts>>),
	CloudOnly(Cached<Chunked<GoogleCloudTts>>),
	CloudWithFallback(Cached<Fallback<Chunked<GoogleCloudTts>, Chunked<GoogleTranslateTts>>>),
	TranslateWithFallback(Cached<Fallback<Chunked<GoogleTranslateTts>, Chunked<GoogleCloudTts>>>),
	MissingCloudKey,
}

impl BuiltProvider {
	async fn synthesize(&self, text: &str) -> Result<Audio, DynamicTtsError> {
		match self {
			Self::TranslateOnly(provider) => {
				provider.synthesize(text).await.map_err(|err| DynamicTtsError::from_chunk_error(&err))
			}
			Self::CloudOnly(provider) => {
				provider.synthesize(text).await.map_err(|err| DynamicTtsError::from_chunk_error(&err))
			}
			Self::CloudWithFallback(provider) => {
				provider.synthesize(text).await.map_err(|err| DynamicTtsError::from_fallback_error(&err))
			}
			Self::TranslateWithFallback(provider) => {
				provider.synthesize(text).await.map_err(|err| DynamicTtsError::from_fallback_error(&err))
			}
			Self::MissingCloudKey => Err(DynamicTtsError::Failed {
				code:    TtsError::Unauthorized.code(),
				message: TtsError::Unauthorized.to_string(),
			}),
		}
	}
}

struct CachedProviderSlot {
	fingerprint: Option<ProviderFingerprint>,
	built:       Option<Arc<BuiltProvider>>,
}

struct DynamicTtsProvider {
	http:          Client,
	prefs:         Arc<RwLock<Prefs>>,
	cloud_api_key: Arc<RwLock<Option<String>>>,
	slot:          Mutex<CachedProviderSlot>,
}

impl DynamicTtsProvider {
	fn new(
		http: Client,
		prefs: Arc<RwLock<Prefs>>,
		cloud_api_key: Arc<RwLock<Option<String>>>,
	) -> Self {
		Self {
			http,
			prefs,
			cloud_api_key,
			slot: Mutex::new(CachedProviderSlot { fingerprint: None, built: None }),
		}
	}

	fn current_provider(&self) -> Arc<BuiltProvider> {
		let rules = self.prefs.read().unwrap_or_else(PoisonError::into_inner).tts.clone();
		let key = self.cloud_api_key.read().unwrap_or_else(PoisonError::into_inner).clone();

		let fingerprint = ProviderFingerprint {
			lang:                  rules.lang,
			provider:              rules.provider,
			fallback_to_translate: rules.fallback_to_translate,
			voice:                 rules.voice.clone(),
			rate_bits:             rules.rate.to_bits(),
			api_key_hash:          key.as_deref().map(Self::hash_secret),
		};

		let mut guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
		if guard.fingerprint.as_ref() == Some(&fingerprint)
			&& let Some(built) = &guard.built
		{
			return Arc::clone(built);
		}

		let built = Arc::new(self.build_provider(&rules, key.as_deref()));
		guard.fingerprint = Some(fingerprint);
		guard.built = Some(Arc::clone(&built));
		built
	}

	fn build_provider(&self, rules: &TtsRules, raw_key: Option<&str>) -> BuiltProvider {
		let translate = Chunked::new(GoogleTranslateTts::with_client(self.http.clone(), rules.lang));
		let cloud = raw_key.and_then(|key| ApiKey::new(key).ok()).map(|api_key| {
			let voice = if rules.voice.trim().is_empty() {
				CloudVoice::default_for(rules.lang)
			} else {
				CloudVoice::new(rules.voice.clone())
			};
			Chunked::new(GoogleCloudTts::with_client(
				self.http.clone(),
				api_key,
				rules.lang,
				voice,
				rules.rate,
			))
		});

		match rules.provider {
			TtsProviderChoice::GoogleTranslate => match cloud {
				Some(secondary) => BuiltProvider::TranslateWithFallback(Cached::new(Fallback::new(
					translate,
					Some(secondary),
				))),
				None => BuiltProvider::TranslateOnly(Cached::new(translate)),
			},
			TtsProviderChoice::GoogleCloud => match (cloud, rules.fallback_to_translate) {
				(Some(primary), true) => {
					BuiltProvider::CloudWithFallback(Cached::new(Fallback::new(primary, Some(translate))))
				}
				(Some(primary), false) => BuiltProvider::CloudOnly(Cached::new(primary)),
				(None, true) => BuiltProvider::TranslateOnly(Cached::new(translate)),
				(None, false) => BuiltProvider::MissingCloudKey,
			},
		}
	}

	fn hash_secret(raw: &str) -> u64 {
		let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
		for byte in raw.as_bytes() {
			hash ^= u64::from(*byte);
			hash = hash.wrapping_mul(0x0100_0000_01b3);
		}
		hash
	}
}

impl TtsProvider for DynamicTtsProvider {
	type Error = DynamicTtsError;

	fn max_chars(&self) -> usize { usize::MAX }

	fn error_code(&self, error: &Self::Error) -> &'static str { error.code() }

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		let provider = self.current_provider();
		provider.synthesize(text).await
	}
}

/// [`EventSink`] bridge running moderation and TTS composition before forwarding events to [`ChatHub`].
pub struct SessionSinkBridge {
	inner:      SessionScopedSink<ChatHub>,
	moderation: Arc<ModerationPipeline<RuntimeScorer>>,
	prefs:      Arc<RwLock<Prefs>>,
	tts:        Option<TtsQueueHandle>,
}

impl SessionSinkBridge {
	/// Wraps `inner` with live moderation and optional session-scoped TTS enqueueing.
	#[must_use]
	pub const fn new(
		inner: SessionScopedSink<ChatHub>,
		moderation: Arc<ModerationPipeline<RuntimeScorer>>,
		prefs: Arc<RwLock<Prefs>>,
		tts: Option<TtsQueueHandle>,
	) -> Self {
		Self { inner, moderation, prefs, tts }
	}
}

impl EventSink for SessionSinkBridge {
	fn publish(&self, mut event: ChatEvent) {
		let _ = self.moderation.moderate_event(&mut event);

		if let Some(tts) = &self.tts {
			let rules = self.prefs.read().unwrap_or_else(PoisonError::into_inner).tts.clone();
			if rules.enabled
				&& let Some(utterance) = SpeechComposer::new(rules).compose(&event)
			{
				let _ = tts.enqueue(utterance);
			}
		}

		self.inner.publish(event);
	}

	fn capture_issue(&self, issue: CaptureIssue) { self.inner.capture_issue(issue); }
}

/// Response body returned by `POST /api/tts/test` and `POST /api/tts/replay`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TtsActionResponse {
	/// Whether a TTS clip was queued or published for playback.
	pub ok:   bool,
	/// Optional spoken text that was queued (present for `POST /api/tts/test`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub text: Option<String>,
	/// Optional relative audio clip URL (`/api/tts/<id>.mp3`) for direct browser playback.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub url:  Option<String>,
}

/// Response body returned by `POST /api/tts/check-key`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckKeyResponse {
	/// Whether the Google Cloud API key passed format and upstream checks.
	pub valid:  bool,
	/// Recommended voice identifiers returned by Google Cloud or built-in presets.
	pub voices: Vec<String>,
}

#[derive(Deserialize)]
struct VoicesListResponse {
	#[serde(default)]
	voices: Vec<VoiceEntry>,
}

#[derive(Deserialize)]
struct VoiceEntry {
	name: String,
}

#[derive(Deserialize)]
struct ProbeStateResponse {
	app: String,
}

struct ActiveTts {
	session: SessionId,
	handle:  TtsQueueHandle,
}

type UiChangeCallback = Arc<dyn Fn() + Send + Sync>;

/// Errors returned when initializing [`DesktopController`] (for example when system TLS CA certificates are unavailable).
#[derive(Debug, Error)]
pub enum ControllerInitError {
	/// Failed to initialize the shared TLS HTTP client.
	#[error("failed to initialize HTTP client: {0}")]
	HttpClient(String),
	/// Failed to initialize the `YouTube` `InnerTube` HTTP client.
	#[error("failed to initialize YouTube InnerTube client: {0}")]
	InnertubeClient(String),
	/// Embedded default moderation seed lists failed to parse.
	#[error("failed to initialize embedded moderation rules: {0}")]
	Moderation(String),
	/// The local moderation database could not be initialized or migrated.
	#[error("failed to initialize moderation storage: {0}")]
	ModerationStorage(String),
}

/// Shared desktop application controller owning session supervision, moderation, TTS, and preferences.
pub struct DesktopController {
	store:                 PrefsStore,
	db:                    Arc<SqliteStore>,
	audit:                 AuditWriter,
	persist_lock:          Arc<std::sync::Mutex<()>>,
	prefs:                 Arc<RwLock<Prefs>>,
	cloud_api_key:         Arc<RwLock<Option<String>>>,
	hub:                   Arc<ChatHub>,
	supervisor:            Arc<SessionSupervisor<ChatHub>>,
	blocked_users:         Arc<BlockedUsers>,
	sync_moderation:       Arc<ModerationPipeline<NoopScorer>>,
	active_moderation:     Arc<RwLock<Option<Arc<ModerationPipeline<RuntimeScorer>>>>>,
	runtime_scorer:        Arc<RuntimeScorer>,
	ml_status:             MlStatus,
	http:                  Client,
	innertube:             InnertubeClient,
	tts_provider:          Arc<DynamicTtsProvider>,
	active_tts:            Arc<RwLock<Option<ActiveTts>>>,
	idle_audio_store:      AudioStore,
	last_tts_error:        Arc<RwLock<Option<String>>>,
	cloud_voices_endpoint: String,
	on_ui_change:          Arc<RwLock<Option<UiChangeCallback>>>,
}

impl fmt::Debug for DesktopController {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("DesktopController")
			.field("config_dir", &self.store.dir())
			.field("ml_status", &self.ml_status)
			.finish_non_exhaustive()
	}
}

impl DesktopController {
	/// Default Google Cloud Text-to-Speech voices endpoint used by `POST /api/tts/check-key`.
	pub const DEFAULT_CLOUD_VOICES_ENDPOINT: &'static str =
		"https://texttospeech.googleapis.com/v1/voices";

	/// Creates a controller backed by `store`, a default [`ChatHub`], and auto-detected ONNX assets.
	///
	/// # Errors
	///
	/// Returns [`ControllerInitError`] if the HTTP/TLS clients or default moderation rules cannot
	/// be initialized (for example when system CA certificates are unavailable).
	pub fn new(store: PrefsStore) -> Result<Self, ControllerInitError> {
		let (scorer, ml_status) = RuntimeScorer::load_default();
		Self::with_components(
			store,
			Arc::new(ChatHub::new(RetentionLimits::default())),
			scorer,
			ml_status,
		)
	}

	/// Creates a controller with explicit [`ChatHub`], [`RuntimeScorer`], and [`MlStatus`] (useful in tests).
	///
	/// # Errors
	///
	/// Returns [`ControllerInitError`] if the HTTP/TLS clients or embedded default moderation seed
	/// lists fail to initialize.
	pub fn with_components(
		store: PrefsStore,
		hub: Arc<ChatHub>,
		runtime_scorer: Arc<RuntimeScorer>,
		ml_status: MlStatus,
	) -> Result<Self, ControllerInitError> {
		let mut prefs = store.load();
		let cloud_key = store.load_cloud_api_key();
		let storage_error =
			|err: &dyn std::fmt::Display| ControllerInitError::ModerationStorage(err.to_string());
		let db = Arc::new(SqliteStore::open(&store.db_path()).map_err(|err| storage_error(&err))?);
		if !prefs.blocked_users.is_empty() {
			db.import_blocks(&prefs.blocked_users).map_err(|err| storage_error(&err))?;
			prefs.blocked_users.clear();
			store.save(&prefs).map_err(|err| storage_error(&err))?;
		}
		let explicit_ids = db
			.blocked_users()
			.map_err(|err| storage_error(&err))?
			.into_iter()
			.filter_map(|user| ChannelId::parse(&user.channel_id));
		let audit = AuditWriter::start(Arc::clone(&db)).map_err(|err| storage_error(&err))?;
		let blocked_users = Arc::new(BlockedUsers::new(explicit_ids));

		let sync_moderation = match ModerationPipeline::new(
			prefs.moderation_config.clone(),
			prefs.moderation_lists.clone(),
			Arc::clone(&blocked_users),
		) {
			Ok(pipeline) => pipeline,
			Err(err) => {
				tracing::warn!(error = %err, "stored moderation lists failed to parse; using embedded seed lists");
				ModerationPipeline::new(
					ModerationConfig::default(),
					EngineModerationLists::default_seeded(),
					Arc::clone(&blocked_users),
				)
				.map_err(|seed_err| ControllerInitError::Moderation(seed_err.to_string()))?
			}
		};

		let http = Client::builder()
			.timeout(Duration::from_secs(12))
			.redirect(reqwest::redirect::Policy::limited(3))
			.build()
			.map_err(|err| ControllerInitError::HttpClient(err.to_string()))?;

		let innertube = InnertubeClient::new()
			.map_err(|err| ControllerInitError::InnertubeClient(err.to_string()))?;
		let prefs_lock = Arc::new(RwLock::new(prefs));
		let key_lock = Arc::new(RwLock::new(cloud_key));
		let tts_provider = Arc::new(DynamicTtsProvider::new(
			http.clone(),
			Arc::clone(&prefs_lock),
			Arc::clone(&key_lock),
		));
		let supervisor = Arc::new(SessionSupervisor::new(Arc::clone(&hub)));

		Ok(Self {
			store,
			db,
			audit,
			persist_lock: Arc::new(std::sync::Mutex::new(())),
			prefs: prefs_lock,
			cloud_api_key: key_lock,
			hub,
			supervisor,
			blocked_users,
			sync_moderation: Arc::new(sync_moderation),
			active_moderation: Arc::new(RwLock::new(None)),
			runtime_scorer,
			ml_status,
			http,
			innertube,
			tts_provider,
			active_tts: Arc::new(RwLock::new(None)),
			idle_audio_store: AudioStore::new(),
			last_tts_error: Arc::new(RwLock::new(None)),
			cloud_voices_endpoint: Self::DEFAULT_CLOUD_VOICES_ENDPOINT.to_owned(),
			on_ui_change: Arc::new(RwLock::new(None)),
		})
	}

	/// Overrides the Google Cloud TTS voices validation endpoint (primarily for offline tests).
	#[must_use]
	pub fn with_cloud_voices_endpoint(mut self, endpoint: impl Into<String>) -> Self {
		self.cloud_voices_endpoint = endpoint.into();
		self
	}

	/// Registers a notification callback invoked when UI-visible preferences (such as language) change.
	pub fn set_ui_change_callback(&self, callback: UiChangeCallback) {
		*self.on_ui_change.write().unwrap_or_else(PoisonError::into_inner) = Some(callback);
	}

	/// Returns the shared [`ChatHub`].
	#[must_use]
	pub const fn hub(&self) -> &Arc<ChatHub> { &self.hub }

	/// Returns the underlying [`PrefsStore`].
	#[must_use]
	pub const fn store(&self) -> &PrefsStore { &self.store }

	/// Returns a cloned snapshot of the current persisted [`Prefs`].
	#[must_use]
	pub fn prefs_snapshot(&self) -> Prefs {
		self.prefs.read().unwrap_or_else(PoisonError::into_inner).clone()
	}

	/// Returns the current wire-safe [`AppPrefs`] projection (never includes the raw API key).
	#[must_use]
	pub fn app_prefs(&self) -> AppPrefs {
		let prefs = self.prefs_snapshot();
		let key = self.cloud_api_key.read().unwrap_or_else(PoisonError::into_inner).clone();
		let last_tts_err = self.current_tts_last_error();
		prefs.to_app_prefs(
			key.as_deref(),
			&self.store.prefs_path(),
			last_tts_err,
			self.ml_status.clone(),
		)
	}

	/// Persists the latest in-memory preferences snapshot under the single-writer serialization lock
	/// so concurrent writers can never overwrite newer state on disk with a stale snapshot.
	async fn persist_current_prefs_async(&self) -> Result<(), ApiError> {
		let persist_lock = Arc::clone(&self.persist_lock);
		let prefs = Arc::clone(&self.prefs);
		let store = self.store.clone();
		tokio::task::spawn_blocking(move || {
			let _write_guard = persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
			let latest = prefs.read().unwrap_or_else(PoisonError::into_inner).clone();
			store.save(&latest).map_err(|err| {
				tracing::error!(error = %err, "failed to persist prefs.json");
				ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})
		})
		.await
		.map_err(|_| {
			ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
		})?
	}

	/// Applies a partial preferences update, persists atomically under the single-writer lock,
	/// and returns the updated [`AppPrefs`].
	///
	/// # Errors
	///
	/// Returns `400` (`tts.unauthorized`) if a non-empty `cloud_api_key` fails format validation,
	/// or `500` (`prefs.save_failed`) if disk persistence fails.
	pub fn update_prefs(&self, patch: &PrefsUpdatePayload) -> Result<AppPrefs, ApiError> {
		let secret_update = if let Some(raw_key) = &patch.cloud_api_key {
			let trimmed = raw_key.trim();
			if !trimmed.is_empty() && !ApiKey::validate_format(trimmed) {
				return Err(ApiError::bad_request("tts.unauthorized", json!({})));
			}
			Some((!trimmed.is_empty()).then(|| trimmed.to_owned()))
		} else {
			None
		};

		{
			let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
			if let Some(next_key) = secret_update {
				self.store.save_cloud_api_key(next_key.as_deref()).map_err(|err| {
					tracing::error!(error = %err, "failed to persist secrets.json");
					ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
				})?;
				*self.cloud_api_key.write().unwrap_or_else(PoisonError::into_inner) = next_key;
			}

			let mut latest = self.prefs_snapshot();
			latest.apply_patch(patch);
			self.store.save(&latest).map_err(|err| {
				tracing::error!(error = %err, "failed to persist prefs.json");
				ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})?;
			*self.prefs.write().unwrap_or_else(PoisonError::into_inner) = latest;
		}

		self.notify_ui_change();
		Ok(self.app_prefs())
	}

	/// Resets preferences, secrets, and moderation rules to defaults and persists them atomically
	/// under the single-writer lock.
	///
	/// # Errors
	///
	/// Returns `500` (`prefs.save_failed`) if disk persistence fails.
	pub fn reset_prefs(&self) -> Result<AppPrefs, ApiError> {
		let defaults = Prefs::default_for_os();

		{
			let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
			self.store.save_cloud_api_key(None).map_err(|err| {
				tracing::error!(error = %err, "failed to clear secrets.json on reset");
				ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})?;
			*self.cloud_api_key.write().unwrap_or_else(PoisonError::into_inner) = None;

			self.store.save(&defaults).map_err(|err| {
				tracing::error!(error = %err, "failed to save reset prefs.json");
				ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
			})?;

			let _ = self
				.sync_moderation
				.reload(defaults.moderation_config.clone(), defaults.moderation_lists.clone());
			if let Some(active) =
				self.active_moderation.read().unwrap_or_else(PoisonError::into_inner).clone()
			{
				let _ =
					active.reload(defaults.moderation_config.clone(), defaults.moderation_lists.clone());
			}

			*self.prefs.write().unwrap_or_else(PoisonError::into_inner) = defaults;
			*self.last_tts_error.write().unwrap_or_else(PoisonError::into_inner) = None;
		}

		self.notify_ui_change();
		Ok(self.app_prefs())
	}

	/// Validates `input` as a [`LiveTarget`], saves `last_url`, and starts a live `YouTube` capture session.
	///
	/// # Errors
	///
	/// Returns `400` (`target.invalid`) when `input` is not a valid `YouTube` live URL, video ID, or `@channel`,
	/// or maps [`SupervisorError`] into a structured HTTP conflict/busy [`ApiError`].
	pub async fn start_youtube_session(&self, input: &str) -> Result<SessionSnapshot, ApiError> {
		let trimmed = input.trim();
		let target = LiveTarget::from_str(trimmed)
			.map_err(|_| ApiError::bad_request("target.invalid", json!({ "input": trimmed })))?;

		let source = YouTubeSource::builder()
			.target(target)
			.client(self.innertube.clone())
			.build()
			.map_err(|_| ApiError::bad_request("target.invalid", json!({ "input": trimmed })))?;

		let snapshot = self.start_custom_session(source, ExponentialBackoff).await?;

		{
			let mut guard = self.prefs.write().unwrap_or_else(PoisonError::into_inner);
			trimmed.clone_into(&mut guard.last_url);
		}
		if let Err(err) = self.persist_current_prefs_async().await {
			tracing::warn!(error = %err, "failed to persist last_url after session start");
		}

		Ok(snapshot)
	}

	/// Starts a supervised capture session using an arbitrary [`ChatSource`] and [`RetryPolicy`].
	///
	/// Wires synchronous moderation, optional asynchronous ML toxicity scoring, and session-scoped
	/// sequential TTS playback into the pipeline before events enter [`ChatHub`].
	///
	/// # Errors
	///
	/// Maps [`SupervisorError`] into a structured [`ApiError`].
	///
	/// # Panics
	///
	/// Panics only if the embedded fallback moderation seed lists fail to compile.
	pub async fn start_custom_session<S, R>(
		&self,
		source: S,
		retry: R,
	) -> Result<SessionSnapshot, ApiError>
	where
		S: ChatSource,
		R: RetryPolicy,
	{
		let (mod_config, mod_lists) = {
			let guard = self.prefs.read().unwrap_or_else(PoisonError::into_inner);
			(guard.moderation_config.clone(), guard.moderation_lists.clone())
		};

		let blocked_users = Arc::clone(&self.blocked_users);
		let runtime_scorer = Arc::clone(&self.runtime_scorer);
		let active_moderation_slot = Arc::clone(&self.active_moderation);
		let prefs_lock = Arc::clone(&self.prefs);
		let tts_provider = Arc::clone(&self.tts_provider);
		let active_tts_slot = Arc::clone(&self.active_tts);
		let last_tts_error_slot = Arc::clone(&self.last_tts_error);
		let record_audit = self.audit.recorder();

		self
			.supervisor
			.start_with(move |ctx| {
				blocked_users.clear_session();
				let (mod_tx, mod_rx) = mpsc::channel::<ChatEvent>(128);
				let session_moderation = Self::build_session_moderation(
					mod_config,
					mod_lists,
					&blocked_users,
					&runtime_scorer,
					mod_tx,
				);
				session_moderation
					.set_audit_observer(move |decision| record_audit(Self::audit_entry(&decision)));
				*active_moderation_slot.write().unwrap_or_else(PoisonError::into_inner) =
					Some(Arc::clone(&session_moderation));

				let (tts_queue, tts_rx) = TtsQueue::spawn_with_token(
					ctx.session.as_str(),
					Arc::clone(&tts_provider),
					TtsQueueConfig::default(),
					ctx.cancel.child_token(),
				);
				let tts_handle = tts_queue.handle();
				*active_tts_slot.write().unwrap_or_else(PoisonError::into_inner) =
					Some(ActiveTts { session: ctx.session.clone(), handle: tts_handle.clone() });

				let bridge = SessionSinkBridge::new(
					ctx.sink.clone(),
					Arc::clone(&session_moderation),
					Arc::clone(&prefs_lock),
					Some(tts_handle),
				);
				let pipeline_cancel = ctx.cancel.child_token();
				let pipeline_task = tokio::spawn(async move {
					let pipeline =
						ChatPipeline::builder().source(source).sink(bridge).retry_policy(retry).build();
					match pipeline {
						Some(pipeline) => pipeline.run(pipeline_cancel).await,
						None => ylc_core::SessionState::Failed { reason: "pipeline.invalid" },
					}
				});

				let tts_task = Self::spawn_tts_forwarder(
					tts_queue,
					tts_rx,
					ctx.sink.clone(),
					ctx.cancel.clone(),
					ctx.session,
					active_tts_slot,
					last_tts_error_slot,
				);
				let ml_task = Self::spawn_ml_forwarder(
					mod_rx,
					ctx.sink,
					ctx.cancel,
					session_moderation,
					active_moderation_slot,
				);

				SessionHandles::from_pipeline(pipeline_task)
					.with_cancellable(tts_task)
					.with_blocking(ml_task)
			})
			.await
			.map_err(Self::map_supervisor_error)?;

		Ok(self.hub.snapshot())
	}

	fn audit_entry(decision: &ModerationAudit<'_>) -> ModerationLogEntry {
		let mut reason = serde_json::to_value(decision.verdict.reason).unwrap_or_default();
		if matches!(decision.verdict.reason, ylc_core::ModerationReason::Profanity)
			&& let Some(pattern) = decision.custom_pattern
		{
			reason = json!({ "kind": "custom", "pattern": pattern });
		}
		let action = if decision.auto_blocked {
			"auto_block"
		} else if decision.verdict.action == ModerationAction::Mask {
			"mask"
		} else {
			"hide"
		};
		ModerationLogEntry {
			id:            0,
			message_id:    Some(decision.message_id.as_str().to_owned()),
			channel_id:    decision.author.channel_id.as_ref().map(|id| id.as_str().to_owned()),
			author_name:   decision.author.name.clone(),
			message_text:  decision.text.to_owned(),
			action:        action.to_owned(),
			reason_kind:   reason["kind"].as_str().unwrap_or("unknown").to_owned(),
			reason_detail: Some(reason.to_string()),
			created_at:    epoch_ms(),
		}
	}

	fn build_session_moderation(
		mod_config: ModerationConfig,
		mod_lists: EngineModerationLists,
		blocked_users: &Arc<BlockedUsers>,
		runtime_scorer: &Arc<RuntimeScorer>,
		mod_tx: mpsc::Sender<ChatEvent>,
	) -> Arc<ModerationPipeline<RuntimeScorer>> {
		let pipeline = ModerationPipeline::with_scorer(
			mod_config,
			mod_lists,
			Arc::clone(blocked_users),
			Arc::clone(runtime_scorer),
			mod_tx,
		)
		.unwrap_or_else(|err| {
			tracing::warn!(error = %err, "falling back to embedded moderation lists for session");
			let (fallback_tx, _) = mpsc::channel(1);
			ModerationPipeline::with_scorer(
				ModerationConfig::default(),
				EngineModerationLists::default_seeded(),
				Arc::clone(blocked_users),
				Arc::clone(runtime_scorer),
				fallback_tx,
			)
			.expect("embedded seed lists must compile")
		});
		if !runtime_scorer.is_available() {
			pipeline.stop_ml();
		}
		Arc::new(pipeline)
	}

	fn spawn_tts_forwarder(
		tts_queue: TtsQueue<Arc<DynamicTtsProvider>>,
		mut tts_rx: mpsc::Receiver<TtsNotification>,
		sink: SessionScopedSink<ChatHub>,
		cancel: tokio_util::sync::CancellationToken,
		session: SessionId,
		active_tts_slot: Arc<RwLock<Option<ActiveTts>>>,
		last_tts_error_slot: Arc<RwLock<Option<String>>>,
	) -> tokio::task::JoinHandle<()> {
		tokio::spawn(async move {
			loop {
				tokio::select! {
					biased;
					() = cancel.cancelled() => break,
					maybe_notif = tts_rx.recv() => {
						let Some(notif) = maybe_notif else {
							break;
						};
						if let Some(err) = tts_queue.last_error() {
							*last_tts_error_slot.write().unwrap_or_else(PoisonError::into_inner) = Some(err);
						}
						sink.publish_tts(Self::notification_to_cue(&session, notif));
					}
				}
			}
			if let Some(err) = tts_queue.last_error() {
				*last_tts_error_slot.write().unwrap_or_else(PoisonError::into_inner) = Some(err);
			}
			tts_queue.shutdown().await;
			let mut slot = active_tts_slot.write().unwrap_or_else(PoisonError::into_inner);
			if slot.as_ref().is_some_and(|active| active.session == session) {
				slot.take();
			}
		})
	}

	fn spawn_ml_forwarder(
		mut mod_rx: mpsc::Receiver<ChatEvent>,
		sink: SessionScopedSink<ChatHub>,
		cancel: tokio_util::sync::CancellationToken,
		pipeline: Arc<ModerationPipeline<RuntimeScorer>>,
		active_slot: Arc<RwLock<Option<Arc<ModerationPipeline<RuntimeScorer>>>>>,
	) -> tokio::task::JoinHandle<()> {
		tokio::spawn(async move {
			loop {
				tokio::select! {
					biased;
					() = cancel.cancelled() => break,
					maybe_event = mod_rx.recv() => {
						let Some(event) = maybe_event else {
							break;
						};
						sink.publish(event);
					}
				}
			}
			// Close receiver before awaiting ML worker shutdown so a full result channel can never block exit.
			drop(mod_rx);
			pipeline.shutdown_ml().await;
			let mut slot = active_slot.write().unwrap_or_else(PoisonError::into_inner);
			if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, &pipeline)) {
				slot.take();
			}
		})
	}

	/// Explicitly stops any active or frozen capture session, clearing retained replay history.
	///
	/// # Errors
	///
	/// Maps [`SupervisorError::StopTimeout`] to `503 Service Unavailable` (`session.stopping`).
	pub async fn stop_session(&self) -> Result<SessionSnapshot, ApiError> {
		self.supervisor.stop().await.map_err(Self::map_supervisor_error)?;
		self.idle_audio_store.clear();
		Ok(self.hub.snapshot())
	}

	/// Permanently stops capture and prevents future sessions during application shutdown.
	///
	/// # Errors
	///
	/// Propagates [`SupervisorError`] if cooperative blocking work exceeds the grace period.
	pub async fn shutdown(&self) -> Result<(), SupervisorError> {
		self.idle_audio_store.clear();
		self.supervisor.shutdown().await
	}

	/// Enqueues or synthesizes a sample TTS utterance for the control panel test button.
	///
	/// # Errors
	///
	/// Returns a typed TTS [`ApiError`] if idle synthesis fails or input text is empty.
	///
	/// # Panics
	///
	/// Never panics; fallback static event IDs are compile-time valid.
	pub async fn test_tts(
		&self,
		custom_text: Option<&str>,
		local_preview: bool,
	) -> Result<TtsActionResponse, ApiError> {
		let rules = self.prefs_snapshot().tts;
		let utterance = match custom_text.map(str::trim).filter(|text| !text.is_empty()) {
			Some(text) => Utterance {
				event_id: "tts-test".to_owned(),
				text:     text.to_owned(),
				lang:     rules.lang,
			},
			None => SpeechComposer::new(rules).sample_utterance(),
		};

		if !local_preview {
			let active = self
				.active_tts
				.read()
				.unwrap_or_else(PoisonError::into_inner)
				.as_ref()
				.map(|active| active.handle.clone());
			if let Some(handle) = active {
				let queued = handle.enqueue_test(utterance.clone());
				return Ok(TtsActionResponse { ok: queued, text: Some(utterance.text), url: None });
			}
		}

		// No live queue: synthesize here and publish the clip so the overlay plays it.
		// Control and Settings do not play this audio themselves.
		let audio = match self.tts_provider.synthesize(&utterance.text).await {
			Ok(audio) => {
				*self.last_tts_error.write().unwrap_or_else(PoisonError::into_inner) = None;
				audio
			}
			Err(err) => {
				let code = err.code();
				*self.last_tts_error.write().unwrap_or_else(PoisonError::into_inner) =
					Some(code.to_owned());
				return Err(Self::map_tts_error_code(code));
			}
		};

		let seq = IDLE_TTS_SEQ.fetch_add(1, Ordering::Relaxed);
		let clip_id = format!("tts-test-{seq}");
		self
			.idle_audio_store
			.insert(clip_id.clone(), utterance.event_id.clone(), audio)
			.map_err(|err| Self::map_tts_error_code(err.code()))?;

		let url = format!("/api/tts/{clip_id}.mp3");
		if !local_preview {
			let snapshot = self.hub.snapshot();
			let cue = TtsCue {
				url:      url.clone(),
				id:       clip_id,
				event_id: MessageId::parse(&utterance.event_id)
					.unwrap_or_else(|| MessageId::parse("tts-test").expect("valid literal")),
				session:  snapshot.session.clone(),
			};
			self.hub.publish_tts_for_session(&snapshot.session, cue);
		}

		Ok(TtsActionResponse { ok: true, text: Some(utterance.text), url: Some(url) })
	}

	/// Replays the most recently synthesized TTS clip without contacting upstream providers again.
	///
	/// # Errors
	///
	/// Returns `404` (`tts.not_found`) if no clip is currently cached.
	///
	/// # Panics
	///
	/// Never panics; fallback static event IDs are compile-time valid.
	pub fn replay_last_tts(&self) -> Result<TtsActionResponse, ApiError> {
		let active = self
			.active_tts
			.read()
			.unwrap_or_else(PoisonError::into_inner)
			.as_ref()
			.map(|active| active.handle.clone());
		if let Some(handle) = active {
			if handle.replay_last() {
				return Ok(TtsActionResponse { ok: true, text: None, url: None });
			}
			return Err(ApiError::not_found("tts.not_found", json!({})));
		}

		let Some(clip) = self.idle_audio_store.last_clip() else {
			return Err(ApiError::not_found("tts.not_found", json!({})));
		};
		let snapshot = self.hub.snapshot();
		let url = format!("/api/tts/{}.mp3", clip.id);
		let cue = TtsCue {
			url:      url.clone(),
			id:       clip.id,
			event_id: MessageId::parse(&clip.event_id)
				.unwrap_or_else(|| MessageId::parse("tts-replay").expect("valid literal")),
			session:  snapshot.session.clone(),
		};
		self.hub.publish_tts_for_session(&snapshot.session, cue);
		Ok(TtsActionResponse { ok: true, text: None, url: Some(url) })
	}

	/// Validates a Google Cloud API key (or the currently saved key if omitted) against Cloud TTS.
	///
	/// # Errors
	///
	/// Returns `400`/`401` (`tts.unauthorized`), `429` (`tts.rate_limited`), or `502`/`503`
	/// (`tts.network` / `tts.provider_unavailable`) on failure without logging or returning the key.
	pub async fn check_cloud_key(
		&self,
		candidate: Option<&str>,
	) -> Result<CheckKeyResponse, ApiError> {
		let raw = candidate
			.map(str::trim)
			.filter(|val| !val.is_empty())
			.map(str::to_owned)
			.or_else(|| self.cloud_api_key.read().unwrap_or_else(PoisonError::into_inner).clone())
			.ok_or_else(|| ApiError::bad_request("tts.unauthorized", json!({})))?;

		let api_key =
			ApiKey::new(raw).map_err(|_| ApiError::bad_request("tts.unauthorized", json!({})))?;
		let lang = self.prefs_snapshot().tts.lang;

		let mut url = url::Url::parse(&self.cloud_voices_endpoint)
			.map_err(|_| ApiError::busy("tts.provider_unavailable", json!({})))?;
		url.query_pairs_mut().append_pair("languageCode", lang.bcp47());

		let response =
			self.http.get(url).header("X-Goog-Api-Key", api_key.as_str()).send().await.map_err(
				|err| {
					let tts_err = TtsError::from(err);
					Self::map_tts_error_code(tts_err.code())
				},
			)?;

		if !response.status().is_success() {
			let tts_err = TtsError::from_status(response.status());
			return Err(Self::map_tts_error_code(tts_err.code()));
		}

		let parsed = response.json::<VoicesListResponse>().await.ok();
		let mut voices = parsed
			.map(|list| list.voices.into_iter().map(|entry| entry.name).collect::<Vec<_>>())
			.unwrap_or_default();
		if voices.is_empty() {
			voices = CloudVoice::presets(lang).iter().map(|&name| name.to_owned()).collect();
		} else {
			voices.sort();
			voices.dedup();
		}

		Ok(CheckKeyResponse { valid: true, voices })
	}

	/// Probes `http://127.0.0.1:{port}/api/state` with a 1-second timeout to detect an existing YLC instance.
	pub async fn probe_existing_instance(port: u16) -> bool {
		let Ok(client) = Client::builder().timeout(Duration::from_secs(1)).build() else {
			return false;
		};
		let url = format!("http://127.0.0.1:{port}/api/state");
		let Ok(response) = client.get(url).send().await else {
			return false;
		};
		if !response.status().is_success() {
			return false;
		}
		response
			.json::<ProbeStateResponse>()
			.await
			.is_ok_and(|body| body.app == SessionSnapshot::APP_NAME)
	}

	fn current_tts_last_error(&self) -> Option<String> {
		let from_active = self
			.active_tts
			.read()
			.unwrap_or_else(PoisonError::into_inner)
			.as_ref()
			.and_then(|active| active.handle.last_error());
		from_active
			.or_else(|| self.last_tts_error.read().unwrap_or_else(PoisonError::into_inner).clone())
	}

	fn notify_ui_change(&self) {
		let callback = self.on_ui_change.read().unwrap_or_else(PoisonError::into_inner).clone();
		if let Some(cb) = callback {
			cb();
		}
	}

	fn notification_to_cue(session: &SessionId, notif: TtsNotification) -> TtsCue {
		let event_id = MessageId::parse(&notif.event_id)
			.unwrap_or_else(|| MessageId::parse("tts-cue").expect("valid literal"));
		TtsCue { id: notif.id, event_id, session: session.clone(), url: notif.url }
	}

	fn map_supervisor_error(err: SupervisorError) -> ApiError {
		match err {
			SupervisorError::AlreadyRunning(session) => {
				ApiError::conflict("session.already_running", json!({ "session": session.as_str() }))
			}
			SupervisorError::ShuttingDown => ApiError::conflict("session.quitting", json!({})),
			SupervisorError::Stopping => ApiError::conflict("session.stopping", json!({})),
			SupervisorError::StopTimeout => ApiError::busy("session.stopping", json!({})),
		}
	}

	fn map_tts_error_code(code: &'static str) -> ApiError {
		match code {
			"tts.unauthorized" => ApiError::new(http::StatusCode::UNAUTHORIZED, code, json!({})),
			"tts.rate_limited" => ApiError::new(http::StatusCode::TOO_MANY_REQUESTS, code, json!({})),
			"tts.empty_text" => ApiError::bad_request(code, json!({})),
			"tts.network" | "tts.timeout" => {
				ApiError::new(http::StatusCode::BAD_GATEWAY, code, json!({}))
			}
			_ => ApiError::busy(code, json!({})),
		}
	}

	fn lines_vec(raw: &str) -> Vec<String> { raw.lines().map(str::to_owned).collect() }

	fn serialize_moderation_lists(&self) -> Result<ApiModerationLists, ApiError> {
		let prefs = self.prefs_snapshot();
		let mut lists = BTreeMap::new();
		lists.insert("vi_profanity".to_owned(), Self::lines_vec(&prefs.moderation_lists.vi_profanity));
		lists.insert("en_profanity".to_owned(), Self::lines_vec(&prefs.moderation_lists.en_profanity));
		lists.insert("vi_sensitive".to_owned(), Self::lines_vec(&prefs.moderation_lists.vi_sensitive));
		lists.insert("allowlist_vi".to_owned(), Self::lines_vec(&prefs.moderation_lists.allowlist_vi));
		lists.insert(
			"custom".to_owned(),
			prefs.moderation_lists.custom_rules.iter().map(KeywordRule::to_line).collect(),
		);

		let blocked_user_records =
			self.db.blocked_users().map_err(|error| Self::database_error(&error))?;
		let blocked_users =
			blocked_user_records.iter().map(|record| record.channel_id.clone()).collect();
		let session_blocked_users =
			self.blocked_users.auto_blocked().into_iter().map(|id| id.as_str().to_owned()).collect();
		let settings = serde_json::to_value(&prefs.moderation_config).unwrap_or_else(|_| json!({}));

		Ok(ApiModerationLists {
			lists,
			blocked_users,
			blocked_user_records,
			session_blocked_users,
			settings,
		})
	}

	fn database_error(error: &rusqlite::Error) -> ApiError {
		tracing::error!(%error, "Failed to access moderation database");
		ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "moderation.storage_failed", json!({}))
	}

	fn parse_channel(raw: &str) -> Result<ChannelId, ApiError> {
		ChannelId::parse(raw).ok_or_else(|| {
			ApiError::bad_request("moderation.invalid_channel_id", json!({ "channel_id": raw }))
		})
	}

	fn update_moderation(
		&self,
		payload: &ApiModerationLists,
		replaces_blocks: bool,
	) -> Result<ApiModerationLists, ApiError> {
		let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
		let mut next_lists = self.sync_moderation.lists();
		if let Some(lines) = payload.lists.get("vi_profanity") {
			next_lists.vi_profanity = lines.join("\n");
		}
		if let Some(lines) = payload.lists.get("en_profanity") {
			next_lists.en_profanity = lines.join("\n");
		}
		if let Some(lines) = payload.lists.get("vi_sensitive") {
			next_lists.vi_sensitive = lines.join("\n");
		}
		if let Some(lines) =
			payload.lists.get("allowlist_vi").or_else(|| payload.lists.get("allowlist"))
		{
			next_lists.allowlist_vi = lines.join("\n");
		}
		if let Some(lines) = payload
			.lists
			.get("custom")
			.or_else(|| payload.lists.get("denylist"))
			.or_else(|| payload.lists.get("custom_rules"))
		{
			let mut custom_rules = Vec::new();
			for line in lines {
				match KeywordRule::parse_line(line) {
					Ok(Some(rule)) => custom_rules.push(rule),
					Ok(None) => {}
					Err(err) => {
						return Err(ApiError::bad_request(
							"moderation.invalid_rule",
							json!({ "detail": err.to_string() }),
						));
					}
				}
			}
			next_lists.custom_rules = custom_rules;
		}

		let mut next_config = self.sync_moderation.config();
		if !payload.settings.is_null() {
			let mut base = serde_json::to_value(&next_config).unwrap_or_else(|_| json!({}));
			if let (Some(base_obj), Some(patch_obj)) =
				(base.as_object_mut(), payload.settings.as_object())
			{
				for (key, value) in patch_obj {
					base_obj.insert(key.clone(), value.clone());
				}
				next_config = serde_json::from_value::<ModerationConfig>(Value::Object(base_obj.clone()))
					.map_err(|_| ApiError::bad_request("request.invalid_json", json!({})))?;
				next_config.overlay_hold_ms = next_config.clamped_overlay_hold_ms();
			} else {
				return Err(ApiError::bad_request("request.invalid_json", json!({})));
			}
		}

		let mut parsed_blocked = Vec::with_capacity(payload.blocked_users.len());
		for raw in &payload.blocked_users {
			let trimmed = raw.trim();
			if trimmed.is_empty() {
				continue;
			}
			let id = ylc_core::ChannelId::parse(trimmed).ok_or_else(|| {
				ApiError::bad_request("moderation.invalid_channel_id", json!({ "channel_id": trimmed }))
			})?;
			parsed_blocked.push(id);
		}

		ModerationPipeline::new(
			next_config.clone(),
			next_lists.clone(),
			Arc::clone(&self.blocked_users),
		)
		.map_err(|err| {
			ApiError::bad_request("moderation.invalid_rule", json!({ "detail": err.to_string() }))
		})?;

		let previous = self.prefs_snapshot();
		let mut latest = previous.clone();
		latest.moderation_config = next_config.clone();
		latest.moderation_lists = next_lists.clone();
		let prefs_error = |err| {
			tracing::error!(error = %err, "failed to persist moderation preferences");
			ApiError::new(http::StatusCode::INTERNAL_SERVER_ERROR, "prefs.save_failed", json!({}))
		};
		self.store.save(&latest).map_err(prefs_error)?;
		if replaces_blocks && let Err(error) = self.db.replace_blocks(&parsed_blocked) {
			if let Err(restore) = self.store.save(&previous) {
				tracing::error!(%restore, "Failed to roll back moderation preferences");
			}
			return Err(Self::database_error(&error));
		}
		if replaces_blocks {
			self.blocked_users.replace_explicit(parsed_blocked);
		}

		// These rules already compiled before persistence.
		let _ = self.sync_moderation.reload(next_config.clone(), next_lists.clone());
		if let Some(active) =
			self.active_moderation.read().unwrap_or_else(PoisonError::into_inner).as_ref()
		{
			let _ = active.reload(next_config, next_lists);
		}
		*self.prefs.write().unwrap_or_else(PoisonError::into_inner) = latest;
		self.serialize_moderation_lists()
	}
}
impl ModerationPort for DesktopController {
	fn get_lists(&self) -> Result<ApiModerationLists, ApiError> {
		let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
		self.serialize_moderation_lists()
	}

	fn update_lists(&self, payload: ApiModerationLists) -> Result<ApiModerationLists, ApiError> {
		self.update_moderation(&payload, true)
	}

	fn update_rules(&self, payload: ApiModerationLists) -> Result<ApiModerationLists, ApiError> {
		self.update_moderation(&payload, false)
	}

	fn test_text(&self, req: ModerationTestRequest) -> Result<ModerationTestResult, ApiError> {
		let channel_id = req.channel_id.as_deref().and_then(ylc_core::ChannelId::parse);
		let author = Author {
			name: String::new(),
			channel_id,
			avatar: None,
			roles: Roles::default(),
			member: None,
		};

		let ml_score = if self.sync_moderation.config().ml_enabled
			&& self.runtime_scorer.is_available()
			&& !req.text.trim().is_empty()
		{
			self
				.runtime_scorer
				.score_batch(&[req.text.as_str()])
				.ok()
				.and_then(|scores| scores.into_iter().next())
		} else {
			None
		};

		let result = self.sync_moderation.test_text_detailed(&req.text, &author, false, ml_score);
		Ok(ModerationTestResult { verdict: result.verdict })
	}

	fn block_user(&self, req: BlockUserRequest) -> Result<BlockUserResponse, ApiError> {
		let channel_id = Self::parse_channel(&req.channel_id)?;
		let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
		let added = if req.blocked == Some(false) {
			self.db.unblock(&channel_id).map_err(|error| Self::database_error(&error))?;
			self.blocked_users.unblock(&channel_id);
			false
		} else {
			let added = self.db.block(&channel_id, &req).map_err(|error| Self::database_error(&error))?;
			self.blocked_users.block(channel_id.clone());
			added
		};
		Ok(BlockUserResponse { channel_id: channel_id.as_str().to_owned(), added })
	}

	fn unblock_user(&self, raw: &str) -> Result<bool, ApiError> {
		let channel_id = Self::parse_channel(raw)?;
		let _write_guard = self.persist_lock.lock().unwrap_or_else(PoisonError::into_inner);
		let deleted = self.db.unblock(&channel_id).map_err(|error| Self::database_error(&error))?;
		Ok(self.blocked_users.unblock(&channel_id) || deleted)
	}

	fn moderation_log(
		&self,
		query: &ModerationLogQuery,
	) -> Result<Vec<ModerationLogEntry>, ApiError> {
		self.audit.flush().map_err(|error| Self::database_error(&error))?;
		self.db.moderation_log(query).map_err(|error| Self::database_error(&error))
	}

	fn clear_moderation_log(&self) -> Result<(), ApiError> {
		self.audit.clear().map_err(|error| Self::database_error(&error))
	}
}

impl TtsPort for DesktopController {
	fn get_audio(&self, id: &str) -> Result<TtsAudio, ApiError> {
		let from_active = self
			.active_tts
			.read()
			.unwrap_or_else(PoisonError::into_inner)
			.as_ref()
			.and_then(|active| active.handle.store().get(id));

		let audio = from_active
			.or_else(|| self.idle_audio_store.get(id))
			.ok_or_else(|| ApiError::not_found("tts.not_found", json!({ "id": id })))?;

		let mime = audio.mime();
		Ok(TtsAudio { bytes: audio.into_bytes(), mime })
	}

	fn ack_done(&self, id: &str) -> Result<(), ApiError> {
		if let Some(active) = self.active_tts.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
			let _ = active.handle.ack_done(active.session.as_str(), id);
		}
		Ok(())
	}
}

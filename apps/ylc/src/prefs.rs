//! Persistent application preferences, atomic JSON storage, and restricted-permission secrets.

use std::{env, fmt, fs::{self, OpenOptions}, io::{self, Write}, path::{Path, PathBuf}, process, sync::atomic::{AtomicU64, Ordering}};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use ylc_moderation::{ModerationConfig, ModerationLists};
use ylc_server::ServerConfig;
use ylc_tts::{TtsLang, TtsProviderChoice, TtsRules};

use crate::i18n::UiLang;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Horizontal alignment for OBS overlay chat bubbles.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAlign {
	/// Anchor chat bubbles on the left side.
	#[default]
	Left,
	/// Anchor chat bubbles on the right side.
	Right,
}

impl OverlayAlign {
	/// Returns the query-parameter representation (`"left"` or `"right"`).
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Left => "left",
			Self::Right => "right",
		}
	}
}

/// Browser Source frame preset the overlay is sized for.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayLayout {
	/// Compact corner box used during gameplay.
	#[default]
	Small,
	/// Tall column used on the waiting screen before a game.
	Big,
}

/// Filter controlling which chat event categories appear on the OBS overlay.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayOnly {
	/// Show all chat messages, members, and paid events.
	#[default]
	All,
	/// Show only channel members, moderators, and highlights.
	Members,
	/// Show only paid Super Chats and Super Stickers.
	Paid,
}

impl OverlayOnly {
	/// Returns the query-parameter representation (`"all"`, `"members"`, or `"paid"`).
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::All => "all",
			Self::Members => "members",
			Self::Paid => "paid",
		}
	}
}

/// Visual theme preset for the OBS overlay.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTheme {
	/// Default light/vibrant comic bubble palette.
	#[default]
	Default,
	/// Dark card surface for bright streams.
	Dark,
	/// High-contrast accessibility palette (`"high-contrast"`).
	#[serde(rename = "high-contrast")]
	HighContrast,
}

impl OverlayTheme {
	/// Returns the query-parameter representation (`"default"`, `"dark"`, or `"high-contrast"`).
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Default => "default",
			Self::Dark => "dark",
			Self::HighContrast => "high-contrast",
		}
	}
}

/// Persistent OBS overlay appearance and filter preferences matching `web/src/types/api.ts`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
	clippy::struct_excessive_bools,
	reason = "independent user-facing overlay display toggles"
)]
pub struct OverlayPrefs {
	/// Maximum simultaneous bubbles shown on screen (default `4`).
	pub max:           u32,
	/// Seconds before a bubble fades out, or `0` to keep until pushed off (default `0`).
	pub fade:          u32,
	/// Whether author avatars are displayed (default `true`).
	pub avatar:        bool,
	/// Whether role and member badges are displayed (default `true`).
	pub badges:        bool,
	/// Bubble horizontal alignment (default `left`).
	pub align:         OverlayAlign,
	/// Category filter (default `all`).
	pub only:          OverlayOnly,
	/// Whether messages starting with `!` are hidden (default `true`).
	pub hide_commands: bool,
	/// Whether Super Chat celebration animations are enabled (default `true`).
	pub celebrate:     bool,
	/// Active visual theme (default `default`).
	pub theme:         OverlayTheme,
	/// Browser Source frame preset (default `small`).
	pub layout:        OverlayLayout,
}

impl OverlayPrefs {
	const DEFAULT_MAX: u32 = 4;

	/// Clamps numeric overlay preferences into safe bounds matching the web UI.
	pub fn sanitize(&mut self) {
		self.max = self.max.clamp(1, 20);
		self.fade = self.fade.min(600);
	}

	/// Formats non-default overlay options into an OBS URL query string (including leading `?` if non-empty).
	#[must_use]
	pub fn to_query_string(&self, lang: UiLang) -> String {
		let mut pairs: Vec<(&'static str, String)> = Vec::new();
		if self.max != Self::DEFAULT_MAX {
			pairs.push(("max", self.max.to_string()));
		}
		if self.fade != 0 {
			pairs.push(("fade", self.fade.to_string()));
		}
		if !self.avatar {
			pairs.push(("avatar", "0".to_owned()));
		}
		if !self.badges {
			pairs.push(("badges", "0".to_owned()));
		}
		if self.align != OverlayAlign::Left {
			pairs.push(("align", self.align.as_str().to_owned()));
		}
		if self.only != OverlayOnly::All {
			pairs.push(("only", self.only.as_str().to_owned()));
		}
		if self.hide_commands {
			pairs.push(("hideCommands", "1".to_owned()));
		}
		if !self.celebrate {
			pairs.push(("celebrate", "0".to_owned()));
		}
		if self.theme != OverlayTheme::Default {
			pairs.push(("theme", self.theme.as_str().to_owned()));
		}
		pairs.push(("lang", lang.as_str().to_owned()));

		let mut ser = url::form_urlencoded::Serializer::new(String::new());
		for (key, value) in pairs {
			ser.append_pair(key, &value);
		}
		let encoded = ser.finish();
		if encoded.is_empty() { String::new() } else { format!("?{encoded}") }
	}
}

impl Default for OverlayPrefs {
	fn default() -> Self {
		Self {
			max:           Self::DEFAULT_MAX,
			fade:          0,
			avatar:        true,
			badges:        true,
			align:         OverlayAlign::Left,
			only:          OverlayOnly::All,
			hide_commands: true,
			celebrate:     true,
			theme:         OverlayTheme::Default,
			layout:        OverlayLayout::Small,
		}
	}
}

/// Partial update payload for [`OverlayPrefs`] used by `PUT /api/prefs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlayPrefsPatch {
	/// Optional maximum message count override.
	pub max:           Option<u32>,
	/// Optional fade duration override in seconds.
	pub fade:          Option<u32>,
	/// Optional avatar visibility override.
	pub avatar:        Option<bool>,
	/// Optional badge visibility override.
	pub badges:        Option<bool>,
	/// Optional alignment override.
	pub align:         Option<OverlayAlign>,
	/// Optional event filter override.
	pub only:          Option<OverlayOnly>,
	/// Optional bot-command hiding override.
	pub hide_commands: Option<bool>,
	/// Optional Super Chat celebration override.
	pub celebrate:     Option<bool>,
	/// Optional theme override.
	pub theme:         Option<OverlayTheme>,
	/// Optional frame preset override.
	pub layout:        Option<OverlayLayout>,
}

/// Partial update payload for [`TtsRules`] used by `PUT /api/prefs`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TtsRulesPatch {
	/// Optional TTS master enable switch.
	pub enabled:               Option<bool>,
	/// Optional spoken TTS language.
	pub lang:                  Option<TtsLang>,
	/// Optional primary TTS provider choice.
	pub provider:              Option<TtsProviderChoice>,
	/// Optional fallback-to-Translate flag.
	pub fallback_to_translate: Option<bool>,
	/// Optional Google Cloud voice name.
	pub voice:                 Option<String>,
	/// Optional Super Chat narration toggle.
	pub read_super_chat:       Option<bool>,
	/// Optional gift-membership narration toggle.
	pub read_gift_purchase:    Option<bool>,
	/// Optional minimum VND threshold.
	pub min_amount_vnd:        Option<u64>,
	/// Optional maximum message character length.
	pub max_message_chars:     Option<usize>,
	/// Optional overlay playback volume (`[0.0, 1.0]`).
	pub volume:                Option<f32>,
	/// Optional speaking rate multiplier (`[0.25, 4.0]`).
	pub rate:                  Option<f32>,
	/// Optional Super Chat template string.
	pub super_chat_template:   Option<String>,
	/// Optional gift membership template string.
	pub gift_template:         Option<String>,
	/// Optional TTS blocked word list.
	pub blocked_words:         Option<Vec<String>>,
}

/// Reader spacing options.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderDensity {
	/// Regular spacing.
	Comfortable,
	/// Shorter spacing.
	Compact,
}

/// Reader color schemes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderTheme {
	/// Light reader theme.
	Light,
	/// Dark reader theme.
	Dark,
}

macro_rules! reader_prefs {
	($($(#[$doc:meta])* $field:ident: $kind:ty = $default:expr),+ $(,)?) => {
		/// Persistent Reader appearance, filters, and playback defaults.
		#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
		#[serde(default)]
		pub struct ReaderPrefs {
			$($(#[$doc])* pub $field: $kind,)+
		}

		/// Partial update to the persistent Reader preferences.
		#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
		pub struct ReaderPrefsPatch {
			$($(#[$doc])* pub $field: Option<$kind>,)+
		}

		impl Default for ReaderPrefs {
			fn default() -> Self { Self { $($field: $default,)+ } }
		}

		impl ReaderPrefs {
			fn apply_patch(&mut self, patch: &ReaderPrefsPatch) {
				$(if let Some(value) = &patch.$field {
					self.$field.clone_from(value);
				})+
			}
		}
	};
}

reader_prefs! {
	/// Font size in CSS pixels.
	font_size: i32 = 24,
	/// Seconds before the highlights rail collapses, or zero to keep it open.
	rail_auto_collapse_sec: i32 = 20,
	/// Spacing between chat rows.
	density: ReaderDensity = ReaderDensity::Comfortable,
	/// Reader color scheme.
	theme: ReaderTheme = ReaderTheme::Light,
	/// Replay speed multiplier.
	rate: f64 = 1.0,
	/// Show only member chat.
	only_members: bool = false,
	/// Show only mentions.
	only_mentions: bool = false,
	/// Show only questions.
	only_questions: bool = false,
	/// Handle matched by the mentions filter.
	mention_handle: String = String::new(),
	/// Hide chat commands.
	hide_commands: bool = false,
	/// Collapse consecutive duplicate messages.
	merge_repeats: bool = true,
	/// Pause while hovering over chat.
	pause_on_hover: bool = true,
	/// Comma-separated highlights.
	highlight_keywords: String = String::new(),
	/// Keep the highlights rail open.
	rail_locked: bool = false,
	/// Show the replay timeline.
	show_timeline: bool = false,
}

impl ReaderPrefs {
	fn sanitize(&mut self) {
		self.font_size = self.font_size.clamp(16, 38);
		self.rail_auto_collapse_sec = self.rail_auto_collapse_sec.clamp(0, 120);
		let speeds = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
		self.rate = speeds
			.into_iter()
			.min_by(|a, b| (a - self.rate).abs().total_cmp(&(b - self.rate).abs()))
			.unwrap_or(1.0);
		truncate_chars(&mut self.mention_handle, 80);
		truncate_chars(&mut self.highlight_keywords, 300);
	}
}

fn truncate_chars(value: &mut String, max: usize) {
	if let Some((end, _)) = value.char_indices().nth(max) {
		value.truncate(end);
	}
}

/// Partial JSON payload accepted by `PUT /api/prefs`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrefsUpdatePayload {
	/// Optional UI language override.
	pub lang:                  Option<UiLang>,
	/// Optional last connected stream URL/target.
	pub last_url:              Option<String>,
	/// Optional local server port override.
	pub port:                  Option<u16>,
	/// Optional launch-browser-on-start toggle.
	pub open_browser_on_start: Option<bool>,
	/// Optional auto-reconnect toggle.
	pub auto_reconnect:        Option<bool>,
	/// Optional partial overlay preferences update.
	pub overlay:               Option<OverlayPrefsPatch>,
	/// Optional partial Reader update.
	pub reader:                Option<ReaderPrefsPatch>,
	/// Optional partial TTS rules update.
	pub tts:                   Option<TtsRulesPatch>,
	/// Optional Google Cloud API key update; empty string clears the stored key.
	pub cloud_api_key:         Option<String>,
}

impl fmt::Debug for PrefsUpdatePayload {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("PrefsUpdatePayload")
			.field("lang", &self.lang)
			.field("last_url", &self.last_url)
			.field("port", &self.port)
			.field("open_browser_on_start", &self.open_browser_on_start)
			.field("auto_reconnect", &self.auto_reconnect)
			.field("overlay", &self.overlay)
			.field("reader", &self.reader)
			.field("tts", &self.tts)
			.field("cloud_api_key", &self.cloud_api_key.as_ref().map(|_| "[REDACTED]"))
			.finish()
	}
}

/// Runtime status of the optional local ONNX toxicity model reported in `GET /api/prefs`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MlStatus {
	/// Whether the local ONNX Runtime and toxicity model loaded cleanly.
	pub available:     bool,
	/// Human-readable model identifier (`"Horizon-Labs/multilingual-toxicity-small"`).
	pub model_name:    String,
	/// Quantization/format version string (`"ModernBERT · int8 ONNX"`).
	pub model_version: String,
	/// Optional diagnostic code or message when `available` is `false`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reason:        Option<String>,
}

impl MlStatus {
	/// Default Hugging Face model name.
	pub const MODEL_NAME: &'static str = "Horizon-Labs/multilingual-toxicity-small";
	/// Default quantized model version string.
	pub const MODEL_VERSION: &'static str = "ModernBERT · int8 ONNX";

	/// Constructs a status indicating the ONNX toxicity model is loaded and ready.
	#[must_use]
	pub fn available() -> Self {
		Self {
			available:     true,
			model_name:    Self::MODEL_NAME.to_owned(),
			model_version: Self::MODEL_VERSION.to_owned(),
			reason:        None,
		}
	}

	/// Constructs a status indicating the ONNX toxicity model is unavailable.
	#[must_use]
	pub fn unavailable(reason: impl Into<String>) -> Self {
		Self {
			available:     false,
			model_name:    Self::MODEL_NAME.to_owned(),
			model_version: Self::MODEL_VERSION.to_owned(),
			reason:        Some(reason.into()),
		}
	}
}

/// Complete persisted desktop preferences stored in `prefs.json` (never contains secrets).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
	/// Active UI language (`"vi"` or `"en"`).
	pub lang:                  UiLang,
	/// Most recently connected `YouTube` live URL, video ID, or `@channel`.
	pub last_url:              String,
	/// Local loopback HTTP port (default `7878`).
	pub port:                  u16,
	/// Whether to open the browser control page automatically on startup (default `true`).
	pub open_browser_on_start: bool,
	/// Whether to reconnect automatically to `last_url` on startup (default `false`).
	pub auto_reconnect:        bool,
	/// Persistent OBS overlay options.
	pub overlay:               OverlayPrefs,
	/// Reader preferences.
	pub reader:                ReaderPrefs,
	/// Persistent text-to-speech rules.
	pub tts:                   TtsRules,
	/// Persistent comment moderation policy settings.
	pub moderation_config:     ModerationConfig,
	/// Persistent editable moderation keyword and sensitive-topic lists.
	pub moderation_lists:      ModerationLists,
	/// Persistently blocked canonical `YouTube` channel IDs.
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub blocked_users:         Vec<String>,
}

impl Prefs {
	/// Builds default preferences seeded with the detected OS UI language.
	#[must_use]
	pub fn default_for_os() -> Self { Self { lang: UiLang::detect_os(), ..Self::default() } }

	/// Clamps numeric fields into safe operating ranges.
	pub fn sanitize(&mut self) {
		if self.port < 1024 {
			self.port = ServerConfig::DEFAULT_PORT;
		}
		self.overlay.sanitize();
		self.reader.sanitize();
		self.tts.volume = if self.tts.volume.is_finite() {
			self.tts.volume.clamp(0.0, 1.0)
		} else {
			TtsRules::DEFAULT_VOLUME
		};
		self.tts.rate = if self.tts.rate.is_finite() {
			self.tts.rate.clamp(0.25, 4.0)
		} else {
			TtsRules::DEFAULT_RATE
		};
		self.tts.max_message_chars = self.tts.max_message_chars.min(500);
		self.moderation_config.overlay_hold_ms = self.moderation_config.clamped_overlay_hold_ms();
	}

	/// Applies a partial HTTP update payload to this preferences struct.
	pub fn apply_patch(&mut self, patch: &PrefsUpdatePayload) {
		if let Some(lang) = patch.lang {
			self.lang = lang;
		}
		if let Some(last_url) = &patch.last_url {
			last_url.trim().clone_into(&mut self.last_url);
		}
		if let Some(port) = patch.port {
			self.port = port;
		}
		if let Some(open) = patch.open_browser_on_start {
			self.open_browser_on_start = open;
		}
		if let Some(reconnect) = patch.auto_reconnect {
			self.auto_reconnect = reconnect;
		}
		if let Some(overlay) = &patch.overlay {
			if let Some(max) = overlay.max {
				self.overlay.max = max;
			}
			if let Some(fade) = overlay.fade {
				self.overlay.fade = fade;
			}
			if let Some(avatar) = overlay.avatar {
				self.overlay.avatar = avatar;
			}
			if let Some(badges) = overlay.badges {
				self.overlay.badges = badges;
			}
			if let Some(align) = overlay.align {
				self.overlay.align = align;
			}
			if let Some(only) = overlay.only {
				self.overlay.only = only;
			}
			if let Some(hide_commands) = overlay.hide_commands {
				self.overlay.hide_commands = hide_commands;
			}
			if let Some(celebrate) = overlay.celebrate {
				self.overlay.celebrate = celebrate;
			}
			if let Some(theme) = overlay.theme {
				self.overlay.theme = theme;
			}
			if let Some(layout) = overlay.layout {
				self.overlay.layout = layout;
			}
		}
		if let Some(reader) = &patch.reader {
			self.reader.apply_patch(reader);
		}
		if let Some(tts) = &patch.tts {
			if let Some(enabled) = tts.enabled {
				self.tts.enabled = enabled;
			}
			if let Some(lang) = tts.lang {
				self.tts.lang = lang;
			}
			if let Some(provider) = tts.provider {
				self.tts.provider = provider;
			}
			if let Some(fallback) = tts.fallback_to_translate {
				self.tts.fallback_to_translate = fallback;
			}
			if let Some(voice) = &tts.voice {
				voice.trim().clone_into(&mut self.tts.voice);
			}
			if let Some(read_sc) = tts.read_super_chat {
				self.tts.read_super_chat = read_sc;
			}
			if let Some(read_gift) = tts.read_gift_purchase {
				self.tts.read_gift_purchase = read_gift;
			}
			if let Some(min_vnd) = tts.min_amount_vnd {
				self.tts.min_amount_vnd = min_vnd;
			}
			if let Some(max_chars) = tts.max_message_chars {
				self.tts.max_message_chars = max_chars;
			}
			if let Some(volume) = tts.volume {
				self.tts.volume = volume;
			}
			if let Some(rate) = tts.rate {
				self.tts.rate = rate;
			}
			if let Some(tpl) = &tts.super_chat_template {
				self.tts.super_chat_template.clone_from(tpl);
			}
			if let Some(tpl) = &tts.gift_template {
				self.tts.gift_template.clone_from(tpl);
			}
			if let Some(words) = &tts.blocked_words {
				self.tts.blocked_words.clone_from(words);
			}
		}
		self.sanitize();
	}

	/// Projects persisted preferences and runtime status into the wire-safe [`AppPrefs`] DTO.
	#[must_use]
	pub fn to_app_prefs(
		&self,
		cloud_api_key: Option<&str>,
		config_path: &Path,
		tts_last_error: Option<String>,
		ml_status: MlStatus,
	) -> AppPrefs {
		let has_key = cloud_api_key.is_some_and(|key| !key.trim().is_empty());
		let masked = cloud_api_key.and_then(|key| {
			let trimmed = key.trim();
			(!trimmed.is_empty()).then(|| SecretsFile::mask_key(trimmed))
		});
		AppPrefs {
			lang: self.lang,
			last_url: self.last_url.clone(),
			port: self.port,
			open_browser_on_start: self.open_browser_on_start,
			auto_reconnect: self.auto_reconnect,
			overlay: self.overlay.clone(),
			reader: self.reader.clone(),
			tts: self.tts.clone(),
			has_cloud_api_key: has_key,
			cloud_api_key_masked: masked,
			config_path: config_path.display().to_string(),
			tts_last_error,
			ml_status,
		}
	}
}

impl Default for Prefs {
	fn default() -> Self {
		Self {
			lang:                  UiLang::Vi,
			last_url:              String::new(),
			port:                  ServerConfig::DEFAULT_PORT,
			open_browser_on_start: true,
			auto_reconnect:        false,
			overlay:               OverlayPrefs::default(),
			reader:                ReaderPrefs::default(),
			tts:                   TtsRules::default(),
			moderation_config:     ModerationConfig::default(),
			moderation_lists:      ModerationLists::default_seeded(),
			blocked_users:         Vec::new(),
		}
	}
}

/// Wire-safe preferences response returned by `GET /api/prefs`, `PUT /api/prefs`, and `POST /api/prefs/reset`.
///
/// Strictly matches `AppPrefs` in `web/src/types/api.ts` and never exposes the raw Google Cloud API key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppPrefs {
	/// Active UI language (`"vi"` or `"en"`).
	pub lang:                  UiLang,
	/// Most recently connected `YouTube` live target.
	pub last_url:              String,
	/// Configured local server port.
	pub port:                  u16,
	/// Whether the browser control panel opens on startup.
	pub open_browser_on_start: bool,
	/// Whether the app reconnects to `last_url` automatically on startup.
	pub auto_reconnect:        bool,
	/// Overlay appearance preferences.
	pub overlay:               OverlayPrefs,
	/// Reader preferences.
	pub reader:                ReaderPrefs,
	/// Text-to-speech rules.
	pub tts:                   TtsRules,
	/// Whether a Google Cloud API key is currently stored in `secrets.json`.
	pub has_cloud_api_key:     bool,
	/// Masked preview of the stored Google Cloud API key (for example `"AIza••••1234"`), never raw.
	pub cloud_api_key_masked:  Option<String>,
	/// Filesystem path of the active `prefs.json` file.
	pub config_path:           String,
	/// Most recent machine-readable TTS error code, if any.
	pub tts_last_error:        Option<String>,
	/// Availability and metadata of the local ONNX toxicity model.
	pub ml_status:             MlStatus,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct SecretsFile {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	cloud_api_key: Option<String>,
}

impl fmt::Debug for SecretsFile {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SecretsFile")
			.field("cloud_api_key", &self.cloud_api_key.as_ref().map(|_| "[REDACTED]"))
			.finish()
	}
}

impl SecretsFile {
	/// Produces a non-reversible masked preview such as `"AIza••••1234"`.
	fn mask_key(raw: &str) -> String {
		let chars: Vec<char> = raw.chars().collect();
		if chars.len() < 10 {
			return "••••".to_owned();
		}
		let prefix: String = chars[..4].iter().collect();
		let suffix: String = chars[chars.len() - 4..].iter().collect();
		format!("{prefix}••••{suffix}")
	}
}

/// Errors returned when persisting preferences or secrets to disk.
#[derive(Debug, Error)]
pub enum PrefsError {
	/// Filesystem I/O failure while creating directories, writing, setting permissions, or renaming.
	#[error("preferences I/O error: {0}")]
	Io(#[from] io::Error),
	/// JSON serialization failure.
	#[error("preferences serialization error: {0}")]
	Json(#[from] serde_json::Error),
}

/// Atomic file store for `prefs.json` and mode-`0600` `secrets.json`.
#[derive(Clone, Debug)]
pub struct PrefsStore {
	dir: PathBuf,
}

impl PrefsStore {
	/// Resolves the platform-standard user configuration directory for YLC.
	///
	/// Order of precedence:
	/// 1. `$XDG_CONFIG_HOME/ylc` when `XDG_CONFIG_HOME` is non-empty.
	/// 2. `~/Library/Application Support/ylc` on macOS.
	/// 3. `%APPDATA%\ylc` on Windows.
	/// 4. `~/.config/ylc` on other Unix platforms.
	/// 5. `.ylc` in the current working directory as a final fallback.
	#[must_use]
	pub fn default_location() -> Self { Self { dir: Self::resolve_os_config_dir() } }

	/// Creates a store rooted at an explicit directory (primarily for tests and portable runs).
	#[must_use]
	pub fn in_dir(dir: impl Into<PathBuf>) -> Self { Self { dir: dir.into() } }

	/// Returns the base directory holding `prefs.json` and `secrets.json`.
	#[must_use]
	pub fn dir(&self) -> &Path { &self.dir }

	/// Returns the full path to `prefs.json`.
	#[must_use]
	pub fn prefs_path(&self) -> PathBuf { self.dir.join("prefs.json") }

	/// Returns the full path to the moderation database.
	#[must_use]
	pub fn db_path(&self) -> PathBuf { self.dir.join("ylc.db") }

	/// Returns the full path to `secrets.json`.
	#[must_use]
	pub fn secrets_path(&self) -> PathBuf { self.dir.join("secrets.json") }

	/// Loads preferences from `prefs.json`, returning OS defaults if missing or unreadable.
	#[must_use]
	pub fn load(&self) -> Prefs {
		let path = self.prefs_path();
		let Ok(raw) = fs::read_to_string(&path) else {
			return Prefs::default_for_os();
		};
		match serde_json::from_str::<Prefs>(&raw) {
			Ok(mut prefs) => {
				prefs.sanitize();
				prefs
			}
			Err(err) => {
				tracing::warn!(path = %path.display(), error = %err, "failed to parse prefs.json; using defaults");
				Prefs::default_for_os()
			}
		}
	}

	/// Atomically writes `prefs` to `prefs.json` via a same-directory temp file and rename.
	///
	/// # Errors
	///
	/// Returns [`PrefsError`] if directory creation, serialization, writing, or renaming fails.
	pub fn save(&self, prefs: &Prefs) -> Result<(), PrefsError> {
		let encoded = serde_json::to_vec_pretty(prefs)?;
		Self::write_atomic(&self.prefs_path(), &encoded, false)
	}

	/// Loads the optional Google Cloud API key from `secrets.json`.
	#[must_use]
	pub fn load_cloud_api_key(&self) -> Option<String> {
		let path = self.secrets_path();
		let raw = fs::read_to_string(&path).ok()?;
		let parsed = serde_json::from_str::<SecretsFile>(&raw).ok()?;
		parsed.cloud_api_key.and_then(|key| {
			let trimmed = key.trim().to_owned();
			(!trimmed.is_empty()).then_some(trimmed)
		})
	}

	/// Atomically saves or clears the Google Cloud API key in `secrets.json` with `0o600` permissions on Unix.
	///
	/// # Errors
	///
	/// Returns [`PrefsError`] if directory creation, writing, permission enforcement, or renaming fails.
	pub fn save_cloud_api_key(&self, key: Option<&str>) -> Result<(), PrefsError> {
		let path = self.secrets_path();
		let cleaned = key.map(str::trim).filter(|val| !val.is_empty()).map(str::to_owned);
		if cleaned.is_none() {
			match fs::remove_file(&path) {
				Ok(()) => return Ok(()),
				Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
				Err(err) => return Err(PrefsError::Io(err)),
			}
		}
		let payload = SecretsFile { cloud_api_key: cleaned };
		let encoded = serde_json::to_vec_pretty(&payload)?;
		Self::write_atomic(&path, &encoded, true)
	}

	/// Produces a redacted preview string for an API key without exposing secret characters.
	#[must_use]
	pub fn mask_api_key(raw: &str) -> String { SecretsFile::mask_key(raw.trim()) }

	fn resolve_os_config_dir() -> PathBuf {
		if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
			&& !xdg.is_empty()
		{
			return PathBuf::from(xdg).join("ylc");
		}

		#[cfg(target_os = "macos")]
		if let Some(home) = env::var_os("HOME")
			&& !home.is_empty()
		{
			return PathBuf::from(home).join("Library").join("Application Support").join("ylc");
		}

		#[cfg(target_os = "windows")]
		if let Some(appdata) = env::var_os("APPDATA")
			&& !appdata.is_empty()
		{
			return PathBuf::from(appdata).join("ylc");
		}

		if let Some(home) = env::var_os("HOME")
			&& !home.is_empty()
		{
			return PathBuf::from(home).join(".config").join("ylc");
		}

		PathBuf::from(".ylc")
	}

	fn write_atomic(target: &Path, bytes: &[u8], secret: bool) -> Result<(), PrefsError> {
		let Some(parent) = target.parent() else {
			return Err(PrefsError::Io(io::Error::new(
				io::ErrorKind::InvalidInput,
				"target path has no parent directory",
			)));
		};
		fs::create_dir_all(parent)?;

		let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
		let file_name = target.file_name().and_then(|name| name.to_str()).unwrap_or("ylc");
		let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", process::id()));

		let mut options = OpenOptions::new();
		options.write(true).create_new(true);
		#[cfg(unix)]
		if secret {
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		#[cfg(not(unix))]
		let _ = secret;

		let mut file = options.open(&tmp_path)?;
		if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
			let _ = fs::remove_file(&tmp_path);
			return Err(PrefsError::Io(err));
		}
		drop(file);

		#[cfg(unix)]
		if secret {
			use std::os::unix::fs::PermissionsExt;
			let perms = fs::Permissions::from_mode(0o600);
			if let Err(err) = fs::set_permissions(&tmp_path, perms) {
				let _ = fs::remove_file(&tmp_path);
				return Err(PrefsError::Io(err));
			}
		}

		if let Err(err) = fs::rename(&tmp_path, target) {
			let _ = fs::remove_file(&tmp_path);
			return Err(PrefsError::Io(err));
		}

		Ok(())
	}
}

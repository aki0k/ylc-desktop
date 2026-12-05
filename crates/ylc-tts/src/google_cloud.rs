use std::{fmt, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Client, Response};
use serde::{Deserialize, Serialize};

use crate::{Audio, TtsError, TtsLang, TtsProvider};

/// Redacted Google Cloud API key wrapper that never prints its secret in [`fmt::Debug`].
#[derive(Clone, Eq, PartialEq)]
pub struct ApiKey(String);

impl ApiKey {
	const MAX_LEN: usize = 128;
	const MIN_LEN: usize = 20;

	/// Validates and wraps a Google Cloud API key.
	///
	/// # Errors
	///
	/// Returns [`TtsError::Unauthorized`] if the key does not pass [`Self::validate_format`].
	pub fn new(raw: impl Into<String>) -> Result<Self, TtsError> {
		let trimmed = raw.into().trim().to_owned();
		if !Self::validate_format(&trimmed) {
			return Err(TtsError::Unauthorized);
		}
		Ok(Self(trimmed))
	}

	/// Returns `true` when `value` matches the expected Google Cloud API key shape
	/// (starts with `AIza`, length 20..=128, URL-safe ASCII characters only).
	#[must_use]
	pub fn validate_format(value: &str) -> bool {
		let trimmed = value.trim();
		trimmed.starts_with("AIza")
			&& (Self::MIN_LEN..=Self::MAX_LEN).contains(&trimmed.len())
			&& trimmed.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
	}

	/// Returns the raw key string for authenticated request headers.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }
}

impl fmt::Debug for ApiKey {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("ApiKey(\"[REDACTED]\")") }
}

/// Google Cloud Text-to-Speech voice identifier (e.g., `vi-VN-Standard-A`).
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CloudVoice(String);

impl CloudVoice {
	const EN_PRESETS: &'static [&'static str] = &[
		"en-US-Standard-C",
		"en-US-Standard-D",
		"en-US-Wavenet-C",
		"en-US-Wavenet-D",
		"en-US-Neural2-C",
		"en-US-Neural2-D",
	];
	const VI_PRESETS: &'static [&'static str] = &[
		"vi-VN-Standard-A",
		"vi-VN-Standard-B",
		"vi-VN-Standard-C",
		"vi-VN-Standard-D",
		"vi-VN-Wavenet-A",
		"vi-VN-Wavenet-B",
		"vi-VN-Wavenet-C",
		"vi-VN-Wavenet-D",
		"vi-VN-Neural2-A",
		"vi-VN-Neural2-D",
	];

	/// Wraps a voice name, trimming surrounding whitespace.
	#[must_use]
	pub fn new(name: impl Into<String>) -> Self { Self(name.into().trim().to_owned()) }

	/// Returns the default voice preset for `lang`.
	#[must_use]
	pub fn default_for(lang: TtsLang) -> Self {
		match lang {
			TtsLang::Vi => Self("vi-VN-Standard-A".to_owned()),
			TtsLang::En => Self("en-US-Standard-C".to_owned()),
		}
	}

	/// Lists Standard, `WaveNet`, and Neural2 voice presets for `lang`.
	#[must_use]
	pub const fn presets(lang: TtsLang) -> &'static [&'static str] {
		match lang {
			TtsLang::Vi => Self::VI_PRESETS,
			TtsLang::En => Self::EN_PRESETS,
		}
	}

	/// Returns the voice identifier string.
	#[must_use]
	pub fn as_str(&self) -> &str { &self.0 }

	/// Extracts the BCP-47 language prefix (such as `vi-VN`) from the voice name,
	/// falling back to `fallback.bcp47()`.
	#[must_use]
	pub fn language_code(&self, fallback: TtsLang) -> &str {
		let mut parts = self.0.split('-');
		if let (Some(lang), Some(region)) = (parts.next(), parts.next())
			&& !lang.is_empty()
			&& !region.is_empty()
		{
			let end = lang.len() + 1 + region.len();
			if self.0.is_char_boundary(end) {
				return &self.0[..end];
			}
		}
		fallback.bcp47()
	}
}

impl Default for CloudVoice {
	fn default() -> Self { Self::default_for(TtsLang::Vi) }
}

/// Official Google Cloud Text-to-Speech provider authenticated via `X-Goog-Api-Key`.
#[derive(Clone, Debug)]
pub struct GoogleCloudTts {
	http:     Client,
	api_key:  ApiKey,
	voice:    CloudVoice,
	lang:     TtsLang,
	rate:     f32,
	endpoint: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizeRequest<'a> {
	input:        SynthesisInput<'a>,
	voice:        VoiceSelection<'a>,
	audio_config: AudioConfig,
}

#[derive(Serialize)]
struct SynthesisInput<'a> {
	text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VoiceSelection<'a> {
	language_code: &'a str,
	name:          &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioConfig {
	audio_encoding: &'static str,
	speaking_rate:  f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SynthesizeResponse {
	audio_content: String,
}

impl GoogleCloudTts {
	const API_KEY_HEADER: &'static str = "X-Goog-Api-Key";
	const DEFAULT_ENDPOINT: &'static str = "https://texttospeech.googleapis.com/v1/text:synthesize";
	/// Default per-request HTTP timeout.
	pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
	/// Maximum characters accepted in a single Google Cloud TTS request.
	pub const MAX_CHARS: usize = 4500;
	const MAX_JSON_RESPONSE_BYTES: usize = (Audio::MAX_CLIP_BYTES * 4 / 3) + 64 * 1024;

	/// Creates a Google Cloud TTS client with a 10-second timeout.
	///
	/// # Errors
	///
	/// Returns [`TtsError::Network`] if the HTTP client cannot be constructed.
	pub fn new(
		api_key: ApiKey,
		lang: TtsLang,
		voice: CloudVoice,
		rate: f32,
	) -> Result<Self, TtsError> {
		let http = Client::builder()
			.timeout(Self::DEFAULT_TIMEOUT)
			.redirect(reqwest::redirect::Policy::none())
			.build()?;
		Ok(Self::with_client(http, api_key, lang, voice, rate))
	}

	/// Creates a provider reusing an existing `reqwest::Client`.
	#[must_use]
	pub fn with_client(
		http: Client,
		api_key: ApiKey,
		lang: TtsLang,
		voice: CloudVoice,
		rate: f32,
	) -> Self {
		let safe_rate = if rate.is_finite() { rate.clamp(0.25, 4.0) } else { 1.0 };
		Self {
			http,
			api_key,
			voice,
			lang,
			rate: safe_rate,
			endpoint: Self::DEFAULT_ENDPOINT.to_owned(),
		}
	}

	/// Overrides the API endpoint URL (primarily for local testing).
	#[must_use]
	pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
		self.endpoint = endpoint.into();
		self
	}

	/// Returns the configured spoken language.
	#[must_use]
	pub const fn lang(&self) -> TtsLang { self.lang }

	/// Returns the configured Google Cloud voice.
	#[must_use]
	pub const fn voice(&self) -> &CloudVoice { &self.voice }

	/// Returns the clamped speaking rate in `[0.25, 4.0]`.
	#[must_use]
	pub const fn rate(&self) -> f32 { self.rate }

	async fn read_bounded(mut response: Response, limit: usize) -> Result<Vec<u8>, TtsError> {
		if response.content_length().is_some_and(|len| len > limit as u64) {
			return Err(TtsError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES });
		}
		let mut buf = Vec::new();
		while let Some(chunk) = response.chunk().await? {
			if chunk.len() > limit.saturating_sub(buf.len()) {
				return Err(TtsError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES });
			}
			buf.extend_from_slice(&chunk);
		}
		Ok(buf)
	}
}

impl TtsProvider for GoogleCloudTts {
	type Error = TtsError;

	fn max_chars(&self) -> usize { Self::MAX_CHARS }

	fn error_code(&self, error: &Self::Error) -> &'static str { error.code() }

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		let trimmed = text.trim();
		if trimmed.is_empty() {
			return Err(TtsError::EmptyText);
		}

		let voice_name = if self.voice.as_str().is_empty() {
			CloudVoice::default_for(self.lang)
		} else {
			self.voice.clone()
		};
		let body = SynthesizeRequest {
			input:        SynthesisInput { text: trimmed },
			voice:        VoiceSelection {
				language_code: voice_name.language_code(self.lang),
				name:          voice_name.as_str(),
			},
			audio_config: AudioConfig { audio_encoding: "MP3", speaking_rate: self.rate },
		};

		let response = self
			.http
			.post(&self.endpoint)
			.header(Self::API_KEY_HEADER, self.api_key.as_str())
			.json(&body)
			.send()
			.await?;

		if !response.status().is_success() {
			return Err(TtsError::from_status(response.status()));
		}

		let raw = Self::read_bounded(response, Self::MAX_JSON_RESPONSE_BYTES).await?;
		let parsed: SynthesizeResponse =
			serde_json::from_slice(&raw).map_err(|err| TtsError::Decode(err.to_string()))?;

		if parsed.audio_content.trim().is_empty() {
			return Err(TtsError::Decode("Google Cloud TTS returned empty audioContent".to_owned()));
		}

		let decoded = STANDARD
			.decode(parsed.audio_content.trim())
			.map_err(|err| TtsError::Decode(err.to_string()))?;
		if decoded.is_empty() {
			return Err(TtsError::Decode("decoded audioContent was empty".to_owned()));
		}

		Audio::mpeg(decoded)
	}
}

use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Client, Response, header::{CONTENT_TYPE, REFERER, USER_AGENT}};

use crate::{Audio, TtsError, TtsLang, TtsProvider};

/// Unofficial Google Translate text-to-speech provider ("chị Google" voice, no API key).
#[derive(Clone, Debug)]
pub struct GoogleTranslateTts {
	http:     Client,
	lang:     TtsLang,
	endpoint: String,
}

impl GoogleTranslateTts {
	const BROWSER_USER_AGENT: &'static str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
	const DEFAULT_ENDPOINT: &'static str = "https://translate.google.com/translate_tts";
	/// Default per-request HTTP timeout.
	pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
	/// Maximum characters accepted in a single Translate TTS request.
	pub const MAX_CHARS: usize = 200;
	const REFERER_URL: &'static str = "https://translate.google.com/";

	/// Creates a new Google Translate TTS client with a 10-second timeout.
	///
	/// # Errors
	///
	/// Returns [`TtsError::Network`] if the HTTP client cannot be constructed.
	pub fn new(lang: TtsLang) -> Result<Self, TtsError> {
		let http = Client::builder()
			.timeout(Self::DEFAULT_TIMEOUT)
			.user_agent(Self::BROWSER_USER_AGENT)
			.redirect(reqwest::redirect::Policy::limited(3))
			.build()?;
		Ok(Self::with_client(http, lang))
	}

	/// Creates a provider reusing an existing `reqwest::Client`.
	#[must_use]
	pub fn with_client(http: Client, lang: TtsLang) -> Self {
		Self { http, lang, endpoint: Self::DEFAULT_ENDPOINT.to_owned() }
	}

	/// Overrides the request endpoint URL (primarily for local testing).
	#[must_use]
	pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
		self.endpoint = endpoint.into();
		self
	}

	/// Returns the configured spoken language.
	#[must_use]
	pub const fn lang(&self) -> TtsLang { self.lang }

	/// Builds the percent-encoded Google Translate TTS request URL for `text`.
	#[must_use]
	pub fn build_url(&self, text: &str) -> String {
		let encoded = utf8_percent_encode(text, NON_ALPHANUMERIC);
		format!("{}?ie=UTF-8&tl={}&client=tw-ob&q={encoded}", self.endpoint, self.lang.translate_code())
	}

	async fn read_bounded(mut response: Response, limit: usize) -> Result<Vec<u8>, TtsError> {
		if response.content_length().is_some_and(|len| len > limit as u64) {
			return Err(TtsError::ClipTooLarge { limit });
		}
		let mut buf = Vec::new();
		while let Some(chunk) = response.chunk().await? {
			if chunk.len() > limit.saturating_sub(buf.len()) {
				return Err(TtsError::ClipTooLarge { limit });
			}
			buf.extend_from_slice(&chunk);
		}
		Ok(buf)
	}
}

impl TtsProvider for GoogleTranslateTts {
	type Error = TtsError;

	fn max_chars(&self) -> usize { Self::MAX_CHARS }

	fn error_code(&self, error: &Self::Error) -> &'static str { error.code() }

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		let trimmed = text.trim();
		if trimmed.is_empty() {
			return Err(TtsError::EmptyText);
		}

		let url = self.build_url(trimmed);
		let response = self
			.http
			.get(url)
			.header(USER_AGENT, Self::BROWSER_USER_AGENT)
			.header(REFERER, Self::REFERER_URL)
			.send()
			.await?;

		if !response.status().is_success() {
			return Err(TtsError::from_status(response.status()));
		}

		if response
			.headers()
			.get(CONTENT_TYPE)
			.and_then(|val| val.to_str().ok())
			.is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/html"))
		{
			return Err(TtsError::RateLimited);
		}

		let bytes = Self::read_bounded(response, Audio::MAX_CLIP_BYTES).await?;
		if bytes.is_empty() {
			return Err(TtsError::Decode("provider returned empty audio payload".to_owned()));
		}

		Audio::mpeg(bytes)
	}
}

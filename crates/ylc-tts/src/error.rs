use reqwest::StatusCode;
use thiserror::Error;

/// Failures produced by text-to-speech providers, decorators, and audio storage.
#[derive(Debug, Error)]
pub enum TtsError {
	/// Input text was empty after normalization or trimming.
	#[error("text-to-speech input text is empty")]
	EmptyText,
	/// Upstream provider rejected the request due to rate limiting.
	#[error("text-to-speech provider rate-limited the request")]
	RateLimited,
	/// Upstream provider rejected credentials or the API key format was invalid.
	#[error("text-to-speech provider rejected authorization")]
	Unauthorized,
	/// HTTP transport failed. Request URLs are stripped to avoid leaking secrets or text.
	#[error("text-to-speech network request failed: {0}")]
	Network(reqwest::Error),
	/// Synthesized or assembled audio exceeded the per-clip byte limit.
	#[error("text-to-speech audio clip exceeds {limit} bytes")]
	ClipTooLarge {
		/// Maximum allowed bytes for a single clip.
		limit: usize,
	},
	/// Audio store could not fit a clip within its total memory budget.
	#[error("text-to-speech audio store exceeded its {budget}-byte budget")]
	BudgetExceeded {
		/// Configured store budget in bytes.
		budget: usize,
	},
	/// Upstream provider returned a non-success status or is unavailable.
	#[error("text-to-speech provider is unavailable (HTTP {status})")]
	ProviderUnavailable {
		/// HTTP status code reported by the provider, or `0` if unavailable locally.
		status: u16,
	},
	/// Provider request or synthesis operation timed out.
	#[error("text-to-speech request timed out")]
	Timeout,
	/// Response payload could not be parsed or decoded as audio.
	#[error("failed to decode text-to-speech response: {0}")]
	Decode(String),
}

impl TtsError {
	/// Returns a stable, machine-readable error code for UI and diagnostics.
	#[must_use]
	pub const fn code(&self) -> &'static str {
		match self {
			Self::EmptyText => "tts.empty_text",
			Self::RateLimited => "tts.rate_limited",
			Self::Unauthorized => "tts.unauthorized",
			Self::Network(_) => "tts.network",
			Self::ClipTooLarge { .. } => "tts.clip_too_large",
			Self::BudgetExceeded { .. } => "tts.budget_exceeded",
			Self::ProviderUnavailable { .. } => "tts.provider_unavailable",
			Self::Timeout => "tts.timeout",
			Self::Decode(_) => "tts.decode",
		}
	}

	/// Maps a non-success HTTP status code into a categorized TTS error.
	#[must_use]
	pub const fn from_status(status: StatusCode) -> Self {
		match status {
			StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Self::Unauthorized,
			StatusCode::TOO_MANY_REQUESTS => Self::RateLimited,
			_ => Self::ProviderUnavailable { status: status.as_u16() },
		}
	}
}

impl From<reqwest::Error> for TtsError {
	fn from(error: reqwest::Error) -> Self {
		if error.is_timeout() {
			return Self::Timeout;
		}
		Self::Network(error.without_url())
	}
}

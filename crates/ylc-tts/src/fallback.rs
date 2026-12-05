use std::{error::Error, fmt};

use crate::{Audio, TtsProvider};

/// Error returned when [`Fallback`] fails to synthesize speech.
#[derive(Debug)]
pub enum FallbackError<PE, SE> {
	/// Primary provider failed and no secondary provider was configured.
	PrimaryOnly(PE),
	/// Both primary and secondary providers failed.
	BothFailed {
		/// Error returned by the primary provider.
		primary:   PE,
		/// Error returned by the secondary provider.
		secondary: SE,
	},
}

impl<PE: fmt::Display, SE: fmt::Display> fmt::Display for FallbackError<PE, SE> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::PrimaryOnly(primary) => write!(f, "primary TTS provider failed: {primary}"),
			Self::BothFailed { primary, secondary } => {
				write!(f, "primary TTS provider failed ({primary}); fallback failed ({secondary})")
			}
		}
	}
}

impl<PE: Error + 'static, SE: Error + 'static> Error for FallbackError<PE, SE> {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::PrimaryOnly(primary) => Some(primary),
			Self::BothFailed { secondary, .. } => Some(secondary),
		}
	}
}

/// Provider decorator that falls back from a primary provider to an optional secondary provider.
#[derive(Clone, Debug)]
pub struct Fallback<P, S> {
	primary:   P,
	secondary: Option<S>,
}

impl<P: TtsProvider, S: TtsProvider> Fallback<P, S> {
	/// Creates a fallback chain using `primary` and an optional `secondary` provider.
	#[must_use]
	pub const fn new(primary: P, secondary: Option<S>) -> Self { Self { primary, secondary } }

	/// Returns a reference to the primary provider.
	#[must_use]
	pub const fn primary(&self) -> &P { &self.primary }

	/// Returns a reference to the optional secondary provider.
	#[must_use]
	pub const fn secondary(&self) -> Option<&S> { self.secondary.as_ref() }
}

impl<P: TtsProvider, S: TtsProvider> TtsProvider for Fallback<P, S> {
	type Error = FallbackError<P::Error, S::Error>;

	fn max_chars(&self) -> usize {
		match &self.secondary {
			Some(secondary) => self.primary.max_chars().min(secondary.max_chars()),
			None => self.primary.max_chars(),
		}
	}

	fn error_code(&self, error: &Self::Error) -> &'static str {
		match error {
			FallbackError::PrimaryOnly(primary) => self.primary.error_code(primary),
			FallbackError::BothFailed { primary, secondary } => self
				.secondary
				.as_ref()
				.map_or_else(|| self.primary.error_code(primary), |s| s.error_code(secondary)),
		}
	}

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		match self.primary.synthesize(text).await {
			Ok(audio) => Ok(audio),
			Err(primary_err) => {
				let Some(secondary) = &self.secondary else {
					return Err(FallbackError::PrimaryOnly(primary_err));
				};
				tracing::warn!(
					error = %primary_err,
					error_code = self.primary.error_code(&primary_err),
					"primary TTS provider failed; falling back to secondary"
				);
				secondary.synthesize(text).await.map_err(|secondary_err| FallbackError::BothFailed {
					primary:   primary_err,
					secondary: secondary_err,
				})
			}
		}
	}
}

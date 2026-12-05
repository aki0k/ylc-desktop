use std::{future::Future, sync::Arc};

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::TtsError;

/// Spoken language for text-to-speech synthesis, independent of UI language.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsLang {
	/// Vietnamese (`vi-VN`).
	#[default]
	Vi,
	/// English (`en-US`).
	En,
}

impl TtsLang {
	/// Returns the BCP-47 language tag used by Google Cloud Text-to-Speech.
	#[must_use]
	pub const fn bcp47(self) -> &'static str {
		match self {
			Self::Vi => "vi-VN",
			Self::En => "en-US",
		}
	}

	/// Returns the short language code used by Google Translate TTS.
	#[must_use]
	pub const fn translate_code(self) -> &'static str {
		match self {
			Self::Vi => "vi",
			Self::En => "en",
		}
	}
}

/// Encoded audio payload returned by a [`TtsProvider`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Audio {
	bytes: Bytes,
	mime:  &'static str,
}

impl Audio {
	/// Maximum permitted size for a single audio clip (1 MiB).
	pub const MAX_CLIP_BYTES: usize = 1024 * 1024;
	/// Canonical MIME type for MPEG Layer-3 audio clips.
	pub const MPEG_MIME: &'static str = "audio/mpeg";

	/// Creates an audio payload after enforcing [`Self::MAX_CLIP_BYTES`].
	///
	/// # Errors
	///
	/// Returns [`TtsError::ClipTooLarge`] if `bytes` exceeds [`Self::MAX_CLIP_BYTES`].
	pub fn new(bytes: Bytes, mime: &'static str) -> Result<Self, TtsError> {
		if bytes.len() > Self::MAX_CLIP_BYTES {
			return Err(TtsError::ClipTooLarge { limit: Self::MAX_CLIP_BYTES });
		}
		Ok(Self { bytes, mime })
	}

	/// Creates an `audio/mpeg` clip after enforcing [`Self::MAX_CLIP_BYTES`].
	///
	/// # Errors
	///
	/// Returns [`TtsError::ClipTooLarge`] if `bytes` exceeds [`Self::MAX_CLIP_BYTES`].
	pub fn mpeg(bytes: impl Into<Bytes>) -> Result<Self, TtsError> {
		Self::new(bytes.into(), Self::MPEG_MIME)
	}

	/// Returns the byte length of the encoded audio payload.
	#[must_use]
	pub const fn len(&self) -> usize { self.bytes.len() }

	/// Returns `true` if the payload contains no bytes.
	#[must_use]
	pub const fn is_empty(&self) -> bool { self.bytes.is_empty() }

	/// Returns a reference to the underlying refcounted bytes.
	#[must_use]
	pub const fn bytes(&self) -> &Bytes { &self.bytes }

	/// Consumes the clip and returns its underlying bytes.
	#[must_use]
	pub fn into_bytes(self) -> Bytes { self.bytes }

	/// Returns the static MIME type for this audio payload.
	#[must_use]
	pub const fn mime(&self) -> &'static str { self.mime }
}

/// Asynchronous text-to-speech synthesis backend.
pub trait TtsProvider: Send + Sync + 'static {
	/// Error returned when synthesis fails.
	type Error: std::error::Error + Send + Sync + 'static;

	/// Maximum characters accepted in a single synthesis request.
	fn max_chars(&self) -> usize;

	/// Synthesizes spoken audio for `text`.
	fn synthesize(&self, text: &str) -> impl Future<Output = Result<Audio, Self::Error>> + Send;

	/// Returns a stable machine-readable error code for a provider failure.
	fn error_code(&self, _error: &Self::Error) -> &'static str { "tts.provider_unavailable" }
}

impl<P: TtsProvider> TtsProvider for Arc<P> {
	type Error = P::Error;

	fn max_chars(&self) -> usize { (**self).max_chars() }

	fn synthesize(&self, text: &str) -> impl Future<Output = Result<Audio, Self::Error>> + Send {
		(**self).synthesize(text)
	}

	fn error_code(&self, error: &Self::Error) -> &'static str { (**self).error_code(error) }
}

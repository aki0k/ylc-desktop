use std::{error::Error, fmt};

use bytes::BytesMut;

use crate::{Audio, TtsError, TtsProvider};

/// Splits text into boundary-aware chunks that each fit within a character limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextChunker {
	max_chars: usize,
}

impl TextChunker {
	/// Creates a chunker enforcing `max_chars` Unicode characters per chunk.
	#[must_use]
	pub const fn new(max_chars: usize) -> Self { Self { max_chars } }

	/// Returns the configured character limit per chunk.
	#[must_use]
	pub const fn max_chars(self) -> usize { self.max_chars }

	/// Splits `text` at sentence, clause, word, or character boundaries so every chunk
	/// contains at most `self.max_chars` characters.
	#[must_use]
	pub fn split(self, text: &str) -> Vec<String> {
		let limit = self.max_chars.max(1);
		let mut remaining = text.trim();
		let mut chunks = Vec::new();

		while !remaining.is_empty() {
			let Some((limit_byte, _)) = remaining.char_indices().nth(limit) else {
				chunks.push(remaining.to_owned());
				break;
			};

			let split_at = Self::choose_split(remaining, limit_byte);
			let head = remaining[..split_at].trim();
			if !head.is_empty() {
				chunks.push(head.to_owned());
			}
			remaining = remaining[split_at..].trim_start();
		}

		chunks
	}

	fn choose_split(remaining: &str, limit_byte: usize) -> usize {
		let window = &remaining[..limit_byte];

		if let Some(idx) = Self::last_punctuation_boundary(remaining, window, &['.', '!', '?', '…']) {
			return idx;
		}
		if let Some(idx) = Self::last_punctuation_boundary(remaining, window, &[',', ';', ':']) {
			return idx;
		}
		if remaining[limit_byte..].starts_with(char::is_whitespace) && !window.trim().is_empty() {
			return limit_byte;
		}
		if let Some(idx) = window.rfind(char::is_whitespace)
			&& !window[..idx].trim().is_empty()
		{
			return idx;
		}
		limit_byte
	}

	fn last_punctuation_boundary(remaining: &str, window: &str, marks: &[char]) -> Option<usize> {
		for (idx, ch) in window.char_indices().rev() {
			if marks.contains(&ch) {
				let end = idx + ch.len_utf8();
				let followed_by_space = remaining[end..].starts_with(char::is_whitespace);
				if followed_by_space && !window[..end].trim().is_empty() {
					return Some(end);
				}
			}
		}
		None
	}
}

/// Error returned by [`Chunked`].
#[derive(Debug)]
pub enum ChunkError<E> {
	/// Input text was empty after trimming.
	EmptyText,
	/// Concatenated audio exceeded [`Audio::MAX_CLIP_BYTES`].
	ClipTooLarge {
		/// Maximum allowed bytes for a single clip.
		limit: usize,
	},
	/// Inner provider failed while synthesizing one of the chunks.
	Provider(E),
}

impl<E: fmt::Display> fmt::Display for ChunkError<E> {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::EmptyText => write!(f, "{}", TtsError::EmptyText),
			Self::ClipTooLarge { limit } => write!(f, "{}", TtsError::ClipTooLarge { limit: *limit }),
			Self::Provider(err) => write!(f, "{err}"),
		}
	}
}

impl<E: Error + 'static> Error for ChunkError<E> {
	fn source(&self) -> Option<&(dyn Error + 'static)> {
		match self {
			Self::Provider(err) => Some(err),
			Self::EmptyText | Self::ClipTooLarge { .. } => None,
		}
	}
}

/// Provider decorator that splits long utterances to fit the inner provider's character limit
/// and concatenates the resulting MPEG audio frames.
#[derive(Clone, Debug)]
pub struct Chunked<P> {
	inner: P,
}

impl<P: TtsProvider> Chunked<P> {
	/// Wraps `inner` with boundary-aware chunking and MPEG frame concatenation.
	#[must_use]
	pub const fn new(inner: P) -> Self { Self { inner } }

	/// Returns a reference to the wrapped provider.
	#[must_use]
	pub const fn inner(&self) -> &P { &self.inner }

	/// Concatenates ordered MPEG audio clips, stripping `ID3v2` headers from secondary chunks
	/// and enforcing [`Audio::MAX_CLIP_BYTES`].
	///
	/// # Errors
	///
	/// Returns [`TtsError::ClipTooLarge`] if the combined payload exceeds [`Audio::MAX_CLIP_BYTES`].
	pub fn concat_mpeg(clips: &[Audio]) -> Result<Audio, TtsError> {
		let mut out = BytesMut::new();
		for (index, clip) in clips.iter().enumerate() {
			let raw = clip.bytes().as_ref();
			let slice = if index == 0 { raw } else { Self::strip_id3v2(raw) };
			if slice.len() > Audio::MAX_CLIP_BYTES.saturating_sub(out.len()) {
				return Err(TtsError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES });
			}
			out.extend_from_slice(slice);
		}
		Audio::mpeg(out.freeze())
	}

	fn strip_id3v2(bytes: &[u8]) -> &[u8] {
		if bytes.len() < 10 || &bytes[..3] != b"ID3" {
			return bytes;
		}
		let size_bytes = &bytes[6..10];
		if size_bytes.iter().any(|&b| b & 0x80 != 0) {
			return bytes;
		}
		let tag_len = ((usize::from(size_bytes[0]) & 0x7f) << 21)
			| ((usize::from(size_bytes[1]) & 0x7f) << 14)
			| ((usize::from(size_bytes[2]) & 0x7f) << 7)
			| (usize::from(size_bytes[3]) & 0x7f);
		let footer_len = if bytes[5] & 0x10 != 0 { 10 } else { 0 };
		let total = 10usize.saturating_add(tag_len).saturating_add(footer_len);
		if total <= bytes.len() { &bytes[total..] } else { bytes }
	}
}

impl<P: TtsProvider> TtsProvider for Chunked<P> {
	type Error = ChunkError<P::Error>;

	fn max_chars(&self) -> usize { usize::MAX }

	fn error_code(&self, error: &Self::Error) -> &'static str {
		match error {
			ChunkError::EmptyText => TtsError::EmptyText.code(),
			ChunkError::ClipTooLarge { limit } => TtsError::ClipTooLarge { limit: *limit }.code(),
			ChunkError::Provider(err) => self.inner.error_code(err),
		}
	}

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		let chunks = TextChunker::new(self.inner.max_chars()).split(text);
		if chunks.is_empty() {
			return Err(ChunkError::EmptyText);
		}
		if chunks.len() == 1 {
			return self.inner.synthesize(&chunks[0]).await.map_err(ChunkError::Provider);
		}

		let mut out = BytesMut::new();
		for (index, chunk) in chunks.iter().enumerate() {
			let clip = self.inner.synthesize(chunk).await.map_err(ChunkError::Provider)?;
			let raw = clip.bytes().as_ref();
			let slice = if index == 0 { raw } else { Self::strip_id3v2(raw) };
			if slice.len() > Audio::MAX_CLIP_BYTES.saturating_sub(out.len()) {
				return Err(ChunkError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES });
			}
			out.extend_from_slice(slice);
		}
		Audio::mpeg(out.freeze()).map_err(|_| ChunkError::ClipTooLarge { limit: Audio::MAX_CLIP_BYTES })
	}
}

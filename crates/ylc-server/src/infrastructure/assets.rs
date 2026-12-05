use std::{fmt::Write as _, marker::PhantomData};

use rust_embed::RustEmbed;

use crate::application::{AssetStore, EmbeddedAsset};

/// Production web UI assets compiled into the binary from the Vite output (`web/dist/`).
#[derive(RustEmbed)]
#[folder = "../../web/dist"]
pub struct WebAssets;

/// [`AssetStore`] adapter serving any [`RustEmbed`] bundle with strong `ETag` headers and MIME detection.
#[derive(Debug)]
pub struct RustEmbedStore<A: RustEmbed> {
	_marker: PhantomData<fn() -> A>,
}

impl<A: RustEmbed> Clone for RustEmbedStore<A> {
	fn clone(&self) -> Self { Self::new() }
}

impl<A: RustEmbed> Default for RustEmbedStore<A> {
	fn default() -> Self { Self::new() }
}

impl<A: RustEmbed> RustEmbedStore<A> {
	/// Creates a new store backed by embedded asset bundle `A`.
	#[must_use]
	pub const fn new() -> Self { Self { _marker: PhantomData } }

	/// Computes a quoted lowercase hex strong `ETag` from a SHA-256 digest.
	#[must_use]
	pub fn format_etag(hash: &[u8; 32]) -> String {
		let mut out = String::with_capacity(66);
		out.push('"');
		for byte in hash {
			let _ = write!(out, "{byte:02x}");
		}
		out.push('"');
		out
	}

	fn sanitize_path(raw: &str) -> Option<&str> {
		let trimmed = raw.trim_start_matches('/');
		if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
			return None;
		}
		Some(trimmed)
	}
}

impl<A> AssetStore for RustEmbedStore<A>
where
	A: RustEmbed + Send + Sync + 'static,
{
	fn get(&self, path: &str) -> Option<EmbeddedAsset> {
		let clean = Self::sanitize_path(path)?;
		let file = A::get(clean)?;
		let content_type =
			mime_guess::from_path(clean).first_or_octet_stream().essence_str().to_owned();
		let etag = Self::format_etag(&file.metadata.sha256_hash());
		Some(EmbeddedAsset { data: file.data, content_type, etag })
	}
}

use std::{collections::{HashMap, VecDeque}, sync::Mutex};

use crate::{Audio, TtsProvider};

struct CacheEntry {
	audio: Audio,
	seq:   u64,
}

struct LruCache {
	entries:        HashMap<u64, CacheEntry>,
	order:          VecDeque<(u64, u64)>,
	next_seq:       u64,
	total_bytes:    usize,
	max_entries:    usize,
	max_bytes:      usize,
	max_clip_bytes: usize,
}

impl LruCache {
	fn new(max_entries: usize, max_bytes: usize, max_clip_bytes: usize) -> Self {
		Self {
			entries: HashMap::new(),
			order: VecDeque::new(),
			next_seq: 0,
			total_bytes: 0,
			max_entries,
			max_bytes,
			max_clip_bytes: max_clip_bytes.min(Audio::MAX_CLIP_BYTES),
		}
	}

	fn get(&mut self, key: u64) -> Option<Audio> {
		let entry = self.entries.get_mut(&key)?;
		self.next_seq = self.next_seq.wrapping_add(1);
		entry.seq = self.next_seq;
		self.order.push_back((key, entry.seq));
		let audio = entry.audio.clone();
		self.compact_if_needed();
		Some(audio)
	}

	fn insert(&mut self, key: u64, audio: Audio) {
		let clip_len = audio.len();
		if self.max_entries == 0 || clip_len > self.max_clip_bytes || clip_len > self.max_bytes {
			return;
		}

		if let Some(previous) = self.entries.remove(&key) {
			self.total_bytes = self.total_bytes.saturating_sub(previous.audio.len());
		}

		while self.entries.len() >= self.max_entries
			|| self.total_bytes.saturating_add(clip_len) > self.max_bytes
		{
			if !self.evict_oldest() {
				break;
			}
		}

		if self.entries.len() >= self.max_entries
			|| self.total_bytes.saturating_add(clip_len) > self.max_bytes
		{
			return;
		}

		self.next_seq = self.next_seq.wrapping_add(1);
		let seq = self.next_seq;
		self.total_bytes = self.total_bytes.saturating_add(clip_len);
		self.entries.insert(key, CacheEntry { audio, seq });
		self.order.push_back((key, seq));
		self.compact_if_needed();
	}

	fn evict_oldest(&mut self) -> bool {
		while let Some((key, seq)) = self.order.pop_front() {
			let is_live = self.entries.get(&key).is_some_and(|entry| entry.seq == seq);
			if is_live && let Some(removed) = self.entries.remove(&key) {
				self.total_bytes = self.total_bytes.saturating_sub(removed.audio.len());
				return true;
			}
		}
		false
	}

	fn compact_if_needed(&mut self) {
		if self.order.len() > self.entries.len().saturating_mul(4).saturating_add(32) {
			let entries = &self.entries;
			self.order.retain(|(key, seq)| entries.get(key).is_some_and(|entry| entry.seq == *seq));
		}
	}

	fn clear(&mut self) {
		self.entries.clear();
		self.order.clear();
		self.total_bytes = 0;
	}
}

/// Provider decorator that caches synthesized clips in a bounded in-memory LRU map.
pub struct Cached<P> {
	inner: P,
	lru:   Mutex<LruCache>,
}

impl<P: TtsProvider> Cached<P> {
	/// Default total byte budget across all cached clips (4 MiB).
	pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;
	/// Default maximum number of cached clips.
	pub const DEFAULT_MAX_ENTRIES: usize = 64;

	/// Wraps `inner` with default entry and byte bounds.
	#[must_use]
	pub fn new(inner: P) -> Self {
		Self::with_limits(inner, Self::DEFAULT_MAX_ENTRIES, Self::DEFAULT_MAX_BYTES)
	}

	/// Wraps `inner` with explicit entry-count and total-byte caps.
	#[must_use]
	pub fn with_limits(inner: P, max_entries: usize, max_bytes: usize) -> Self {
		Self { inner, lru: Mutex::new(LruCache::new(max_entries, max_bytes, Audio::MAX_CLIP_BYTES)) }
	}

	/// Sets the maximum individual clip size eligible for caching, clamped to [`Audio::MAX_CLIP_BYTES`].
	#[must_use]
	pub fn with_max_clip_bytes(self, max_clip_bytes: usize) -> Self {
		let mut guard = self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.max_clip_bytes = max_clip_bytes.min(Audio::MAX_CLIP_BYTES);
		drop(guard);
		self
	}

	/// Returns a reference to the wrapped provider.
	#[must_use]
	pub const fn inner(&self) -> &P { &self.inner }

	/// Returns the number of currently cached clips.
	#[must_use]
	pub fn len(&self) -> usize {
		self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entries.len()
	}

	/// Returns `true` when no clips are cached.
	#[must_use]
	pub fn is_empty(&self) -> bool { self.len() == 0 }

	/// Returns the total byte count currently stored in the cache.
	#[must_use]
	pub fn total_bytes(&self) -> usize {
		self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner).total_bytes
	}

	/// Removes all cached clips and resets memory usage to zero.
	pub fn clear(&self) {
		self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
	}

	fn hash_text(text: &str) -> u64 {
		// Deterministic 64-bit FNV-1a hash.
		let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
		for byte in text.as_bytes() {
			hash ^= u64::from(*byte);
			hash = hash.wrapping_mul(0x0100_0000_01b3);
		}
		hash
	}
}

impl<P: TtsProvider> TtsProvider for Cached<P> {
	type Error = P::Error;

	fn max_chars(&self) -> usize { self.inner.max_chars() }

	fn error_code(&self, error: &Self::Error) -> &'static str { self.inner.error_code(error) }

	async fn synthesize(&self, text: &str) -> Result<Audio, Self::Error> {
		let key = Self::hash_text(text);
		if let Some(hit) = self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(key) {
			return Ok(hit);
		}

		let audio = self.inner.synthesize(text).await?;
		self.lru.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key, audio.clone());
		Ok(audio)
	}
}

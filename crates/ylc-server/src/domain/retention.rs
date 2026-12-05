use std::time::Duration;

use ylc_core::ChatEvent;

/// Hard memory, age, paging, and bounds limits enforced by the replay hub.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetentionLimits {
	/// Maximum capture age kept in the replay ring before eviction.
	pub max_age:                  Duration,
	/// Maximum number of retained entries in the replay ring.
	pub max_entries:              usize,
	/// Maximum total serialized envelope payload bytes across the replay ring.
	pub max_bytes:                usize,
	/// Maximum serialized bytes allowed for a single event envelope.
	pub max_event_bytes:          usize,
	/// Maximum newest entries sent in the initial overlay SSE snapshot.
	pub overlay_snapshot_entries: usize,
	/// Maximum entries returned in a single `/api/history` page.
	pub history_page_entries:     usize,
	/// Maximum serialized payload bytes returned in a single `/api/history` page.
	pub history_page_bytes:       usize,
	/// Maximum five-second density buckets returned by `/api/history/bounds`.
	pub density_buckets:          usize,
	/// Width of each density histogram bucket in milliseconds.
	pub density_bucket_ms:        i64,
	/// Maximum recent paid or membership highlight markers returned by `/api/history/bounds`.
	pub highlight_markers:        usize,
}

impl RetentionLimits {
	/// Default maximum histogram bucket count (`120` buckets = `10` minutes at `5s`).
	pub const DEFAULT_DENSITY_BUCKETS: usize = 120;
	/// Default density bucket width (`5,000` milliseconds).
	pub const DEFAULT_DENSITY_BUCKET_MS: i64 = 5_000;
	/// Default recent highlight marker cap (`50` markers).
	pub const DEFAULT_HIGHLIGHT_MARKERS: usize = 50;
	/// Default history page payload byte cap (`512 KiB`).
	pub const DEFAULT_HISTORY_PAGE_BYTES: usize = 512 * 1024;
	/// Default history page entry cap (`200` entries).
	pub const DEFAULT_HISTORY_PAGE_ENTRIES: usize = 200;
	/// Default replay retention window (`10` minutes).
	pub const DEFAULT_MAX_AGE: Duration = Duration::from_mins(10);
	/// Default replay payload byte limit (`16 MiB`).
	pub const DEFAULT_MAX_BYTES: usize = 16 * 1024 * 1024;
	/// Default replay entry limit (`20,000` entries).
	pub const DEFAULT_MAX_ENTRIES: usize = 20_000;
	/// Default single-event serialized byte limit (`16 KiB`).
	pub const DEFAULT_MAX_EVENT_BYTES: usize = ChatEvent::MAX_ENCODED_BYTES;
	/// Default initial overlay snapshot cap (`200` entries).
	pub const DEFAULT_OVERLAY_SNAPSHOT_ENTRIES: usize = 200;

	/// Verifies that every limit is strictly positive and internally consistent.
	///
	/// # Errors
	///
	/// Returns a static diagnostic string describing the first invalid limit.
	pub const fn validate(&self) -> Result<(), &'static str> {
		if self.max_age.is_zero() {
			return Err("max_age must be positive");
		}
		if self.max_entries == 0 {
			return Err("max_entries must be positive");
		}
		if self.max_bytes == 0 {
			return Err("max_bytes must be positive");
		}
		if self.max_event_bytes == 0 {
			return Err("max_event_bytes must be positive");
		}
		if self.overlay_snapshot_entries == 0 {
			return Err("overlay_snapshot_entries must be positive");
		}
		if self.history_page_entries == 0 {
			return Err("history_page_entries must be positive");
		}
		if self.history_page_bytes == 0 {
			return Err("history_page_bytes must be positive");
		}
		if self.density_buckets == 0 {
			return Err("density_buckets must be positive");
		}
		if self.density_bucket_ms <= 0 {
			return Err("density_bucket_ms must be positive");
		}
		if self.highlight_markers == 0 {
			return Err("highlight_markers must be positive");
		}
		Ok(())
	}
}

impl Default for RetentionLimits {
	fn default() -> Self {
		Self {
			max_age:                  Self::DEFAULT_MAX_AGE,
			max_entries:              Self::DEFAULT_MAX_ENTRIES,
			max_bytes:                Self::DEFAULT_MAX_BYTES,
			max_event_bytes:          Self::DEFAULT_MAX_EVENT_BYTES,
			overlay_snapshot_entries: Self::DEFAULT_OVERLAY_SNAPSHOT_ENTRIES,
			history_page_entries:     Self::DEFAULT_HISTORY_PAGE_ENTRIES,
			history_page_bytes:       Self::DEFAULT_HISTORY_PAGE_BYTES,
			density_buckets:          Self::DEFAULT_DENSITY_BUCKETS,
			density_bucket_ms:        Self::DEFAULT_DENSITY_BUCKET_MS,
			highlight_markers:        Self::DEFAULT_HIGHLIGHT_MARKERS,
		}
	}
}

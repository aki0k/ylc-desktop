use std::sync::Arc;

use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use ylc_core::MessageId;

use crate::{application::ChatStore, domain::{ApiError, HistoryBounds, HistoryPage, HistoryQuery, RevealResponse, SessionSnapshot}};

/// RAII guard tying an in-flight history concurrency permit and metric gauge to a response lifetime.
pub struct HistoryPermitGuard<C: ChatStore + ?Sized> {
	store:   Arc<C>,
	_permit: OwnedSemaphorePermit,
}

impl<C: ChatStore + ?Sized> Drop for HistoryPermitGuard<C> {
	fn drop(&mut self) { self.store.adjust_active_history(-1); }
}

/// Bounded history page paired with the concurrency permit that must outlive response streaming.
pub struct HistoryLease<C: ChatStore + ?Sized> {
	page:   HistoryPage,
	permit: HistoryPermitGuard<C>,
}

impl<C: ChatStore + ?Sized> HistoryLease<C> {
	/// Borrows the history page snapshot.
	#[must_use]
	pub const fn page(&self) -> &HistoryPage { &self.page }

	/// Splits the lease into its page data and RAII permit guard so the controller can attach the
	/// permit to the HTTP response body stream.
	#[must_use]
	pub fn into_parts(self) -> (HistoryPage, HistoryPermitGuard<C>) { (self.page, self.permit) }
}

/// Application service for bounded history paging, timeline bounds, state snapshots, and hidden reveal.
pub struct HistoryService<C: ChatStore + ?Sized> {
	store:   Arc<C>,
	permits: Arc<Semaphore>,
}

impl<C: ChatStore + ?Sized> Clone for HistoryService<C> {
	fn clone(&self) -> Self {
		Self { store: Arc::clone(&self.store), permits: Arc::clone(&self.permits) }
	}
}

impl<C: ChatStore + ?Sized> HistoryService<C> {
	/// Creates a new history service enforcing at most `max_inflight` concurrent history responses
	/// (clamped to `1..=Semaphore::MAX_PERMITS`).
	#[must_use]
	pub fn new(store: Arc<C>, max_inflight: usize) -> Self {
		let permits = max_inflight.clamp(1, Semaphore::MAX_PERMITS);
		Self { store, permits: Arc::new(Semaphore::new(permits)) }
	}

	/// Acquires a bounded history response permit and fetches one page of retained chat history.
	///
	/// # Errors
	///
	/// Returns `503 Service Unavailable` (`server.busy`) when all permits are occupied, or propagates
	/// query/cursor validation errors from the underlying [`ChatStore`].
	pub fn acquire_history(&self, query: &HistoryQuery) -> Result<HistoryLease<C>, ApiError> {
		let permit = self
			.permits
			.clone()
			.try_acquire_owned()
			.map_err(|_| ApiError::busy("server.busy", json!({ "resource": "history" })))?;
		self.store.adjust_active_history(1);
		let guard = HistoryPermitGuard { store: Arc::clone(&self.store), _permit: permit };
		let page = self.store.history(query)?;
		Ok(HistoryLease { page, permit: guard })
	}

	/// Returns current replay window bounds, five-second density buckets, and highlight markers.
	#[must_use]
	pub fn bounds(&self) -> HistoryBounds { self.store.bounds() }

	/// Reveals the original plain text of a retained hidden message by identifier.
	///
	/// # Errors
	///
	/// Returns `404 Not Found` when the message is no longer retained or has no hidden text.
	pub fn reveal(&self, id: &MessageId) -> Result<RevealResponse, ApiError> { self.store.reveal(id) }

	/// Returns the current application-scoped session snapshot and hub metrics.
	#[must_use]
	pub fn state(&self) -> SessionSnapshot { self.store.snapshot() }
}

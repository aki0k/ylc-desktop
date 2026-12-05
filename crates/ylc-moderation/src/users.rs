//! Explicit and per-session auto-blocked channel tracking.

use std::{collections::{HashMap, HashSet, VecDeque}, sync::{PoisonError, RwLock}};

use ylc_core::{Author, ChannelId};

use crate::{normalize::NormalizedText, verdict::{CommentFilter, Findings}};

#[derive(Clone, Copy, Debug, Default)]
struct SessionEntry {
	hidden_sensitive_count: u32,
	auto_blocked:           bool,
}

#[derive(Debug, Default)]
struct BlockedUsersState {
	explicit:        HashSet<ChannelId>,
	session_entries: HashMap<ChannelId, SessionEntry>,
	session_order:   VecDeque<ChannelId>,
}

/// Thread-safe registry of explicitly blocked channels and bounded per-session auto-blocks.
#[derive(Debug, Default)]
pub struct BlockedUsers {
	state: RwLock<BlockedUsersState>,
}

impl BlockedUsers {
	/// Maximum number of per-session user counters/auto-block entries retained before evicting oldest.
	pub const MAX_SESSION_USERS: usize = 4_096;

	/// Creates a registry seeded with explicitly blocked channel identifiers.
	#[must_use]
	pub fn new(explicit: impl IntoIterator<Item = ChannelId>) -> Self {
		let state = BlockedUsersState {
			explicit:        explicit.into_iter().collect(),
			session_entries: HashMap::new(),
			session_order:   VecDeque::new(),
		};
		Self { state: RwLock::new(state) }
	}

	/// Adds a channel to the persistent explicit block list.
	///
	/// Returns `true` if the channel was newly inserted.
	pub fn block(&self, channel_id: ChannelId) -> bool {
		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		guard.explicit.insert(channel_id)
	}

	/// Removes a channel from both the explicit block list and any session auto-block state.
	///
	/// Returns `true` if the channel had been blocked.
	pub fn unblock(&self, channel_id: &ChannelId) -> bool {
		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		let was_explicit = guard.explicit.remove(channel_id);
		guard.session_order.retain(|id| id != channel_id);
		let was_auto = guard.session_entries.remove(channel_id).is_some_and(|entry| entry.auto_blocked);
		was_explicit || was_auto
	}

	/// Replaces the persistent explicit block list while keeping current session counters.
	pub fn replace_explicit(&self, explicit: impl IntoIterator<Item = ChannelId>) {
		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		guard.explicit = explicit.into_iter().collect();
	}

	/// Returns all explicitly blocked channels sorted lexicographically by channel ID.
	#[must_use]
	pub fn explicit_blocked(&self) -> Vec<ChannelId> {
		let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
		let mut ids: Vec<ChannelId> = guard.explicit.iter().cloned().collect();
		ids.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
		ids
	}

	/// Returns channels automatically blocked in the current session.
	#[must_use]
	pub fn auto_blocked(&self) -> Vec<ChannelId> {
		let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
		let mut ids: Vec<_> = guard
			.session_entries
			.iter()
			.filter(|(_, entry)| entry.auto_blocked)
			.map(|(id, _)| id.clone())
			.collect();
		ids.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
		ids
	}

	/// Returns `true` if `channel_id` is either explicitly blocked or session auto-blocked.
	#[must_use]
	pub fn is_blocked(&self, channel_id: &ChannelId) -> bool {
		let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
		guard.explicit.contains(channel_id)
			|| guard.session_entries.get(channel_id).is_some_and(|entry| entry.auto_blocked)
	}

	/// Returns `true` if `channel_id` was automatically blocked during the current session.
	#[must_use]
	pub fn is_auto_blocked(&self, channel_id: &ChannelId) -> bool {
		let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
		guard.session_entries.get(channel_id).is_some_and(|entry| entry.auto_blocked)
	}

	/// Records a hidden sensitive-topic comment for `channel_id`.
	///
	/// When the count reaches `threshold` (with `threshold > 0`), the channel is marked
	/// auto-blocked for the remainder of the session and this method returns `true`.
	/// Oldest session entries are evicted once [`Self::MAX_SESSION_USERS`] is reached.
	pub fn record_hidden_sensitive(&self, channel_id: &ChannelId, threshold: u32) -> bool {
		self.record_sensitive(channel_id, threshold).0
	}

	pub(crate) fn record_auto_block_transition(
		&self,
		channel_id: &ChannelId,
		threshold: u32,
	) -> bool {
		self.record_sensitive(channel_id, threshold).1
	}

	fn record_sensitive(&self, channel_id: &ChannelId, threshold: u32) -> (bool, bool) {
		if threshold == 0 {
			return (false, false);
		}

		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		if let Some(entry) = guard.session_entries.get_mut(channel_id) {
			let was_blocked = entry.auto_blocked;
			entry.hidden_sensitive_count = entry.hidden_sensitive_count.saturating_add(1);
			if entry.hidden_sensitive_count >= threshold {
				entry.auto_blocked = true;
			}
			return (entry.auto_blocked, !was_blocked && entry.auto_blocked);
		}

		while guard.session_entries.len() >= Self::MAX_SESSION_USERS {
			if let Some(oldest) = guard.session_order.pop_front() {
				guard.session_entries.remove(&oldest);
			} else {
				break;
			}
		}

		let auto_blocked = 1 >= threshold;
		guard.session_order.push_back(channel_id.clone());
		guard
			.session_entries
			.insert(channel_id.clone(), SessionEntry { hidden_sensitive_count: 1, auto_blocked });
		(auto_blocked, auto_blocked)
	}

	/// Returns the number of channels currently tracked in per-session auto-block state.
	#[must_use]
	pub fn session_tracked_count(&self) -> usize {
		let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
		guard.session_entries.len()
	}

	/// Clears all per-session counters and auto-blocks while preserving explicit user blocks.
	pub fn clear_session(&self) {
		let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
		guard.session_entries.clear();
		guard.session_order.clear();
	}
}

impl CommentFilter for BlockedUsers {
	fn check(&self, _text: &NormalizedText, author: &Author, out: &mut Findings) {
		if let Some(channel_id) = &author.channel_id
			&& self.is_blocked(channel_id)
		{
			out.blocked_user = true;
		}
	}
}

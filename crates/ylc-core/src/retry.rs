use std::time::Duration;

/// Strategy for normal polling and recovery after source errors.
pub trait RetryPolicy: Send + 'static {
	/// Returns a delay for this one-based failure attempt, or `None` to stop.
	fn next_delay(&mut self, attempt: u32) -> Option<Duration>;

	/// Selects the healthy polling interval. Defaults to the source-provided delay.
	fn poll_delay(&self, suggested: Duration) -> Duration { suggested }
}

/// Jittered backoff for up to eight consecutive failures, capped at 30 seconds.
#[derive(Default)]
pub struct ExponentialBackoff;

impl RetryPolicy for ExponentialBackoff {
	fn next_delay(&mut self, attempt: u32) -> Option<Duration> {
		if attempt > 8 {
			return None;
		}

		let ceiling_ms = (1_000_u64 << attempt.saturating_sub(1)).min(30_000);
		Some(Duration::from_millis(rand::random_range(ceiling_ms / 2..=ceiling_ms)))
	}
}

/// Uses one interval for successful polling and retries. Defaults to 3 seconds and 8 retries.
pub struct FixedInterval {
	delay:        Duration,
	max_attempts: u32,
}

impl FixedInterval {
	/// Creates a fixed interval with the supplied delay and maximum consecutive retry count.
	#[must_use]
	pub const fn new(delay: Duration, max_attempts: u32) -> Self { Self { delay, max_attempts } }
}

impl Default for FixedInterval {
	fn default() -> Self { Self::new(Duration::from_secs(3), 8) }
}

impl RetryPolicy for FixedInterval {
	fn next_delay(&mut self, attempt: u32) -> Option<Duration> {
		(attempt <= self.max_attempts).then_some(self.delay)
	}

	fn poll_delay(&self, _suggested: Duration) -> Duration { self.delay }
}

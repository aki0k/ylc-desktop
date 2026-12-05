use std::{io, net::{Ipv4Addr, SocketAddr, SocketAddrV4}, time::Duration};

use thiserror::Error;
use tokio::sync::Semaphore;

use crate::domain::RetentionLimits;

/// Runtime configuration for [`crate::OverlayServer`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerConfig {
	/// Local socket address to bind. Defaults to `127.0.0.1:7878` and must be loopback.
	pub bind:                 SocketAddr,
	/// Replay ring retention, paging, and bounds limits.
	pub retention:            RetentionLimits,
	/// Maximum concurrent SSE subscriber connections.
	pub max_sse_clients:      usize,
	/// Maximum concurrent in-flight history page responses.
	pub max_history_inflight: usize,
	/// Deadline for delivering buffered SSE frames to a stalled client before closing it.
	pub sse_write_timeout:    Duration,
}

impl ServerConfig {
	/// Default loopback bind address (`127.0.0.1:7878`).
	pub const DEFAULT_BIND: SocketAddr =
		SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, Self::DEFAULT_PORT));
	/// Default concurrent in-flight history response cap (`4`).
	pub const DEFAULT_MAX_HISTORY_INFLIGHT: usize = 4;
	/// Default concurrent live stream (WebSocket / SSE) subscriber cap (`32`).
	pub const DEFAULT_MAX_SSE_CLIENTS: usize = 32;
	/// Default loopback port (`7878`).
	pub const DEFAULT_PORT: u16 = 7878;
	/// Default write timeout for stalled SSE clients (`10s`).
	pub const DEFAULT_SSE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

	/// Validates all configuration bounds before binding or serving.
	///
	/// # Errors
	///
	/// Returns [`ServerError::InvalidConfig`] when any field violates its safety invariant.
	pub fn validate(&self) -> Result<(), ServerError> {
		if !self.bind.ip().is_loopback() {
			return Err(ServerError::InvalidConfig("bind address must be loopback"));
		}
		if self.max_sse_clients == 0 || self.max_sse_clients > Semaphore::MAX_PERMITS {
			return Err(ServerError::InvalidConfig(
				"max_sse_clients must be between 1 and Semaphore::MAX_PERMITS",
			));
		}
		if self.max_history_inflight == 0 || self.max_history_inflight > Semaphore::MAX_PERMITS {
			return Err(ServerError::InvalidConfig(
				"max_history_inflight must be between 1 and Semaphore::MAX_PERMITS",
			));
		}
		if self.sse_write_timeout.is_zero() {
			return Err(ServerError::InvalidConfig("sse_write_timeout must be positive"));
		}
		self.retention.validate().map_err(ServerError::InvalidConfig)?;
		Ok(())
	}
}

impl Default for ServerConfig {
	fn default() -> Self {
		Self {
			bind:                 Self::DEFAULT_BIND,
			retention:            RetentionLimits::default(),
			max_sse_clients:      Self::DEFAULT_MAX_SSE_CLIENTS,
			max_history_inflight: Self::DEFAULT_MAX_HISTORY_INFLIGHT,
			sse_write_timeout:    Self::DEFAULT_SSE_WRITE_TIMEOUT,
		}
	}
}

/// Errors returned when configuring, binding, or running [`crate::OverlayServer`].
#[derive(Debug, Error)]
pub enum ServerError {
	/// The requested loopback port is already bound by another listener.
	#[error("local port {0} is already in use")]
	PortInUse(u16),
	/// Binding the TCP listener failed for another I/O reason.
	#[error("failed to bind local server listener: {0}")]
	Bind(#[source] io::Error),
	/// Serving HTTP connections terminated with an I/O error.
	#[error("local server exited with an I/O error: {0}")]
	Serve(#[source] io::Error),
	/// Supplied server or retention settings failed validation.
	#[error("invalid server configuration: {0}")]
	InvalidConfig(&'static str),
}

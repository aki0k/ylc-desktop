//! Live chat source for public `YouTube` streams using the web chat protocol.
//! The adapter resolves a target, polls with a continuation, and converts wire
//! data to `ylc_core` events. Session scheduling and downstream delivery belong
//! to the core and its callers.

mod client;
mod convert;
mod error;
mod page;
mod renderer;
mod source;
mod target;
mod wire;

pub use client::InnertubeClient;
pub use error::YouTubeError;
pub use source::{YouTubeSource, YouTubeSourceBuilder};
pub use target::LiveTarget;
pub use wire::ChatResponse;

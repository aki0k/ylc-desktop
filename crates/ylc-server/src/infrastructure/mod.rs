//! Infrastructure adapters implementing application ports: in-memory `ChatHub` and embedded assets.

mod assets;
mod hub;

pub use assets::{RustEmbedStore, WebAssets};
pub use hub::{ChatHub, HubClock, ManualClock, SystemClock};

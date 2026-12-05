//! Optional ONNX Runtime toxicity classification backend behind Cargo feature `moderation-ml`.

mod assets;
mod scorer;

pub use assets::ModelAssets;
pub use scorer::{OrtError, OrtScorer};

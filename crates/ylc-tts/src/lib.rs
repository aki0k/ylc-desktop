//! Super Chat and gift-membership text-to-speech synthesis and playback queuing.
//!
//! Provides speech composition from [`ylc_core::ChatEvent`] items, currency amount
//! verbalization, boundary-aware chunking, Google Translate and Google Cloud TTS
//! providers, fallback and LRU caching decorators, and a bounded session-scoped
//! sequential playback queue.

mod amount;
mod cache;
mod chunk;
mod compose;
mod error;
mod fallback;
mod google_cloud;
mod google_translate;
mod provider;
mod queue;

pub use amount::AmountSpeech;
pub use cache::Cached;
pub use chunk::{ChunkError, Chunked, TextChunker};
pub use compose::{SpeechComposer, TtsProviderChoice, TtsRules, Utterance};
pub use error::TtsError;
pub use fallback::{Fallback, FallbackError};
pub use google_cloud::{ApiKey, CloudVoice, GoogleCloudTts};
pub use google_translate::GoogleTranslateTts;
pub use provider::{Audio, TtsLang, TtsProvider};
pub use queue::{AudioStore, StoredClip, TtsNotification, TtsQueue, TtsQueueConfig, TtsQueueHandle};

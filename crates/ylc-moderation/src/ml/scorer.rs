//! ONNX Runtime toxicity scorer using `ort` (`load-dynamic`) and `tokenizers`.

use std::{path::{Path, PathBuf}, sync::{Mutex, OnceLock}};

use ort::{environment::Environment, session::Session, value::Tensor};
use thiserror::Error;
use tokenizers::{PaddingParams, PostProcessor as _, Tokenizer, TruncationParams};

use crate::{ml::assets::ModelAssets, pipeline::ToxicityScorer};

static ORT_ENV: OnceLock<Environment> = OnceLock::new();
static ORT_INIT_LOCK: Mutex<()> = Mutex::new(());

/// Errors returned while loading ONNX Runtime, initializing the model, or scoring a batch.
#[derive(Debug, Error)]
pub enum OrtError {
	/// One of the required model, tokenizer, or runtime dylib files does not exist.
	#[error("missing ML asset at `{}`", path.display())]
	MissingAsset {
		/// Missing file path.
		path: PathBuf,
	},
	/// Loading the ONNX Runtime dynamic library via `ort::init_from` failed.
	#[error("failed to load ONNX Runtime library from `{}`: {message}", path.display())]
	LoadRuntime {
		/// Dynamic library path that failed to load.
		path:    PathBuf,
		/// Underlying loader error message.
		message: String,
	},
	/// Creating the process-global ONNX Runtime environment failed.
	#[error("failed to initialize ONNX Runtime environment: {0}")]
	InitRuntime(String),
	/// ONNX Runtime session creation or inference returned an error.
	#[error("ONNX Runtime error: {0}")]
	Session(#[from] ort::Error),
	/// Loading or running the Hugging Face tokenizer failed.
	#[error("tokenizer error: {0}")]
	Tokenizer(String),
	/// Model output tensor shape did not match the input batch size.
	#[error("unexpected logits output length: expected {expected}, got {actual}")]
	UnexpectedOutput {
		/// Expected number of logits (one per input sequence).
		expected: usize,
		/// Actual number of elements returned by the model.
		actual:   usize,
	},
	/// Internal synchronization mutex was poisoned.
	#[error("ONNX session lock poisoned")]
	LockPoisoned,
}

/// ONNX Runtime backed toxicity classifier implementing [`ToxicityScorer`].
///
/// Loads the ONNX Runtime dynamic library once per process via `ort::init_from`,
/// returning an [`OrtError`] cleanly when the library or model files are missing.
pub struct OrtScorer {
	session:      Mutex<Session>,
	tokenizer:    Tokenizer,
	max_len:      usize,
	pad_token_id: u32,
}

impl OrtScorer {
	/// Loads the toxicity model and tokenizer using the default 64-token truncation length.
	///
	/// # Errors
	/// Returns [`OrtError`] if any asset is missing, the ONNX Runtime library fails to load,
	/// or tokenizer/session initialization fails.
	pub fn load(assets: &ModelAssets) -> Result<Self, OrtError> {
		Self::load_with_max_len(assets, ModelAssets::MAX_SEQ_LEN)
	}

	/// Loads the toxicity model and tokenizer with a custom maximum sequence length.
	///
	/// # Errors
	/// Returns [`OrtError`] if any asset is missing, the ONNX Runtime library fails to load,
	/// or tokenizer/session initialization fails.
	pub fn load_with_max_len(assets: &ModelAssets, max_len: usize) -> Result<Self, OrtError> {
		let max_len = max_len.max(1);

		// Verify the runtime dylib first so missing-dylib environments degrade cleanly.
		let env = Self::init_environment(&assets.runtime_library_path)?;

		if !assets.model_path.is_file() {
			return Err(OrtError::MissingAsset { path: assets.model_path.clone() });
		}
		if !assets.tokenizer_path.is_file() {
			return Err(OrtError::MissingAsset { path: assets.tokenizer_path.clone() });
		}

		let mut tokenizer = Tokenizer::from_file(&assets.tokenizer_path)
			.map_err(|err| OrtError::Tokenizer(err.to_string()))?;
		let pad_token_id = Self::configure_tokenizer(&mut tokenizer, max_len)?;

		let session = Session::builder(&env)?.commit_from_file(&assets.model_path)?;
		Ok(Self { session: Mutex::new(session), tokenizer, max_len, pad_token_id })
	}

	/// Configures truncation and padding on `tokenizer`, rejecting `max_len` values that do not
	/// exceed the post-processor's special token count so `tokenizers` never underflows.
	///
	/// Resolves the model's padding token ID dynamically (`<pad>` or `[PAD]`) so both `ModernBERT`
	/// (`<pad> = 0`) and `XLM-R`/`ViSoBERT` (`<pad> = 1`) tokenizers pad accurately.
	///
	/// # Errors
	/// Returns [`OrtError::Tokenizer`] if `max_len` is too small for the tokenizer's special tokens
	/// or if applying truncation parameters fails.
	pub fn configure_tokenizer(tokenizer: &mut Tokenizer, max_len: usize) -> Result<u32, OrtError> {
		let special_tokens =
			tokenizer.get_post_processor().map_or(0, |processor| processor.added_tokens(false));
		if max_len <= special_tokens {
			return Err(OrtError::Tokenizer(format!(
				"max_len ({max_len}) must exceed tokenizer special token count ({special_tokens})"
			)));
		}
		let (pad_token, pad_id) = if let Some(id) = tokenizer.token_to_id("<pad>") {
			("<pad>", id)
		} else if let Some(id) = tokenizer.token_to_id("[PAD]") {
			("[PAD]", id)
		} else {
			(ModelAssets::PAD_TOKEN, ModelAssets::PAD_TOKEN_ID)
		};
		tokenizer
			.with_truncation(Some(TruncationParams {
				max_length: max_len,
				..TruncationParams::default()
			}))
			.map_err(|err| OrtError::Tokenizer(err.to_string()))?;
		tokenizer.with_padding(Some(PaddingParams {
			pad_id,
			pad_token: pad_token.to_owned(),
			..PaddingParams::default()
		}));
		Ok(pad_id)
	}

	/// Scores a batch and returns the full per-label sigmoid probabilities for each input text.
	///
	/// Single-logit binary models return 1 value per text; 7-label `Horizon-Labs/multilingual-toxicity-small`
	/// returns `[toxicity, severe_toxicity, obscene, threat, insult, identity_attack, sexual_explicit]`.
	///
	/// # Errors
	/// Returns [`OrtError`] if tokenization, ONNX inference, or output tensor extraction fails.
	pub fn score_batch_labels(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, OrtError> {
		if texts.is_empty() {
			return Ok(Vec::new());
		}

		let encodings = self
			.tokenizer
			.encode_batch(texts.to_vec(), true)
			.map_err(|err| OrtError::Tokenizer(err.to_string()))?;

		let batch = encodings.len();
		let seq = encodings.iter().map(|enc| enc.get_ids().len()).max().unwrap_or(0).max(1);

		let mut input_ids = Vec::with_capacity(batch * seq);
		let mut attention_mask = Vec::with_capacity(batch * seq);

		for encoding in &encodings {
			let ids = encoding.get_ids();
			let mask = encoding.get_attention_mask();
			for idx in 0..seq {
				if idx < ids.len() {
					input_ids.push(i64::from(ids[idx]));
					attention_mask.push(i64::from(mask[idx]));
				} else {
					input_ids.push(i64::from(self.pad_token_id));
					attention_mask.push(0);
				}
			}
		}

		let ids_tensor = Tensor::from_array(([batch, seq], input_ids))?;
		let mask_tensor = Tensor::from_array(([batch, seq], attention_mask))?;

		let mut session = self.session.lock().map_err(|_| OrtError::LockPoisoned)?;
		let outputs = session.run(ort::inputs![
			"input_ids" => ids_tensor,
			"attention_mask" => mask_tensor,
		])?;

		let output = outputs.get("logits").unwrap_or(&outputs[0]);
		let (_shape, logits) = output.try_extract_tensor::<f32>()?;
		if logits.is_empty() || !logits.len().is_multiple_of(batch) {
			return Err(OrtError::UnexpectedOutput { expected: batch, actual: logits.len() });
		}

		let num_labels = logits.len() / batch;
		Ok(
			logits
				.chunks_exact(num_labels)
				.map(|row| row.iter().copied().map(Self::sigmoid).collect())
				.collect(),
		)
	}

	/// Aggregates per-label sigmoid probabilities into a single `[0.0, 1.0]` livestream toxicity score.
	///
	/// Single-logit binary models return their lone probability unchanged.
	///
	/// For 7-label `Horizon-Labs/multilingual-toxicity-small`
	/// (`[toxicity, severe_toxicity, obscene, threat, insult, identity_attack, sexual_explicit]`),
	/// livestream gaming phrases (`"wow triple kill"`, `"headshot"`, `"giết boss"`, `"bắn chết nó đi"`)
	/// spike `threat` (and therefore generic `toxicity`) while leaving `obscene`, `insult`,
	/// `identity_attack`, and `sexual_explicit` near zero (`< 0.14`). Anchoring on those four
	/// non-combat abuse labels — letting `toxicity` reinforce only once `abuse > 0.35`, plus a
	/// high-confidence `severe_toxicity + threat` guard for genuine self-harm / death threats —
	/// eliminates gaming false positives while keeping insults, obscenity, hate speech, and
	/// severe threats accurately caught.
	#[must_use]
	pub fn aggregate_label_scores(labels: &[f32]) -> f32 {
		if labels.len() < 7 {
			return labels.iter().copied().fold(0.0_f32, f32::max).clamp(0.0, 1.0);
		}
		let [tox, sev, obs, thr, ins, idn, sex] =
			[labels[0], labels[1], labels[2], labels[3], labels[4], labels[5], labels[6]];

		let abuse_union = 1.0 - (1.0 - obs) * (1.0 - ins) * (1.0 - idn) * (1.0 - sex);
		let max_non_threat = tox.max(obs).max(ins).max(idn).max(sex);
		let abuse = abuse_union.min(max_non_threat);
		let abuse_weight = ((abuse - 0.38) / 0.17).clamp(0.0, 1.0);
		let reinforced = abuse + abuse_weight * (tox - abuse).max(0.0);
		let severe_threat = if thr >= 0.94 && sev >= 0.22 { thr } else { 0.0 };

		reinforced.max(severe_threat).clamp(0.0, 1.0)
	}

	/// Returns the configured maximum sequence length used for truncation.
	#[must_use]
	pub const fn max_len(&self) -> usize { self.max_len }

	/// Computes `sigmoid(x) = 1 / (1 + exp(-x))` clamped to `[0.0, 1.0]`.
	#[must_use]
	pub fn sigmoid(logit: f32) -> f32 { (1.0_f32 / (1.0_f32 + (-logit).exp())).clamp(0.0, 1.0) }

	fn init_environment(runtime_library_path: &Path) -> Result<Environment, OrtError> {
		if let Some(env) = ORT_ENV.get() {
			return Ok(env.clone());
		}

		let _guard = ORT_INIT_LOCK.lock().map_err(|_| OrtError::LockPoisoned)?;
		if let Some(env) = ORT_ENV.get() {
			return Ok(env.clone());
		}

		if !runtime_library_path.is_file() {
			return Err(OrtError::MissingAsset { path: runtime_library_path.to_path_buf() });
		}

		let builder = ort::init_from(runtime_library_path).map_err(|err| OrtError::LoadRuntime {
			path:    runtime_library_path.to_path_buf(),
			message: err.to_string(),
		})?;
		let env = builder
			.with_name("ylc-moderation")
			.build()
			.map_err(|err| OrtError::InitRuntime(err.to_string()))?;

		let _ = ORT_ENV.set(env.clone());
		Ok(env)
	}
}

impl ToxicityScorer for OrtScorer {
	type Error = OrtError;

	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error> {
		let label_rows = self.score_batch_labels(texts)?;
		Ok(label_rows.iter().map(|row| Self::aggregate_label_scores(row)).collect())
	}
}

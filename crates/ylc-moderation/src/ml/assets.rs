//! Model asset layout and platform ONNX Runtime dynamic library resolution.

use std::path::{Path, PathBuf};

/// Filesystem paths required to initialize [`crate::ml::OrtScorer`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelAssets {
	/// Path to the quantized ONNX model (`model.onnx`).
	pub model_path:           PathBuf,
	/// Path to the Hugging Face tokenizer definition (`tokenizer.json`).
	pub tokenizer_path:       PathBuf,
	/// Path to the platform ONNX Runtime dynamic library (`.dylib`, `.dll`, or `.so`).
	pub runtime_library_path: PathBuf,
}

impl ModelAssets {
	/// Default maximum token length for truncation (64 tokens).
	pub const MAX_SEQ_LEN: usize = 64;
	/// Default Hugging Face model identifier for multilingual toxicity classification (Apache-2.0).
	pub const MODEL_ID: &'static str = "Horizon-Labs/multilingual-toxicity-small";
	/// Default padding token text.
	pub const PAD_TOKEN: &'static str = "<pad>";
	/// Default `ModernBERT` / `mmBERT` padding token ID (`<pad>`).
	pub const PAD_TOKEN_ID: u32 = 0;

	/// Constructs [`ModelAssets`] from explicit file paths.
	#[must_use]
	pub fn new(
		model_path: impl Into<PathBuf>,
		tokenizer_path: impl Into<PathBuf>,
		runtime_library_path: impl Into<PathBuf>,
	) -> Self {
		Self {
			model_path:           model_path.into(),
			tokenizer_path:       tokenizer_path.into(),
			runtime_library_path: runtime_library_path.into(),
		}
	}

	/// Resolves assets from a bundled application resources directory layout:
	/// `<dir>/model/model.onnx`, `<dir>/model/tokenizer.json`, and `<dir>/<platform_dylib>`.
	///
	/// Falls back to checking `<dir>/model/<platform_dylib>` and alternate macOS filename
	/// `onnxruntime.dylib` if present.
	#[must_use]
	pub fn from_resources_dir(dir: impl AsRef<Path>) -> Self {
		let base = dir.as_ref();
		let model_dir = base.join("model");
		let model_path = model_dir.join("model.onnx");
		let tokenizer_path = model_dir.join("tokenizer.json");
		let runtime_library_path = resolve_dylib_path(base, &model_dir);
		Self { model_path, tokenizer_path, runtime_library_path }
	}

	/// Resolves all three assets directly inside a flat directory `dir`.
	#[must_use]
	pub fn from_flat_dir(dir: impl AsRef<Path>) -> Self {
		let base = dir.as_ref();
		let model_path = base.join("model.onnx");
		let tokenizer_path = base.join("tokenizer.json");
		let runtime_library_path = resolve_dylib_path(base, base);
		Self { model_path, tokenizer_path, runtime_library_path }
	}

	/// Returns the canonical ONNX Runtime shared library filename for the current OS.
	#[must_use]
	pub const fn platform_dylib_name() -> &'static str {
		if cfg!(target_os = "macos") {
			"libonnxruntime.dylib"
		} else if cfg!(target_os = "windows") {
			"onnxruntime.dll"
		} else {
			"libonnxruntime.so"
		}
	}

	/// Returns `true` when the model, tokenizer, and runtime library all exist as files.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.model_path.is_file()
			&& self.tokenizer_path.is_file()
			&& self.runtime_library_path.is_file()
	}

	/// Lists any asset paths that do not exist as regular files.
	#[must_use]
	pub fn missing_files(&self) -> Vec<PathBuf> {
		[&self.model_path, &self.tokenizer_path, &self.runtime_library_path]
			.into_iter()
			.filter(|path| !path.is_file())
			.cloned()
			.collect()
	}
}

fn resolve_dylib_path(primary_dir: &Path, secondary_dir: &Path) -> PathBuf {
	let primary_name = ModelAssets::platform_dylib_name();
	let candidates: &[&str] =
		if cfg!(target_os = "macos") { &[primary_name, "onnxruntime.dylib"] } else { &[primary_name] };

	for dir in [primary_dir, secondary_dir] {
		for name in candidates {
			let candidate = dir.join(name);
			if candidate.is_file() {
				return candidate;
			}
		}
	}

	primary_dir.join(primary_name)
}

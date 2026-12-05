//! Tests for the optional ONNX Runtime toxicity scorer (`moderation-ml`).

#[cfg(feature = "moderation-ml")]
mod ml_tests {
	use ylc_moderation::ml::{ModelAssets, OrtError, OrtScorer};

	#[test]
	fn missing_dylib_returns_error_without_panicking() {
		let missing = ModelAssets::new(
			"/nonexistent/ylc-test/model.onnx",
			"/nonexistent/ylc-test/tokenizer.json",
			"/nonexistent/ylc-test/missing_onnxruntime.dylib",
		);
		assert!(!missing.is_complete());
		assert_eq!(missing.missing_files().len(), 3);

		let Err(err) = OrtScorer::load(&missing) else {
			panic!("missing assets must return an error");
		};
		assert!(matches!(err, OrtError::MissingAsset { .. }), "unexpected error: {err:?}");
	}

	#[test]
	fn invalid_dylib_returns_load_error_without_panicking() {
		let temp_dir = std::env::temp_dir().join(format!("ylc-ort-bad-dylib-{}", std::process::id()));
		std::fs::create_dir_all(&temp_dir).expect("create temp dir");
		let fake_dylib = temp_dir.join(ModelAssets::platform_dylib_name());
		let fake_model = temp_dir.join("model.onnx");
		let fake_tok = temp_dir.join("tokenizer.json");
		std::fs::write(&fake_dylib, b"not a valid shared library").expect("write fake dylib");
		std::fs::write(&fake_model, b"").expect("write fake model");
		std::fs::write(&fake_tok, b"{}").expect("write fake tokenizer");

		let assets = ModelAssets::new(&fake_model, &fake_tok, &fake_dylib);
		assert!(assets.is_complete());

		let Err(err) = OrtScorer::load(&assets) else {
			panic!("corrupt dylib must return an error");
		};
		assert!(matches!(err, OrtError::LoadRuntime { .. }), "unexpected error: {err:?}");

		let _ = std::fs::remove_dir_all(&temp_dir);
	}

	#[test]
	fn configure_tokenizer_rejects_max_len_not_exceeding_special_tokens() {
		use tokenizers::{Tokenizer, models::wordlevel::WordLevel, processors::template::TemplateProcessing};

		let vocab = [
			("<pad>".to_owned(), 1),
			("<s>".to_owned(), 0),
			("</s>".to_owned(), 2),
			("xin".to_owned(), 3),
		]
		.into_iter()
		.collect();
		let model = WordLevel::builder().vocab(vocab).build().expect("wordlevel model");
		let mut tokenizer = Tokenizer::new(model);
		let processor = TemplateProcessing::builder()
			.try_single("<s> $A </s>")
			.expect("single template")
			.special_tokens(vec![("<s>", 0), ("</s>", 2)])
			.build()
			.expect("template processor");
		tokenizer.with_post_processor(Some(processor));

		for too_small in [0, 1, 2] {
			let err = OrtScorer::configure_tokenizer(&mut tokenizer, too_small)
				.expect_err("must reject max_len <= special token count");
			assert!(matches!(err, OrtError::Tokenizer(_)), "unexpected error: {err:?}");
		}

		OrtScorer::configure_tokenizer(&mut tokenizer, 8).expect("valid max_len accepted");
	}
}

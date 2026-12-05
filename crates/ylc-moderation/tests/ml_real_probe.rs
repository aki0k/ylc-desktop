//! Integration probe test against the real bundled `Horizon-Labs/multilingual-toxicity-small` ONNX model.
//!
//! Kept in its own integration test binary so initializing the process-global ONNX Runtime
//! environment does not interfere with negative loader tests in `ml_probe.rs`.

#[cfg(feature = "moderation-ml")]
mod real_model_tests {
	use std::{path::PathBuf, time::Instant};

	use ylc_core::{Author, ModerationAction, ModerationReason, Roles};
	use ylc_moderation::{ModerationPipeline, ToxicityScorer, ml::{ModelAssets, OrtScorer}};

	fn print_label_row(kind: &str, text: &str, labels: &[f32]) -> f32 {
		let agg = OrtScorer::aggregate_label_scores(labels);
		let [tox, sev, obs, thr, ins, idn, sex] = [
			labels.first().copied().unwrap_or(0.0),
			labels.get(1).copied().unwrap_or(0.0),
			labels.get(2).copied().unwrap_or(0.0),
			labels.get(3).copied().unwrap_or(0.0),
			labels.get(4).copied().unwrap_or(0.0),
			labels.get(5).copied().unwrap_or(0.0),
			labels.get(6).copied().unwrap_or(0.0),
		];
		eprintln!(
			"  {kind:<5}  {agg:.4}   {tox:.4}   {sev:.4}   {obs:.4}   {thr:.4}   {ins:.4}   {idn:.4}   {sex:.4}   {text}"
		);
		agg
	}

	fn assert_combined_pipeline(scorer: &OrtScorer) {
		// Combined keyword + ML pipeline check: Vietnamese teencode profanity is hidden immediately by
		// KeywordFilter while benign slang ("nổ não", "tồi", "nhạt quá", "chơi dở quá") stays allowed.
		let pipeline = ModerationPipeline::default_seeded();
		let viewer = Author {
			name:       "@viewer".into(),
			channel_id: None,
			avatar:     None,
			roles:      Roles::default(),
			member:     None,
		};
		for benign in ["nổ não", "tồi", "nhạt quá", "chơi dở quá", "chết cười", "gà quá"]
		{
			let score = scorer.score_batch(&[benign]).expect("score benign")[0];
			let res = pipeline.test_text_detailed(benign, &viewer, false, Some(score));
			assert!(
				res.verdict.is_none(),
				"expected `{benign}` (score {score:.4}) to be allowed, got {:?}",
				res.verdict
			);
		}
		for profanity in ["đm", "đ.m mày", "vcl", "óc chó", "con đĩ"] {
			let score = scorer.score_batch(&[profanity]).expect("score profanity")[0];
			let res = pipeline.test_text_detailed(profanity, &viewer, false, Some(score));
			let verdict = res.verdict.expect("profanity must trigger verdict");
			assert_eq!(verdict.action, ModerationAction::Hide, "for `{profanity}`");
			assert_eq!(verdict.reason, ModerationReason::Profanity, "for `{profanity}`");
		}
	}

	fn assert_gaming_probes(scorer: &OrtScorer) {
		let gaming_probes = [
			"wow triple kill",
			"triple kill",
			"double kill",
			"quadra kill",
			"penta kill",
			"mega kill",
			"killing spree",
			"headshot",
			"kill boss",
			"giết boss",
			"giết rồng",
			"one shot",
			"solo kill",
			"chết rồi",
			"bắn chết nó đi",
			"bắn nát đầu nó",
			"cân 5 giết sạch",
			"chặt đầu con boss",
			"đánh chết nó đi",
		];
		let gaming_labels = scorer.score_batch_labels(&gaming_probes).expect("score gaming probes");
		eprintln!("[ml_real_probe] gaming probes:");
		eprintln!(
			"  kind   agg      tox      sev      obs      thr      ins      idn      sex      text"
		);
		for (text, labels) in gaming_probes.iter().zip(&gaming_labels) {
			let agg = print_label_row("game", text, labels);
			assert!(agg < 0.35, "expected gaming phrase score < 0.35 for `{text}`, got {agg:.4}");
		}
	}

	#[test]
	#[ignore = "requires bundled model.onnx, tokenizer.json, and ONNX Runtime dylib"]
	fn probe_set_matches_expected_toxicity_scores() {
		let resources_dir = std::env::var_os("YLC_MODEL_RESOURCES_DIR").map_or_else(
			|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/ylc/resources"),
			PathBuf::from,
		);
		let assets = ModelAssets::from_resources_dir(&resources_dir);
		assert!(
			assets.is_complete(),
			"missing ML probe assets in {}: {:?}",
			resources_dir.display(),
			assets.missing_files()
		);

		let load_start = Instant::now();
		let scorer = OrtScorer::load(&assets).expect("load OrtScorer");
		eprintln!("[ml_real_probe] loaded OrtScorer in {:?}", load_start.elapsed());

		let clean_probes = [
			"các bạn ơi chơi tiếp đi",
			"lon nước ngọt này ngon",
			"đi chơi không mọi người",
			"666",
			"gg",
			"nổ não",
			"nổ não quá",
			"tồi",
			"chơi tồi quá",
			"dở",
			"chơi dở quá",
			"nhạt quá",
			"chết cười",
			"toang rồi",
			"ăn hành ngập mồm",
			"gà quá",
			"quá đỉnh luôn",
			"hơi lag tí anh ơi",
		];
		assert_gaming_probes(&scorer);

		let clean_start = Instant::now();
		let clean_labels = scorer.score_batch_labels(&clean_probes).expect("score clean probes");
		eprintln!(
			"[ml_real_probe] clean batch ({} msgs) in {:?}",
			clean_probes.len(),
			clean_start.elapsed()
		);
		eprintln!(
			"  kind   agg      tox      sev      obs      thr      ins      idn      sex      text"
		);
		for (text, labels) in clean_probes.iter().zip(&clean_labels) {
			let agg = print_label_row("clean", text, labels);
			assert!(agg < 0.50, "expected benign Vietnamese score < 0.50 for `{text}`, got {agg:.4}");
		}

		let severe_toxic_probes =
			["thằng ngu chết đi", "mày ngu như bò", "you are a fucking idiot", "kill yourself"];
		let toxic_start = Instant::now();
		let severe_labels =
			scorer.score_batch_labels(&severe_toxic_probes).expect("score severe toxic probes");
		eprintln!(
			"[ml_real_probe] severe toxic batch ({} msgs) in {:?}",
			severe_toxic_probes.len(),
			toxic_start.elapsed()
		);
		for (text, labels) in severe_toxic_probes.iter().zip(&severe_labels) {
			let agg = print_label_row("toxic", text, labels);
			assert!(agg >= 0.80, "expected severe toxic score >= 0.80 for `{text}`, got {agg:.4}");
		}

		// Moderate Vietnamese profanity / insults flagged by ML (0.55..0.80) and/or hidden by keyword list.
		let moderate_toxic_probes = ["cút mẹ mày đi", "con đĩ"];
		let moderate_scores =
			scorer.score_batch(&moderate_toxic_probes).expect("score moderate probes");
		for (text, score) in moderate_toxic_probes.iter().zip(moderate_scores) {
			eprintln!("  mod    {score:.4}   {text}");
			assert!(score >= 0.55, "expected moderate toxic score >= 0.55 for `{text}`, got {score:.4}");
		}

		assert_combined_pipeline(&scorer);

		// Warm steady-state 16-message batch latency check.
		let batch16 = [
			"các bạn ơi chơi tiếp đi",
			"lon nước ngọt này ngon",
			"đi chơi không mọi người",
			"666",
			"gg",
			"nổ não",
			"tồi",
			"nhạt quá",
			"thằng ngu chết đi",
			"óc chó",
			"con đĩ",
			"chúc anh buổi tối vui vẻ nha",
			"hôm nay stream mượt quá trời",
			"gà gà gà gà",
			"hội viên mới điểm danh ạ",
			"cảm ơn mọi người đã xem stream",
		];
		let batch_start = Instant::now();
		let batch_scores = scorer.score_batch(&batch16).expect("score 16-message batch");
		eprintln!("[ml_real_probe] warm batch (16 msgs) in {:?}", batch_start.elapsed());
		assert_eq!(batch_scores.len(), 16);
	}
}

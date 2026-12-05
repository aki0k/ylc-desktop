//! Tests for policy resolution, Super Chat masking, blocked users, and the moderation pipeline.

use std::{convert::Infallible, sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::{Duration, Instant}};

use tokio::sync::{Notify, mpsc};
use ylc_core::{Author, ChannelId, ChatEvent, ChatMessage, MessageId, MessagePart, ModerationAction, ModerationReason, Paid, PaidColors, PaidTier, Roles, TopicGroup, ToxicityScore};
use ylc_moderation::{BlockedUsers, Findings, KeywordHit, MatchMode, ModerationConfig, ModerationLists, ModerationPipeline, Policy, SensitiveHit, SensitiveTopicMode, ToxicityScorer};

fn make_channel(suffix: u32) -> ChannelId {
	let raw = format!("UC{suffix:022}");
	ChannelId::parse(&raw).expect("24-char channel id")
}

fn make_author(channel: Option<ChannelId>) -> Author {
	Author {
		name:       "Viewer".to_owned(),
		channel_id: channel,
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn make_message(id: &str, text: &str, channel: Option<ChannelId>) -> ChatEvent {
	ChatEvent::Message(ChatMessage {
		id:         MessageId::parse(id).expect("valid id"),
		author:     make_author(channel),
		t:          Some(1_700_000_000_000),
		parts:      vec![MessagePart::Text { text: text.to_owned() }],
		moderation: None,
	})
}

fn make_super_chat(id: &str, text: &str, channel: Option<ChannelId>) -> ChatEvent {
	ChatEvent::SuperChat(Paid {
		amount: "50.000 ₫".to_owned(),
		colors: PaidColors {
			header:      None,
			body:        None,
			text:        None,
			header_text: None,
		},
		tier:   Some(PaidTier::Yellow),
		inner:  ChatMessage {
			id:         MessageId::parse(id).expect("valid id"),
			author:     make_author(channel),
			t:          Some(1_700_000_000_000),
			parts:      vec![MessagePart::Text { text: text.to_owned() }],
			moderation: None,
		},
	})
}

#[test]
fn defaults_match_user_decisions() {
	assert_eq!(SensitiveTopicMode::default(), SensitiveTopicMode::Strict);
	let cfg = ModerationConfig::default();
	assert_eq!(cfg.profanity_action, ModerationAction::Hide);
	assert_eq!(cfg.sensitive_mode, SensitiveTopicMode::Strict);
	assert_eq!(cfg.auto_block_sensitive_threshold, 2);
}

#[test]
fn enforces_policy_priority_and_modes() {
	let strict_policy = Policy::new(ModerationConfig::default());

	// 1. Blocked user overrides everything.
	let blocked = Findings {
		blocked_user: true,
		keyword_hits: vec![KeywordHit {
			pattern: "vcl".to_owned(),
			mode:    MatchMode::Folded,
			action:  None,
			span:    ylc_core::TextSpan { start: 0, end: 3 },
		}],
		..Findings::default()
	};
	let verdict = strict_policy.evaluate(&blocked, false).expect("verdict");
	assert_eq!(verdict.action, ModerationAction::Hide);
	assert_eq!(verdict.reason, ModerationReason::BlockedUser);

	// 2. Strict sensitive topic without insult -> Hide with insult = false.
	let sensitive_only = Findings {
		sensitive_hits: vec![SensitiveHit {
			group: TopicGroup::Leaders,
			term:  "tô lâm".to_owned(),
			span:  None,
		}],
		..Findings::default()
	};
	let strict_verdict = strict_policy.evaluate(&sensitive_only, false).expect("verdict");
	assert_eq!(strict_verdict.action, ModerationAction::Hide);
	assert_eq!(strict_verdict.reason, ModerationReason::Sensitive {
		group:  TopicGroup::Leaders,
		insult: false,
	});

	// 3. BlockInsults mode: mention only -> Flag; mention + toxicity >= 0.5 -> Hide with insult = true.
	let block_insults = Policy::new(ModerationConfig {
		sensitive_mode: SensitiveTopicMode::BlockInsults,
		..ModerationConfig::default()
	});
	let flagged = block_insults.evaluate(&sensitive_only, false).expect("verdict");
	assert_eq!(flagged.action, ModerationAction::Flag);
	assert_eq!(flagged.reason, ModerationReason::Sensitive {
		group:  TopicGroup::Leaders,
		insult: false,
	});

	let sensitive_with_tox =
		Findings { toxicity: Some(ToxicityScore::new(0.55)), ..sensitive_only.clone() };
	let hidden = block_insults.evaluate(&sensitive_with_tox, false).expect("verdict");
	assert_eq!(hidden.action, ModerationAction::Hide);
	assert_eq!(hidden.reason, ModerationReason::Sensitive {
		group:  TopicGroup::Leaders,
		insult: true,
	});

	// 4. Off mode ignores sensitive hits; falls back to toxicity thresholds.
	let off_policy = Policy::new(ModerationConfig {
		sensitive_mode: SensitiveTopicMode::Off,
		..ModerationConfig::default()
	});
	assert!(off_policy.evaluate(&sensitive_only, false).is_none());

	// Benign criticism/slang below 0.55 (e.g. "nổ não", "tồi", "chơi dở quá") is allowed by default.
	let mild_tox = Findings { toxicity: Some(ToxicityScore::new(0.42)), ..Findings::default() };
	assert!(off_policy.evaluate(&mild_tox, false).is_none());

	let flag_tox = Findings { toxicity: Some(ToxicityScore::new(0.62)), ..Findings::default() };
	let tox_flag_verdict = off_policy.evaluate(&flag_tox, false).expect("flag");
	assert_eq!(tox_flag_verdict.action, ModerationAction::Flag);
	assert_eq!(tox_flag_verdict.reason, ModerationReason::Toxicity);

	let hide_tox = Findings { toxicity: Some(ToxicityScore::new(0.85)), ..Findings::default() };
	let tox_hide_verdict = off_policy.evaluate(&hide_tox, false).expect("hide");
	assert_eq!(tox_hide_verdict.action, ModerationAction::Hide);
	assert_eq!(tox_hide_verdict.reason, ModerationReason::Toxicity);
}

#[test]
fn downgrades_hide_to_mask_for_paid_super_chats_and_skips_tts() {
	let pipeline = ModerationPipeline::default_seeded();
	let mut super_chat = make_super_chat("sc-1", "đ.m mày vcl", Some(make_channel(1)));
	let verdict = pipeline.moderate_event(&mut super_chat).expect("super chat moderated");

	assert_eq!(verdict.action, ModerationAction::Mask);
	assert_eq!(verdict.reason, ModerationReason::Profanity);
	assert!(!verdict.allows_tts());
	assert!(!verdict.spans.is_empty());
	assert_eq!(super_chat.moderation(), Some(&verdict));
}

#[test]
fn acceptance_suite_for_default_pipeline_and_hot_reload() {
	let pipeline = ModerationPipeline::default_seeded();

	// Safe Vietnamese phrases must be allowed.
	for safe in ["các bạn", "lon nước", "đi chơi", "chủ tịch xã mình hiền lắm"] {
		let res = pipeline.test_text(safe);
		assert!(res.verdict.is_none(), "expected `{safe}` to be allowed, got {:?}", res.verdict);
	}

	// Hidden profanity & obfuscations.
	for bad in ["đ.m", "d m", "vcl", "dm"] {
		let res = pipeline.test_text(bad);
		let verdict = res.verdict.expect("expected verdict");
		assert_eq!(verdict.action, ModerationAction::Hide, "for `{bad}`");
		assert_eq!(verdict.reason, ModerationReason::Profanity, "for `{bad}`");
	}

	// Strict sensitive topic: neutral mention vs insult mention.
	let neutral = pipeline.test_text("Thủ tướng Phạm Minh Chính phát biểu").verdict.expect("hidden");
	assert_eq!(neutral.action, ModerationAction::Hide);
	assert_eq!(neutral.reason, ModerationReason::Sensitive {
		group:  TopicGroup::Leaders,
		insult: false,
	});

	let insult = pipeline.test_text("Thủ tướng Chính ngu quá").verdict.expect("hidden");
	assert_eq!(insult.action, ModerationAction::Hide);
	assert_eq!(insult.reason, ModerationReason::Sensitive {
		group:  TopicGroup::Leaders,
		insult: true,
	});

	// Hot reload into BlockInsults mode takes effect immediately.
	let mut cfg = pipeline.config();
	cfg.sensitive_mode = SensitiveTopicMode::BlockInsults;
	pipeline.update_config(cfg).expect("reload config");
	let flagged = pipeline.test_text("Thủ tướng Phạm Minh Chính phát biểu").verdict.expect("flagged");
	assert_eq!(flagged.action, ModerationAction::Flag);

	// Hot reload custom list term.
	let mut lists = pipeline.lists();
	lists.vi_profanity.push_str("\n~banmeword\n");
	pipeline.update_lists(lists).expect("reload lists");
	let custom = pipeline.test_text("banmeword").verdict.expect("custom hidden");
	assert_eq!(custom.action, ModerationAction::Hide);
}

#[test]
fn blocked_users_auto_block_eviction_and_session_clear() {
	let explicit_user = make_channel(999_999);
	let troll = make_channel(42);
	let users = BlockedUsers::new([explicit_user.clone()]);

	assert!(users.is_blocked(&explicit_user));
	assert!(!users.record_hidden_sensitive(&troll, 2));
	assert!(!users.is_blocked(&troll));
	assert!(users.record_hidden_sensitive(&troll, 2));
	assert!(users.is_blocked(&troll));
	assert!(users.is_auto_blocked(&troll));

	// Bounded session table evicts oldest past 4,096 entries.
	let first = make_channel(100);
	users.record_hidden_sensitive(&first, 2);
	let limit = u32::try_from(BlockedUsers::MAX_SESSION_USERS).expect("fits in u32");
	for idx in 101..(101 + limit + 50) {
		users.record_hidden_sensitive(&make_channel(idx), 2);
	}
	assert_eq!(users.session_tracked_count(), BlockedUsers::MAX_SESSION_USERS);
	assert!(!users.is_auto_blocked(&troll));

	// Clearing session resets session state while preserving explicit blocks.
	users.clear_session();
	assert_eq!(users.session_tracked_count(), 0);
	assert!(users.is_blocked(&explicit_user));
}

#[test]
fn sync_pipeline_overhead_stays_under_budget() {
	let pipeline = ModerationPipeline::default_seeded();
	let start = Instant::now();
	for idx in 0..30 {
		let mut ev = make_message(&format!("m-{idx}"), "các bạn ơi chơi map này vui quá đi thôi", None);
		assert!(pipeline.moderate_event(&mut ev).is_none());
	}
	let elapsed = start.elapsed();
	// 30 comments should finish far under 60ms even in unoptimized debug builds.
	assert!(
		elapsed < Duration::from_millis(250),
		"sync moderation took unexpectedly long: {elapsed:?}"
	);
}

struct MockScorer {
	score: f32,
	calls: AtomicUsize,
}

impl ToxicityScorer for MockScorer {
	type Error = Infallible;

	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error> {
		self.calls.fetch_add(1, Ordering::Relaxed);
		Ok(vec![self.score; texts.len()])
	}
}

#[tokio::test]
async fn async_worker_emits_moderated_events_and_triggers_auto_block() {
	let (tx, mut rx) = mpsc::channel(32);
	let scorer = Arc::new(MockScorer { score: 0.99, calls: AtomicUsize::new(0) });
	let blocked = Arc::new(BlockedUsers::default());
	let cfg = ModerationConfig {
		sensitive_mode: SensitiveTopicMode::BlockInsults,
		..ModerationConfig::default()
	};
	let pipeline = ModerationPipeline::with_scorer(
		cfg,
		ModerationLists::default_seeded(),
		Arc::clone(&blocked),
		scorer,
		tx,
	)
	.expect("pipeline builds");

	let troll = make_channel(7);
	let mut ev1 = make_message("msg-1", "Thủ tướng Phạm Minh Chính", Some(troll.clone()));
	let sync_v1 = pipeline.moderate_event(&mut ev1).expect("sync flag");
	assert_eq!(sync_v1.action, ModerationAction::Flag);

	let follow_up = tokio::time::timeout(Duration::from_secs(2), rx.recv())
		.await
		.expect("moderated event arrives")
		.expect("channel open");
	match follow_up {
		ChatEvent::Moderated { id, verdict } => {
			assert_eq!(id.as_str(), "msg-1");
			assert_eq!(verdict.action, ModerationAction::Hide);
			assert_eq!(verdict.reason, ModerationReason::Sensitive {
				group:  TopicGroup::Leaders,
				insult: true,
			});
		}
		other => panic!("unexpected event: {other:?}"),
	}

	// Clean message receives Toxicity Hide from high mock score.
	let mut ev2 = make_message("msg-2", "bình luận bình thường", Some(make_channel(8)));
	assert!(pipeline.moderate_event(&mut ev2).is_none());
	let follow_up2 = tokio::time::timeout(Duration::from_secs(2), rx.recv())
		.await
		.expect("second moderated event arrives")
		.expect("channel open");
	match follow_up2 {
		ChatEvent::Moderated { id, verdict } => {
			assert_eq!(id.as_str(), "msg-2");
			assert_eq!(verdict.action, ModerationAction::Hide);
			assert_eq!(verdict.reason, ModerationReason::Toxicity);
		}
		other => panic!("unexpected event: {other:?}"),
	}

	pipeline.shutdown_ml().await;
}

struct BlockingScorer {
	started: Arc<Notify>,
	delay:   Duration,
}

impl ToxicityScorer for BlockingScorer {
	type Error = Infallible;

	fn score_batch(&self, texts: &[&str]) -> Result<Vec<f32>, Self::Error> {
		self.started.notify_one();
		std::thread::sleep(self.delay);
		Ok(vec![0.99; texts.len()])
	}
}

#[tokio::test]
async fn async_worker_counts_degraded_coverage_and_discards_late_results_after_cancel() {
	let (tx, mut rx) = mpsc::channel(32);
	let started = Arc::new(Notify::new());
	let scorer =
		Arc::new(BlockingScorer { started: Arc::clone(&started), delay: Duration::from_millis(250) });
	let pipeline = ModerationPipeline::with_scorer(
		ModerationConfig::default(),
		ModerationLists::default_seeded(),
		Arc::new(BlockedUsers::default()),
		scorer,
		tx,
	)
	.expect("pipeline builds");

	// Kick off the first batch and wait until it enters `score_batch`.
	for idx in 0..16 {
		let mut ev = make_message(&format!("init-{idx}"), "chào mọi người", None);
		pipeline.moderate_event(&mut ev);
	}
	tokio::time::timeout(Duration::from_secs(2), started.notified()).await.expect("batch starts");

	// Flood past the 128-job bounded queue while the first batch is in flight.
	for idx in 0..200 {
		let mut ev = make_message(&format!("flood-{idx}"), "chào mọi người", None);
		pipeline.moderate_event(&mut ev);
	}
	assert!(pipeline.degraded_ml_count() > 0, "queue saturation must increment degraded_ml_count");

	// Shutdown cancels the worker, awaits the active batch, and discards its late results.
	pipeline.shutdown_ml().await;
	assert!(rx.try_recv().is_err(), "late results after cancel must be discarded");
}

#[test]
fn spam_filter_hides_links_and_long_walls_while_preserving_hype_and_emotes() {
	let pipeline = ModerationPipeline::default_seeded();

	// Links are hidden for normal viewers.
	for link in
		["xem ở https://scam.example/promo nha", "vào www.khuyenmai.vn đi", "nhóm discord.gg/abc123"]
	{
		let res = pipeline.test_text(link);
		let verdict = res.verdict.expect("link should be hidden");
		assert_eq!(verdict.action, ModerationAction::Hide);
		assert_eq!(verdict.reason, ModerationReason::Spam { spam_kind: ylc_core::SpamKind::Link });
	}

	// Author handles with dots (e.g. @minhthu.vn) are NOT false-positived as links.
	assert!(pipeline.test_text("chào @minhthu.vn và @bap.nuong nhé").verdict.is_none());

	// Hype chants ("gà, gà, gà") and repeated custom/unicode emotes are NEVER hidden!
	assert!(pipeline.test_text("gà, gà, gà, gà, gà").verdict.is_none());
	let shortcode_chain = ":face-purple-crying:".repeat(30);
	assert!(pipeline.test_text(&shortcode_chain).verdict.is_none());
	let emoji_chain = "😭🔥🎉".repeat(120);
	assert!(pipeline.test_text(&emoji_chain).verdict.is_none());

	// Long wall of plain text (> 300 chars) IS hidden for regular viewers.
	let long_wall =
		"đây là một đoạn văn bản spam cực kỳ dài để che kín toàn bộ màn hình chat ".repeat(8);
	let long_res = pipeline.test_text(&long_wall);
	let long_verdict = long_res.verdict.expect("long wall of text should be hidden");
	assert_eq!(long_verdict.action, ModerationAction::Hide);
	assert_eq!(long_verdict.reason, ModerationReason::Spam {
		spam_kind: ylc_core::SpamKind::LongText,
	});

	// Owner and moderator are exempt from link and long-text spam rules.
	let mut mod_roles = Roles::default();
	mod_roles.insert(Roles::MODERATOR);
	let mod_author = Author {
		name:       "@Mod".into(),
		channel_id: None,
		avatar:     None,
		roles:      mod_roles,
		member:     None,
	};
	assert!(
		pipeline
			.test_text_detailed("Link tài liệu https://example.com/guide", &mod_author, false, None)
			.verdict
			.is_none()
	);
	assert!(pipeline.test_text_detailed(&long_wall, &mod_author, false, None).verdict.is_none());

	// Paid Super Chat containing a link keeps amount/author visible (Mask, not Hide) and skips TTS.
	let viewer = Author {
		name:       "@viewer".into(),
		channel_id: None,
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	};
	let paid_res = pipeline.test_text_detailed("check https://spam.example", &viewer, true, None);
	let paid_verdict = paid_res.verdict.expect("paid link must be masked");
	assert_eq!(paid_verdict.action, ModerationAction::Mask);
	assert!(!paid_verdict.allows_tts());
}

#[tokio::test]
async fn ml_worker_shutdown_does_not_deadlock_when_result_channel_is_full() {
	// Channel capacity 1 with a receiver that is intentionally never polled until after shutdown.
	let (tx, _rx_never_read) = mpsc::channel(1);
	let scorer = Arc::new(MockScorer { score: 0.99, calls: std::sync::atomic::AtomicUsize::new(0) });
	let pipeline = ModerationPipeline::with_scorer(
		ModerationConfig::default(),
		ModerationLists::default_seeded(),
		Arc::new(BlockedUsers::default()),
		scorer,
		tx,
	)
	.expect("pipeline builds");

	// Enqueue enough messages to fill the single-slot result channel and block the worker on send().
	for idx in 0..8 {
		let mut ev = make_message(&format!("full-{idx}"), "tin bình thường", None);
		pipeline.moderate_event(&mut ev);
	}
	tokio::time::sleep(Duration::from_millis(220)).await;

	// Shutdown MUST break out of event_tx.send().await via cancel select without deadlocking.
	tokio::time::timeout(Duration::from_secs(2), pipeline.shutdown_ml())
		.await
		.expect("ML shutdown must complete promptly even when result channel is full");
}

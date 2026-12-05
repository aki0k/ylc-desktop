//! Integration tests for amount verbalization and speech composition.

use ylc_core::{Author, ChatEvent, ChatMessage, Image, MembershipEvent, MembershipKind, MessageId, MessagePart, ModerationAction, ModerationReason, ModerationVerdict, Paid, PaidColors, Roles, SessionState, Sticker};
use ylc_tts::{AmountSpeech, SpeechComposer, TtsLang, TtsRules};

fn author(name: &str) -> Author {
	Author {
		name:       name.to_owned(),
		channel_id: None,
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn empty_colors() -> PaidColors {
	PaidColors { header: None, body: None, text: None, header_text: None }
}

fn super_chat(
	id: &str,
	name: &str,
	amount: &str,
	text: &str,
	moderation: Option<ModerationVerdict>,
) -> ChatEvent {
	let parts =
		if text.is_empty() { Vec::new() } else { vec![MessagePart::Text { text: text.to_owned() }] };
	ChatEvent::SuperChat(Paid {
		amount: amount.to_owned(),
		colors: empty_colors(),
		tier:   None,
		inner:  ChatMessage {
			id: MessageId::parse(id).unwrap(),
			author: author(name),
			t: Some(1_700_000_000_000),
			parts,
			moderation,
		},
	})
}

fn gift_purchase(
	id: &str,
	name: &str,
	count: Option<u32>,
	moderation: Option<ModerationVerdict>,
) -> ChatEvent {
	ChatEvent::Membership(MembershipEvent {
		id: MessageId::parse(id).unwrap(),
		author: author(name),
		t: Some(1_700_000_000_000),
		headline: "Gifted memberships".to_owned(),
		label: None,
		membership: MembershipKind::GiftPurchase { count },
		moderation,
	})
}

fn verdict(action: ModerationAction) -> ModerationVerdict {
	ModerationVerdict { action, reason: ModerationReason::Profanity, spans: Vec::new(), score: None }
}

#[test]
fn amount_speech_vnd_vi_and_en() {
	let cases = [
		("₫200.000", Some(200_000), "200 nghìn đồng", "200 thousand dong"),
		("VND 200,000", Some(200_000), "200 nghìn đồng", "200 thousand dong"),
		("₫1.000.000", Some(1_000_000), "1 triệu đồng", "1 million dong"),
		("₫1.500.000", Some(1_500_000), "1 triệu 500 nghìn đồng", "1.5 million dong"),
		("₫50.000", Some(50_000), "50 nghìn đồng", "50 thousand dong"),
		("200.000\u{a0}₫", Some(200_000), "200 nghìn đồng", "200 thousand dong"),
	];

	for (raw, expected_vnd, expected_vi, expected_en) in cases {
		let speech = AmountSpeech::new(raw);
		assert_eq!(speech.vnd_value(), expected_vnd, "vnd_value for {raw}");
		assert_eq!(speech.speak(TtsLang::Vi), expected_vi, "vi for {raw}");
		assert_eq!(speech.speak(TtsLang::En), expected_en, "en for {raw}");
	}
}

#[test]
fn amount_speech_foreign_currencies() {
	let cases = [
		("$5.00", "5 đô la", "5 dollars"),
		("US$5.00", "5 đô la", "5 dollars"),
		("$1.00", "1 đô la", "1 dollar"),
		("$12.50", "12,5 đô la", "12.5 dollars"),
		("฿100", "100 bạt Thái", "100 Thai baht"),
		("TH฿250", "250 bạt Thái", "250 Thai baht"),
		("THB 50.00", "50 bạt Thái", "50 Thai baht"),
		("HK$40.00", "40 đô Hồng Kông", "40 Hong Kong dollars"),
		("HKD 1.00", "1 đô Hồng Kông", "1 Hong Kong dollar"),
		("NZ$20.00", "20 đô New Zealand", "20 New Zealand dollars"),
		("NZD 15.00", "15 đô New Zealand", "15 New Zealand dollars"),
		("NT$150", "150 đài tệ", "150 Taiwan dollars"),
		("TWD 300", "300 đài tệ", "300 Taiwan dollars"),
		("S$10.00", "10 đô Singapore", "10 Singapore dollars"),
		("SG$10.00", "10 đô Singapore", "10 Singapore dollars"),
		("SGD 5.00", "5 đô Singapore", "5 Singapore dollars"),
		("A$15.00", "15 đô Úc", "15 Australian dollars"),
		("AU$25.00", "25 đô Úc", "25 Australian dollars"),
		("AUD 10", "10 đô Úc", "10 Australian dollars"),
		("CA$10.50", "10,5 đô Canada", "10.5 Canadian dollars"),
		("C$20.00", "20 đô Canada", "20 Canadian dollars"),
		("CAD 15.00", "15 đô Canada", "15 Canadian dollars"),
		("₩10,000", "10000 won Hàn Quốc", "10000 Korean won"),
		("KRW 5,000", "5000 won Hàn Quốc", "5000 Korean won"),
		("¥500", "500 yên Nhật", "500 yen"),
		("JP¥500", "500 yên Nhật", "500 yen"),
		("CN¥50", "50 nhân dân tệ", "50 yuan"),
		("RMB 88", "88 nhân dân tệ", "88 yuan"),
		("RM 25.00", "25 ringgit Malaysia", "25 ringgit"),
		("MYR 10", "10 ringgit Malaysia", "10 ringgit"),
		("Rp50.000", "50000 rupiah", "50000 rupiah"),
		("IDR 25,000", "25000 rupiah", "25000 rupiah"),
		("₱100", "100 peso Philippines", "100 pesos"),
		("PHP 50.00", "50 peso Philippines", "50 pesos"),
		("₹200", "200 rupee Ấn Độ", "200 rupees"),
		("INR 100", "100 rupee Ấn Độ", "100 rupees"),
		("€10", "10 euro", "10 euros"),
		("€1.00", "1 euro", "1 euro"),
		("£10", "10 bảng Anh", "10 pounds"),
		("£1", "1 bảng Anh", "1 pound"),
		("CHF 10.00", "10 franc Thụy Sĩ", "10 Swiss francs"),
		("₽500", "500 rúp Nga", "500 rubles"),
		("R$20.00", "20 real Brazil", "20 reais"),
		("BRL 1.00", "1 real Brazil", "1 real"),
		("MX$50.00", "50 peso Mexico", "50 Mexican pesos"),
		("₺100", "100 lira Thổ Nhĩ Kỳ", "100 Turkish lira"),
		("PLN 20.00", "20 zloty Ba Lan", "20 zloty"),
		("20,00 zł", "20 zloty Ba Lan", "20 zloty"),
		("SEK 50", "50 krone Thụy Điển", "50 Swedish kronor"),
		("NOK 50", "50 krone Na Uy", "50 Norwegian kroner"),
		("DKK 50", "50 krone Đan Mạch", "50 Danish kroner"),
		("CZK 100", "100 koruna Séc", "100 Czech korunas"),
		("HUF 2,000", "2000 forint Hungary", "2000 Hungarian forint"),
		("₪50", "50 shekel Israel", "50 Israeli shekels"),
		("ZAR 100", "100 rand Nam Phi", "100 South African rand"),
		("AED 20", "20 dirham UAE", "20 UAE dirhams"),
		("SAR 20", "20 riyal Ả Rập", "20 Saudi riyals"),
		("CLP 5.000", "5000 peso Chile", "5000 Chilean pesos"),
		("COP 10,000", "10000 peso Colombia", "10000 Colombian pesos"),
		("ARS 500", "500 peso Argentina", "500 Argentine pesos"),
		("PEN 20", "20 sol Peru", "20 Peruvian soles"),
		("₴100", "100 hryvnia Ukraine", "100 Ukrainian hryvnia"),
		("KZT 500", "500 KZT", "500 KZT"),
		("XYZ 12.50", "12,5 XYZ", "12.5 XYZ"),
	];

	for (raw, expected_vi, expected_en) in cases {
		let speech = AmountSpeech::new(raw);
		assert_eq!(speech.vnd_value(), None, "non-VND must return None for {raw}");
		assert_eq!(speech.speak(TtsLang::Vi), expected_vi, "vi for {raw}");
		assert_eq!(speech.speak(TtsLang::En), expected_en, "en for {raw}");
	}
}

#[test]
fn compose_super_chat_vi_and_en() {
	let vi_composer = SpeechComposer::new(TtsRules::for_lang(TtsLang::Vi));
	let event = super_chat("sc-1", "@bap.nuong_99", "₫50.000", "Donate ly trà sữa", None);
	let utterance = vi_composer.compose(&event).unwrap();
	assert_eq!(utterance.event_id, "sc-1");
	assert_eq!(utterance.lang, TtsLang::Vi);
	assert_eq!(utterance.text, "bap nuong 99 donate 50 nghìn đồng. Donate ly trà sữa");

	let en_composer = SpeechComposer::new(TtsRules::for_lang(TtsLang::En));
	let en_event = super_chat("sc-2", "@alice.dev", "$5.00", "Great stream!", None);
	let en_utterance = en_composer.compose(&en_event).unwrap();
	assert_eq!(en_utterance.lang, TtsLang::En);
	assert_eq!(en_utterance.text, "alice dev donated 5 dollars. Great stream!");
}

#[test]
fn compose_omits_trailing_separator_when_message_empty() {
	let composer = SpeechComposer::new(TtsRules::for_lang(TtsLang::Vi));
	let event = super_chat("sc-empty", "an.nguyen", "₫100.000", "", None);
	let utterance = composer.compose(&event).unwrap();
	assert_eq!(utterance.text, "an nguyen donate 100 nghìn đồng");

	let url_only = super_chat("sc-url", "an.nguyen", "₫100.000", "https://example.com/abc", None);
	let utterance = composer.compose(&url_only).unwrap();
	assert_eq!(utterance.text, "an nguyen donate 100 nghìn đồng");
}

#[test]
fn message_cleaning_urls_shortcodes_repeats_and_cap() {
	let cleaned = SpeechComposer::clean_message(
		"Hay quáaaaa https://example.com/watch?v=1 www.test.vn/foo :pog: :_heart-1: lúc 12:30 đẹpppppp book 1000",
		150,
	);
	assert_eq!(cleaned, "Hay quá lúc 12:30 đẹp book 1000");

	let capped = SpeechComposer::clean_message("xin chào các bạn đang xem livestream tối nay", 15);
	assert!(capped.chars().count() <= 15);
	assert_eq!(capped, "xin chào các bạ");
}

#[test]
fn compose_gift_purchase_vi_and_en() {
	let vi_composer = SpeechComposer::new(TtsRules::for_lang(TtsLang::Vi));
	let event = gift_purchase("gift-1", "@dat.tran", Some(5), None);
	let utterance = vi_composer.compose(&event).unwrap();
	assert_eq!(utterance.event_id, "gift-1");
	assert_eq!(utterance.text, "dat tran tặng 5 gói hội viên");

	let en_composer = SpeechComposer::new(TtsRules::for_lang(TtsLang::En));
	let en_utterance = en_composer.compose(&event).unwrap();
	assert_eq!(en_utterance.text, "dat tran gifted 5 memberships");
}

#[test]
fn compose_respects_min_vnd_threshold_and_non_vnd_bypass() {
	let composer = SpeechComposer::new(TtsRules::default());

	let below = super_chat("sc-low", "viewer", "₫10.000", "nhỏ quá", None);
	assert_eq!(composer.compose(&below), None);

	let exact = super_chat("sc-exact", "viewer", "₫20.000", "vừa đủ", None);
	assert!(composer.compose(&exact).is_some());

	for raw in ["$1.00", "฿20", "HK$5.00", "NT$30", "₩1,000"] {
		let foreign = super_chat("sc-foreign", "viewer", raw, "non-VND bypass", None);
		assert!(composer.compose(&foreign).is_some(), "non-VND {raw} must bypass min_amount_vnd");
	}
}

#[test]
fn compose_skips_non_allow_moderation_verdicts() {
	let composer = SpeechComposer::new(TtsRules::default());

	let allowed =
		super_chat("sc-ok", "viewer", "₫50.000", "chào bạn", Some(verdict(ModerationAction::Allow)));
	assert!(composer.compose(&allowed).is_some());

	for action in [ModerationAction::Mask, ModerationAction::Hide, ModerationAction::Flag] {
		let blocked = super_chat("sc-mod", "viewer", "₫50.000", "test", Some(verdict(action)));
		assert_eq!(composer.compose(&blocked), None, "action {action:?} must not be spoken");

		let blocked_gift = gift_purchase("gift-mod", "viewer", Some(5), Some(verdict(action)));
		assert_eq!(composer.compose(&blocked_gift), None, "gift with {action:?} must not be spoken");
	}
}

#[test]
fn compose_filters_blocked_words_case_insensitively() {
	let rules = TtsRules {
		blocked_words: vec!["spamWord".to_owned(), "badName".to_owned()],
		..TtsRules::default()
	};
	let composer = SpeechComposer::new(rules);

	let msg_hit = super_chat("sc-bw1", "viewer", "₫50.000", "Check out SPAMWORD now", None);
	assert_eq!(composer.compose(&msg_hit), None);

	let author_hit = super_chat("sc-bw2", "BADNAME_1", "₫50.000", "hello", None);
	assert_eq!(composer.compose(&author_hit), None);

	let clean = super_chat("sc-ok", "viewer", "₫50.000", "hello there", None);
	assert!(composer.compose(&clean).is_some());
}

#[test]
fn compose_ignores_ineligible_event_kinds() {
	let composer = SpeechComposer::new(TtsRules::default());

	let message = ChatEvent::Message(ChatMessage {
		id:         MessageId::parse("m-1").unwrap(),
		author:     author("viewer"),
		t:          None,
		parts:      vec![MessagePart::Text { text: "hello".to_owned() }],
		moderation: None,
	});
	assert_eq!(composer.compose(&message), None);

	let sticker = ChatEvent::SuperSticker(Paid {
		amount: "₫50.000".to_owned(),
		colors: empty_colors(),
		tier:   None,
		inner:  Sticker {
			id:      MessageId::parse("st-1").unwrap(),
			author:  author("viewer"),
			t:       None,
			sticker: Image { url: "https://example.com/s.png".to_owned(), alt: None },
		},
	});
	assert_eq!(composer.compose(&sticker), None);

	for kind in [
		MembershipKind::NewMember,
		MembershipKind::Milestone { months: Some(6), parts: Vec::new() },
		MembershipKind::GiftRedeemed { from: Some("dat".to_owned()) },
	] {
		let event = ChatEvent::Membership(MembershipEvent {
			id:         MessageId::parse("mem-1").unwrap(),
			author:     author("viewer"),
			t:          None,
			headline:   "member".to_owned(),
			label:      None,
			membership: kind,
			moderation: None,
		});
		assert_eq!(composer.compose(&event), None);
	}

	assert_eq!(composer.compose(&ChatEvent::Status(SessionState::Idle)), None);
}

#[test]
fn sample_utterance_and_rules_roundtrip() {
	let vi = SpeechComposer::new(TtsRules::for_lang(TtsLang::Vi)).sample_utterance();
	assert_eq!(vi.lang, TtsLang::Vi);
	assert_eq!(vi.text, "an nguyen donate 50 nghìn đồng. Donate ly trà sữa");

	let en = SpeechComposer::new(TtsRules::for_lang(TtsLang::En)).sample_utterance();
	assert_eq!(en.lang, TtsLang::En);
	assert_eq!(en.text, "an nguyen donated 5 dollars. Thanks for the stream");

	let rules = TtsRules::default();
	let json = serde_json::to_string(&rules).unwrap();
	let decoded: TtsRules = serde_json::from_str(&json).unwrap();
	assert_eq!(decoded, rules);
}

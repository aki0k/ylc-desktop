//! Tests for sensitive-topic matching (leaders, Party/State, insults).

use ylc_core::{Author, Roles, TopicGroup};
use ylc_moderation::{CommentFilter, Findings, NormalizedText, SeedLists, TopicFilter, TopicGroupsConfig};

fn anonymous_author() -> Author {
	Author {
		name:       "Viewer".to_owned(),
		channel_id: None,
		avatar:     None,
		roles:      Roles::default(),
		member:     None,
	}
}

fn check_topic(text: &str, groups: TopicGroupsConfig) -> Findings {
	let filter =
		TopicFilter::parse(SeedLists::VI_SENSITIVE, groups).expect("seed sensitive list parses");
	let norm = NormalizedText::new(text);
	let mut findings = Findings::default();
	filter.check(&norm, &anonymous_author(), &mut findings);
	findings
}

#[test]
fn detects_leader_full_names_and_title_plus_name_within_three_tokens() {
	for text in [
		"Hồ Chí Minh",
		"ho chi minh",
		"Tô Lâm phát biểu hôm nay",
		"to lam",
		"Phạm Minh Chính",
		"Lương Cường",
		"Trần Thanh Mẫn",
		"Nguyễn Phú Trọng",
		"Võ Nguyên Giáp",
		"Thủ tướng Chính",
		"thu tuong chinh",
		"Thủ tướng ông ấy là Chính",
		"Chủ tịch nước Cường",
		"Lâm làm Tổng bí thư",
		"8keo",
	] {
		let findings = check_topic(text, TopicGroupsConfig::default());
		assert!(
			findings.sensitive_hits.iter().any(|hit| hit.group == TopicGroup::Leaders),
			"expected Leaders hit for `{text}`, got {:?}",
			findings.sensitive_hits
		);
	}
}

#[test]
fn ignores_local_titles_bare_titles_and_distant_names() {
	for safe in [
		"chủ tịch xã mình hiền lắm",
		"chủ tịch câu lạc bộ bóng đá",
		"Thủ tướng nước mình giỏi lắm",
		"Thủ tướng làm việc rất chăm chỉ",
		"Thủ tướng nói một hai ba bốn Chính",
		"Lâm ơi chơi game không",
		"Chính xác rồi bạn ơi",
		"Minh đi học chưa",
	] {
		let findings = check_topic(safe, TopicGroupsConfig::default());
		assert!(
			findings.sensitive_hits.is_empty(),
			"expected no sensitive hit for `{safe}`, got {:?}",
			findings.sensitive_hits
		);
	}
}

#[test]
fn detects_party_state_and_respects_group_toggles() {
	let party = check_topic("Bàn về Đảng Cộng sản Việt Nam", TopicGroupsConfig::default());
	assert!(party.sensitive_hits.iter().any(|hit| hit.group == TopicGroup::PartyState));

	let disabled_leaders = TopicGroupsConfig { leaders: false, party_state: true };
	assert!(check_topic("Tô Lâm", disabled_leaders).sensitive_hits.is_empty());
	assert!(!check_topic("Đảng Cộng sản", disabled_leaders).sensitive_hits.is_empty());

	let disabled_party = TopicGroupsConfig { leaders: true, party_state: false };
	assert!(check_topic("Đảng Cộng sản", disabled_party).sensitive_hits.is_empty());
	assert!(!check_topic("Tô Lâm", disabled_party).sensitive_hits.is_empty());
}

#[test]
fn sets_insult_signal_without_colliding_on_neutral_words() {
	let neutral =
		check_topic("Thủ tướng Phạm Minh Chính phát biểu cho nhân dân", TopicGroupsConfig::default());
	assert!(neutral.has_sensitive());
	assert!(!neutral.insult_signal);

	let insulted = check_topic("Thủ tướng Phạm Minh Chính đồ ngu", TopicGroupsConfig::default());
	assert!(insulted.has_sensitive());
	assert!(insulted.insult_signal);
}

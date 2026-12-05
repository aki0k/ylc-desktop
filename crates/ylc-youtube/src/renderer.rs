use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Text {
	pub simple_text: String,
	pub runs:        Vec<Run>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Run {
	pub text:  Option<String>,
	pub emoji: Option<Emoji>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Emoji {
	#[serde(rename = "emojiId")]
	pub id:        String,
	pub shortcuts: Vec<String>,
	pub image:     Thumbnails,
	#[serde(rename = "isCustomEmoji", alias = "isCustomeEmoji")]
	pub custom:    bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Thumbnails {
	pub thumbnails:    Vec<Thumbnail>,
	pub accessibility: Accessibility,
}

#[derive(Deserialize)]
pub(crate) struct Thumbnail {
	pub url: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Accessibility {
	pub accessibility_data: AccessibilityData,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct AccessibilityData {
	pub label: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct MessageRendererBase {
	pub id:                         String,
	pub timestamp_usec:             String,
	pub author_external_channel_id: String,
	pub author_name:                Text,
	pub author_photo:               Thumbnails,
	pub author_badges:              Vec<Badge>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Badge {
	pub live_chat_author_badge_renderer: Option<BadgeRenderer>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct BadgeRenderer {
	pub tooltip:          String,
	pub icon:             Option<Icon>,
	pub custom_thumbnail: Option<Thumbnails>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Icon {
	pub icon_type: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct LiveChatTextMessageRenderer {
	#[serde(flatten)]
	pub base:    MessageRendererBase,
	pub message: Text,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct LiveChatPaidMessageRenderer {
	#[serde(flatten)]
	pub base:                    MessageRendererBase,
	pub message:                 Text,
	pub purchase_amount_text:    Text,
	pub header_background_color: Option<i64>,
	pub body_background_color:   Option<i64>,
	pub header_text_color:       Option<i64>,
	pub body_text_color:         Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct LiveChatPaidStickerRenderer {
	#[serde(flatten)]
	pub base:                        MessageRendererBase,
	pub purchase_amount_text:        Text,
	pub sticker:                     Thumbnails,
	#[serde(alias = "BackgroundColor")]
	pub background_color:            Option<i64>,
	pub money_chip_background_color: Option<i64>,
	pub money_chip_text_color:       Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct LiveChatMembershipItemRenderer {
	#[serde(flatten)]
	pub base:                MessageRendererBase,
	pub header_primary_text: Option<Text>,
	#[serde(alias = "headerSubText")]
	pub header_subtext:      Text,
	pub message:             Text,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct LiveChatSponsorshipsGiftPurchaseAnnouncementRenderer {
	#[serde(flatten)]
	pub base:   MessageRendererBase,
	pub header: SponsorshipHeader,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SponsorshipHeader {
	pub live_chat_sponsorships_header_renderer: GiftHeaderRenderer,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct GiftHeaderRenderer {
	#[serde(flatten)]
	pub author:       MessageRendererBase,
	pub primary_text: Text,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct LiveChatSponsorshipsGiftRedemptionAnnouncementRenderer {
	#[serde(flatten)]
	pub base:    MessageRendererBase,
	pub message: Text,
}

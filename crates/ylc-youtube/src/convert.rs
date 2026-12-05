use std::sync::LazyLock;

use jiff::Timestamp;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::Value;
use url::Url;
use ylc_core::{ArgbColor, Author, ChannelId, ChatEvent, ChatMessage, Image, MemberBadge, MembershipEvent, MembershipKind, MessageId, MessagePart, Paid, PaidColors, PaidTier, Roles, Sticker};

use crate::{renderer::{Emoji, LiveChatMembershipItemRenderer, LiveChatPaidMessageRenderer, LiveChatPaidStickerRenderer, LiveChatSponsorshipsGiftPurchaseAnnouncementRenderer, LiveChatSponsorshipsGiftRedemptionAnnouncementRenderer, LiveChatTextMessageRenderer, MessageRendererBase, Run, Text, Thumbnails}, wire::Action};

pub(crate) trait IntoChatEvent {
	fn into_event(self) -> Option<ChatEvent>;
}

trait RendererBase {
	fn base(&self) -> &MessageRendererBase;

	fn author(&self) -> Author { self.base().author() }

	fn text_message(&self, parts: Vec<MessagePart>) -> Option<ChatMessage> {
		let base = self.base();
		Some(ChatMessage {
			id: MessageId::parse(&base.id)?,
			author: self.author(),
			t: base.timestamp(),
			parts,
			moderation: None,
		})
	}
}

impl MessageRendererBase {
	fn author(&self) -> Author {
		let mut roles = Roles::default();
		let mut member = None;
		for badge in
			self.author_badges.iter().filter_map(|badge| badge.live_chat_author_badge_renderer.as_ref())
		{
			match badge.icon.as_ref().map(|icon| icon.icon_type.as_str()) {
				Some("OWNER") => roles.insert(Roles::OWNER),
				Some("MODERATOR") => roles.insert(Roles::MODERATOR),
				Some("VERIFIED" | "VERIFIED_ARTIST" | "OFFICIAL_ARTIST") => roles.insert(Roles::VERIFIED),
				_ => {}
			}
			if let Some(thumbnail) = &badge.custom_thumbnail {
				roles.insert(Roles::MEMBER);
				member = Some(MemberBadge {
					image:  thumbnail.image(),
					months: Text::months(&badge.tooltip),
					label:  badge.tooltip.clone(),
				});
			}
		}
		Author {
			name: self.author_name.plain(),
			channel_id: ChannelId::parse(&self.author_external_channel_id),
			avatar: self.author_photo.image(),
			roles,
			member,
		}
	}

	fn timestamp(&self) -> Option<i64> {
		let micros = self.timestamp_usec.parse().ok()?;
		Some(Timestamp::from_microsecond(micros).ok()?.as_millisecond())
	}
}

impl Text {
	fn plain(&self) -> String {
		if self.runs.is_empty() {
			return self.simple_text.clone();
		}
		self.runs.iter().filter_map(Run::plain).collect()
	}

	fn parts(self) -> Vec<MessagePart> {
		if self.runs.is_empty() && !self.simple_text.is_empty() {
			return vec![MessagePart::Text { text: self.simple_text }];
		}
		self.runs.into_iter().filter_map(Run::into_part).collect()
	}

	fn months(label: &str) -> Option<u32> {
		static AGE: LazyLock<Regex> = LazyLock::new(|| {
			Regex::new(r"(?i)\b(\d+)\+?\s*(months?|years?)\b").expect("membership age regex")
		});
		let age = AGE.captures(label)?;
		let count = age[1].parse::<u32>().ok()?;
		if age[2].starts_with(['y', 'Y']) { count.checked_mul(12) } else { Some(count) }
	}

	fn gift_count(label: &str) -> Option<u32> {
		static COUNT: LazyLock<Regex> =
			LazyLock::new(|| Regex::new(r"(?i)\bgifted\s+([0-9][0-9,]*)\b").expect("gift count regex"));
		COUNT.captures(label)?[1].replace(',', "").parse().ok()
	}
}

impl Run {
	fn plain(&self) -> Option<&str> {
		self.text.as_deref().or_else(|| self.emoji.as_ref().map(Emoji::label))
	}

	fn into_part(self) -> Option<MessagePart> {
		if let Some(text) = self.text {
			return Some(MessagePart::Text { text });
		}
		let emoji = self.emoji?;
		let label = emoji.label().to_owned();
		if (emoji.custom || (!emoji.id.is_empty() && emoji.id.is_ascii()))
			&& let Some(mut custom) = emoji.image.image()
		{
			custom.alt.get_or_insert(label);
			return Some(MessagePart::CustomEmoji { custom });
		}
		(!label.is_empty()).then_some(MessagePart::Emoji { emoji: label })
	}
}

impl Emoji {
	fn label(&self) -> &str {
		if self.custom || self.id.is_ascii() {
			self.shortcuts.first().map_or(&self.id, String::as_str)
		} else {
			&self.id
		}
	}
}

impl Thumbnails {
	fn image(&self) -> Option<Image> {
		let url = self.thumbnails.iter().rev().find_map(|thumbnail| {
			let original = &thumbnail.url;
			let url = if original.starts_with("//") {
				Url::parse(&format!("https:{original}"))
			} else {
				Url::parse(original)
			}
			.ok()?;
			matches!(url.scheme(), "http" | "https").then(|| url.to_string())
		})?;
		let label = &self.accessibility.accessibility_data.label;
		Some(Image { url, alt: (!label.is_empty()).then(|| label.clone()) })
	}
}

impl RendererBase for LiveChatTextMessageRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }
}

impl IntoChatEvent for LiveChatTextMessageRenderer {
	fn into_event(mut self) -> Option<ChatEvent> {
		let parts = std::mem::take(&mut self.message).parts();
		Some(ChatEvent::Message(self.text_message(parts)?))
	}
}

impl RendererBase for LiveChatPaidMessageRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }
}

struct Palette;

impl Palette {
	fn color(value: i64) -> Option<ArgbColor> {
		let packed = u32::try_from(value).ok().or_else(|| {
			i32::try_from(value).ok().map(|signed| u32::from_ne_bytes(signed.to_ne_bytes()))
		})?;
		Some(ArgbColor::new(packed))
	}

	fn tier(colors: &PaidColors) -> Option<PaidTier> {
		[colors.body, colors.header].into_iter().flatten().find_map(|color| {
			Some(match color.rgb() {
				0x0015_65c0 | 0x001e_88e5 => PaidTier::Blue,
				0x0000_b8d4 | 0x0000_e5ff => PaidTier::Cyan,
				0x0000_bfa5 | 0x001d_e9b6 => PaidTier::Green,
				0x00ff_b300 | 0x00ff_ca28 => PaidTier::Yellow,
				0x00e6_5100 | 0x00f5_7c00 | 0x00f5_7f17 => PaidTier::Orange,
				0x00c2_185b | 0x00e9_1e63 => PaidTier::Magenta,
				0x00d0_0000 | 0x00e6_2117 | 0x00d3_2f2f => PaidTier::Red,
				_ => return None,
			})
		})
	}
}

impl IntoChatEvent for LiveChatPaidMessageRenderer {
	fn into_event(mut self) -> Option<ChatEvent> {
		let colors = PaidColors {
			header:      self.header_background_color.and_then(Palette::color),
			body:        self.body_background_color.and_then(Palette::color),
			text:        self.body_text_color.and_then(Palette::color),
			header_text: self.header_text_color.and_then(Palette::color),
		};
		let parts = std::mem::take(&mut self.message).parts();
		Some(ChatEvent::SuperChat(Paid {
			amount: self.purchase_amount_text.plain(),
			tier: Palette::tier(&colors),
			colors,
			inner: self.text_message(parts)?,
		}))
	}
}

impl RendererBase for LiveChatPaidStickerRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }
}

impl IntoChatEvent for LiveChatPaidStickerRenderer {
	fn into_event(self) -> Option<ChatEvent> {
		let colors = PaidColors {
			header:      self.money_chip_background_color.and_then(Palette::color),
			body:        self.background_color.and_then(Palette::color),
			text:        self.money_chip_text_color.and_then(Palette::color),
			header_text: self.money_chip_text_color.and_then(Palette::color),
		};
		Some(ChatEvent::SuperSticker(Paid {
			amount: self.purchase_amount_text.plain(),
			tier: Palette::tier(&colors),
			colors,
			inner: Sticker {
				id:      MessageId::parse(&self.base.id)?,
				author:  self.author(),
				t:       self.base.timestamp(),
				sticker: self.sticker.image()?,
			},
		}))
	}
}

impl RendererBase for LiveChatMembershipItemRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }
}

impl IntoChatEvent for LiveChatMembershipItemRenderer {
	fn into_event(self) -> Option<ChatEvent> {
		let mut author = self.author();
		author.roles.insert(Roles::MEMBER);
		let subtitle = self.header_subtext.plain();
		let (headline, label, membership) = if let Some(primary) = self.header_primary_text {
			let headline = primary.plain();
			let months = Text::months(&headline)
				.or_else(|| Text::months(&subtitle))
				.or_else(|| author.member.as_ref().and_then(|badge| badge.months));
			(headline, Some(subtitle), MembershipKind::Milestone { months, parts: self.message.parts() })
		} else {
			let label =
				subtitle.strip_prefix("Welcome to ").map(|label| label.trim_end_matches('!').to_owned());
			(subtitle, label, MembershipKind::NewMember)
		};
		Some(ChatEvent::Membership(MembershipEvent {
			id: MessageId::parse(&self.base.id)?,
			author,
			t: self.base.timestamp(),
			headline,
			label,
			membership,
			moderation: None,
		}))
	}
}

impl RendererBase for LiveChatSponsorshipsGiftPurchaseAnnouncementRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }

	fn author(&self) -> Author {
		let mut author = self.header.live_chat_sponsorships_header_renderer.author.author();
		author.channel_id =
			ChannelId::parse(&self.base.author_external_channel_id).or(author.channel_id);
		author
	}
}

impl IntoChatEvent for LiveChatSponsorshipsGiftPurchaseAnnouncementRenderer {
	fn into_event(self) -> Option<ChatEvent> {
		let headline = self.header.live_chat_sponsorships_header_renderer.primary_text.plain();
		let label = headline.split_once(" memberships").and_then(|(prefix, _)| {
			let (_, gift) = prefix.split_once("gifted ")?;
			let name = gift.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == ',').trim();
			(!name.is_empty()).then(|| name.to_owned())
		});
		Some(ChatEvent::Membership(MembershipEvent {
			id: MessageId::parse(&self.base.id)?,
			author: self.author(),
			t: self.base.timestamp(),
			membership: MembershipKind::GiftPurchase { count: Text::gift_count(&headline) },
			headline,
			label,
			moderation: None,
		}))
	}
}

impl RendererBase for LiveChatSponsorshipsGiftRedemptionAnnouncementRenderer {
	fn base(&self) -> &MessageRendererBase { &self.base }
}

impl IntoChatEvent for LiveChatSponsorshipsGiftRedemptionAnnouncementRenderer {
	fn into_event(self) -> Option<ChatEvent> {
		let mut author = self.author();
		author.roles.insert(Roles::MEMBER);
		let headline = self.message.plain();
		let from = headline
			.split_once(" a gift membership ")
			.and_then(|(_, suffix)| suffix.strip_prefix("by ").or_else(|| suffix.strip_prefix("from ")))
			.map(str::trim)
			.filter(|name| !name.is_empty())
			.map(str::to_owned);
		Some(ChatEvent::Membership(MembershipEvent {
			id: MessageId::parse(&self.base.id)?,
			author,
			t: self.base.timestamp(),
			headline,
			label: None,
			membership: MembershipKind::GiftRedeemed { from },
			moderation: None,
		}))
	}
}

pub(crate) enum ActionOutcome {
	Accepted,
	UnknownRenderer,
	RejectedEvent,
}

impl Action {
	pub(crate) fn append_events(self, events: &mut Vec<ChatEvent>) -> ActionOutcome {
		if let Some(replace) = self.replace {
			let Some(id) = MessageId::parse(&replace.target_item_id) else {
				return ActionOutcome::RejectedEvent;
			};
			events.push(ChatEvent::Removed { id });
			return Self::append_item(replace.replacement_item, events);
		}
		if let Some(add) = self.add {
			return Self::append_item(add.item, events);
		}
		if let Some(remove) = self.remove.or(self.mark_deleted) {
			let Some(id) = MessageId::parse(&remove.target_item_id) else {
				return ActionOutcome::RejectedEvent;
			};
			events.push(ChatEvent::Removed { id });
		}
		ActionOutcome::Accepted
	}

	fn append_item(item: Value, events: &mut Vec<ChatEvent>) -> ActionOutcome {
		let Value::Object(items) = item else {
			return ActionOutcome::UnknownRenderer;
		};
		let Some((name, payload)) = items.into_iter().next() else {
			return ActionOutcome::UnknownRenderer;
		};
		let event = match name.as_str() {
			"liveChatTextMessageRenderer" => Self::normalize::<LiveChatTextMessageRenderer>(payload),
			"liveChatPaidMessageRenderer" => Self::normalize::<LiveChatPaidMessageRenderer>(payload),
			"liveChatPaidStickerRenderer" => Self::normalize::<LiveChatPaidStickerRenderer>(payload),
			"liveChatMembershipItemRenderer" => {
				Self::normalize::<LiveChatMembershipItemRenderer>(payload)
			}
			"liveChatSponsorshipsGiftPurchaseAnnouncementRenderer" => {
				Self::normalize::<LiveChatSponsorshipsGiftPurchaseAnnouncementRenderer>(payload)
			}
			"liveChatSponsorshipsGiftRedemptionAnnouncementRenderer" => {
				Self::normalize::<LiveChatSponsorshipsGiftRedemptionAnnouncementRenderer>(payload)
			}
			_ => return ActionOutcome::UnknownRenderer,
		};
		let Some(event) = event else {
			return ActionOutcome::RejectedEvent;
		};
		events.push(event);
		ActionOutcome::Accepted
	}

	fn normalize<T>(payload: Value) -> Option<ChatEvent>
	where
		T: DeserializeOwned + IntoChatEvent,
	{
		serde_json::from_value::<T>(payload).ok()?.into_event()
	}
}

use serde::{Serialize, Serializer};

use crate::{Author, Image, MessageId};

/// Packed color with the most significant byte holding alpha.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ArgbColor(u32);

impl ArgbColor {
	/// Creates a color from a packed `0xAARRGGBB` value.
	#[must_use]
	pub const fn new(argb: u32) -> Self { Self(argb) }

	/// Returns the low 24 RGB bits.
	#[must_use]
	pub const fn rgb(self) -> u32 { self.0 & 0x00ff_ffff }

	/// Emits uppercase CSS hex, appending alpha when it is below 255.
	///
	/// ```
	/// use ylc_core::ArgbColor;
	/// assert_eq!(ArgbColor::new(0x8012_3456).to_css(), "#12345680");
	/// ```
	#[must_use]
	pub fn to_css(self) -> String {
		let alpha = self.0 >> 24;
		let rgb = self.rgb();
		if alpha == 255 { format!("#{rgb:06X}") } else { format!("#{rgb:06X}{alpha:02X}") }
	}
}

impl Serialize for ArgbColor {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_str(&self.to_css())
	}
}

/// Source palette for a paid event. Each field is optional.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct PaidColors {
	/// Header or amount-chip background.
	pub header:      Option<ArgbColor>,
	/// Body background.
	pub body:        Option<ArgbColor>,
	/// Body foreground.
	pub text:        Option<ArgbColor>,
	/// Header or amount-chip foreground.
	pub header_text: Option<ArgbColor>,
}

/// Recognized paid palette, serialized as a tier number from 1 through 7.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum PaidTier {
	/// Tier 1, blue.
	Blue = 1,
	/// Tier 2, cyan.
	Cyan,
	/// Tier 3, green.
	Green,
	/// Tier 4, yellow.
	Yellow,
	/// Tier 5, orange.
	Orange,
	/// Tier 6, magenta.
	Magenta,
	/// Tier 7, red.
	Red,
}

impl Serialize for PaidTier {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_u8(*self as u8)
	}
}

/// Purchase metadata attached to a message or sticker payload.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct Paid<T> {
	/// Formatted source display amount, including its currency.
	pub amount: String,
	/// Palette from the purchase renderer.
	pub colors: PaidColors,
	/// Known tier inferred from the source palette, if recognized.
	pub tier:   Option<PaidTier>,
	/// Message or sticker payload, flattened into the event JSON.
	#[serde(flatten)]
	pub inner:  T,
}

/// Image and attribution for a paid sticker.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
pub struct Sticker {
	/// Stable sticker event identifier.
	pub id:      MessageId,
	/// Buyer who sent the sticker.
	pub author:  Author,
	/// Unix timestamp in milliseconds, when supplied by the source.
	pub t:       Option<i64>,
	/// Sticker image and description.
	pub sticker: Image,
}

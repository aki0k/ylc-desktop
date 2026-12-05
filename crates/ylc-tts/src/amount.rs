use crate::TtsLang;

/// Display currency amount converted into natural spoken Vietnamese or English.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AmountSpeech(String);

#[derive(Clone, Debug, Eq, PartialEq)]
enum Currency {
	Vnd,
	Usd,
	Thb,
	Hkd,
	Nzd,
	Twd,
	Sgd,
	Aud,
	Cad,
	Krw,
	Jpy,
	Cny,
	Myr,
	Idr,
	Php,
	Inr,
	Eur,
	Gbp,
	Chf,
	Rub,
	Brl,
	Mxn,
	Try,
	Pln,
	Sek,
	Nok,
	Dkk,
	Czk,
	Huf,
	Ils,
	Zar,
	Aed,
	Sar,
	Clp,
	Cop,
	Ars,
	Pen,
	Uah,
	Other(String),
}

impl Currency {
	const fn is_zero_decimal(&self) -> bool {
		matches!(self, Self::Vnd | Self::Jpy | Self::Krw | Self::Idr | Self::Huf | Self::Clp)
	}

	/// Returns `(vi_unit, en_singular, en_plural)` for known non-VND currencies.
	const fn units(&self) -> Option<(&'static str, &'static str, &'static str)> {
		match self {
			Self::Vnd | Self::Other(_) => None,
			Self::Usd => Some(("đô la", "dollar", "dollars")),
			Self::Thb => Some(("bạt Thái", "Thai baht", "Thai baht")),
			Self::Hkd => Some(("đô Hồng Kông", "Hong Kong dollar", "Hong Kong dollars")),
			Self::Nzd => Some(("đô New Zealand", "New Zealand dollar", "New Zealand dollars")),
			Self::Twd => Some(("đài tệ", "Taiwan dollar", "Taiwan dollars")),
			Self::Sgd => Some(("đô Singapore", "Singapore dollar", "Singapore dollars")),
			Self::Aud => Some(("đô Úc", "Australian dollar", "Australian dollars")),
			Self::Cad => Some(("đô Canada", "Canadian dollar", "Canadian dollars")),
			Self::Krw => Some(("won Hàn Quốc", "Korean won", "Korean won")),
			Self::Jpy => Some(("yên Nhật", "yen", "yen")),
			Self::Cny => Some(("nhân dân tệ", "yuan", "yuan")),
			Self::Myr => Some(("ringgit Malaysia", "ringgit", "ringgit")),
			Self::Idr => Some(("rupiah", "rupiah", "rupiah")),
			Self::Php => Some(("peso Philippines", "peso", "pesos")),
			Self::Inr => Some(("rupee Ấn Độ", "rupee", "rupees")),
			Self::Eur => Some(("euro", "euro", "euros")),
			Self::Gbp => Some(("bảng Anh", "pound", "pounds")),
			Self::Chf => Some(("franc Thụy Sĩ", "Swiss franc", "Swiss francs")),
			Self::Rub => Some(("rúp Nga", "ruble", "rubles")),
			Self::Brl => Some(("real Brazil", "real", "reais")),
			Self::Mxn => Some(("peso Mexico", "Mexican peso", "Mexican pesos")),
			Self::Try => Some(("lira Thổ Nhĩ Kỳ", "Turkish lira", "Turkish lira")),
			Self::Pln => Some(("zloty Ba Lan", "zloty", "zloty")),
			Self::Sek => Some(("krone Thụy Điển", "Swedish krona", "Swedish kronor")),
			Self::Nok => Some(("krone Na Uy", "Norwegian krone", "Norwegian kroner")),
			Self::Dkk => Some(("krone Đan Mạch", "Danish krone", "Danish kroner")),
			Self::Czk => Some(("koruna Séc", "Czech koruna", "Czech korunas")),
			Self::Huf => Some(("forint Hungary", "Hungarian forint", "Hungarian forint")),
			Self::Ils => Some(("shekel Israel", "Israeli shekel", "Israeli shekels")),
			Self::Zar => Some(("rand Nam Phi", "South African rand", "South African rand")),
			Self::Aed => Some(("dirham UAE", "UAE dirham", "UAE dirhams")),
			Self::Sar => Some(("riyal Ả Rập", "Saudi riyal", "Saudi riyals")),
			Self::Clp => Some(("peso Chile", "Chilean peso", "Chilean pesos")),
			Self::Cop => Some(("peso Colombia", "Colombian peso", "Colombian pesos")),
			Self::Ars => Some(("peso Argentina", "Argentine peso", "Argentine pesos")),
			Self::Pen => Some(("sol Peru", "Peruvian sol", "Peruvian soles")),
			Self::Uah => Some(("hryvnia Ukraine", "Ukrainian hryvnia", "Ukrainian hryvnia")),
		}
	}
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ParsedAmount {
	currency: Currency,
	integer:  u64,
	fraction: Option<String>,
}

impl AmountSpeech {
	/// Wraps a formatted display amount such as `₫200.000`, `TH฿100`, or `$5.00`.
	#[must_use]
	pub fn new(raw: impl Into<String>) -> Self { Self(raw.into()) }

	/// Returns the original display amount string.
	#[must_use]
	pub fn raw(&self) -> &str { &self.0 }

	/// Returns the integer VND value when this amount is denominated in Vietnamese dong.
	#[must_use]
	pub fn vnd_value(&self) -> Option<u64> {
		let parsed = self.parse()?;
		matches!(parsed.currency, Currency::Vnd).then_some(parsed.integer)
	}

	/// Formats the amount into natural spoken text for `lang`.
	#[must_use]
	pub fn speak(&self, lang: TtsLang) -> String {
		let Some(parsed) = self.parse() else {
			return self.0.trim().to_owned();
		};
		if matches!(parsed.currency, Currency::Vnd) {
			return Self::speak_vnd(parsed.integer, lang);
		}
		let num = Self::format_decimal(parsed.integer, parsed.fraction.as_deref(), lang);
		if let Some((vi_unit, en_singular, en_plural)) = parsed.currency.units() {
			let unit = match lang {
				TtsLang::Vi => vi_unit,
				TtsLang::En if parsed.integer == 1 && parsed.fraction.is_none() => en_singular,
				TtsLang::En => en_plural,
			};
			return format!("{num} {unit}");
		}
		match parsed.currency {
			Currency::Other(code) if !code.is_empty() => format!("{num} {code}"),
			_ => num,
		}
	}

	fn parse(&self) -> Option<ParsedAmount> {
		let trimmed = self.0.trim();
		let first_digit = trimmed.find(|ch: char| ch.is_ascii_digit())?;
		let last_digit = trimmed.rfind(|ch: char| ch.is_ascii_digit())?;
		let prefix = trimmed[..first_digit].trim();
		let number = &trimmed[first_digit..=last_digit];
		let suffix = trimmed[last_digit + 1..].trim();

		let currency = Self::classify_currency(prefix, suffix);
		let (integer, fraction) = Self::parse_number(number, currency.is_zero_decimal())?;
		Some(ParsedAmount { currency, integer, fraction })
	}

	fn classify_currency(prefix: &str, suffix: &str) -> Currency {
		let token = if prefix.is_empty() { suffix } else { prefix };
		let clean: String = token.chars().filter(|ch| !ch.is_whitespace()).collect();
		let upper = clean.to_uppercase();

		// Whole-token matching ensures compound prefixes (HK$, NZ$, NT$, AU$, A$, CA$, C$, SG$, S$,
		// MX$, R$, US$, JP¥, CN¥, TH฿) are distinct from single-character symbols ($, ¥, ฿).
		match upper.as_str() {
			"VND" | "VNĐ" | "₫" | "Đ" => Currency::Vnd,
			"HK$" | "HKD" => Currency::Hkd,
			"NZ$" | "NZD" => Currency::Nzd,
			"NT$" | "TWD" => Currency::Twd,
			"SG$" | "S$" | "SGD" => Currency::Sgd,
			"AU$" | "A$" | "AUD" => Currency::Aud,
			"CA$" | "C$" | "CAD" => Currency::Cad,
			"MX$" | "MXN" => Currency::Mxn,
			"CL$" | "CLP" => Currency::Clp,
			"CO$" | "COP" => Currency::Cop,
			"AR$" | "ARS" => Currency::Ars,
			"R$" | "BRL" => Currency::Brl,
			"US$" | "USD" | "$" => Currency::Usd,
			"JP¥" | "JP￥" | "JPY" | "¥" | "￥" => Currency::Jpy,
			"CN¥" | "CN￥" | "CNY" | "RMB" => Currency::Cny,
			"TH฿" | "THB" | "฿" => Currency::Thb,
			"KRW" | "₩" => Currency::Krw,
			"RM" | "MYR" => Currency::Myr,
			"RP" | "IDR" => Currency::Idr,
			"PHP" | "₱" => Currency::Php,
			"INR" | "₹" => Currency::Inr,
			"EUR" | "€" => Currency::Eur,
			"GBP" | "£" => Currency::Gbp,
			"CHF" => Currency::Chf,
			"RUB" | "₽" => Currency::Rub,
			"TRY" | "₺" => Currency::Try,
			"ZŁ" | "PLN" => Currency::Pln,
			"SEK" => Currency::Sek,
			"NOK" => Currency::Nok,
			"DKK" => Currency::Dkk,
			"KČ" | "CZK" => Currency::Czk,
			"FT" | "HUF" => Currency::Huf,
			"ILS" | "₪" => Currency::Ils,
			"ZAR" => Currency::Zar,
			"AED" => Currency::Aed,
			"SAR" => Currency::Sar,
			"S/" | "PEN" => Currency::Pen,
			"UAH" | "₴" => Currency::Uah,
			_ => Currency::Other(clean),
		}
	}

	fn parse_number(raw: &str, zero_decimal: bool) -> Option<(u64, Option<String>)> {
		let compact: String =
			raw.chars().filter(|ch| ch.is_ascii_digit() || matches!(ch, '.' | ',')).collect();
		if compact.is_empty() {
			return None;
		}

		let dot_count = compact.bytes().filter(|&b| b == b'.').count();
		let comma_count = compact.bytes().filter(|&b| b == b',').count();

		let decimal_sep = if dot_count > 0 && comma_count > 0 {
			let last_dot = compact.rfind('.').unwrap_or(0);
			let last_comma = compact.rfind(',').unwrap_or(0);
			let sep = if last_dot > last_comma { '.' } else { ',' };
			let tail_len = compact.len() - last_dot.max(last_comma) - 1;
			if zero_decimal && tail_len == 3 { None } else { Some(sep) }
		} else if dot_count == 1 && comma_count == 0 {
			let pos = compact.find('.').unwrap_or(0);
			let tail_len = compact.len() - pos - 1;
			if tail_len == 3 { None } else { Some('.') }
		} else if comma_count == 1 && dot_count == 0 {
			let pos = compact.find(',').unwrap_or(0);
			let tail_len = compact.len() - pos - 1;
			if tail_len == 3 { None } else { Some(',') }
		} else {
			None
		};

		let (int_part, frac_part) = if let Some(sep) = decimal_sep {
			let pos = compact.rfind(sep)?;
			(&compact[..pos], Some(&compact[pos + 1..]))
		} else {
			(compact.as_str(), None)
		};

		let int_digits: String = int_part.chars().filter(char::is_ascii_digit).collect();
		let integer = if int_digits.is_empty() { 0 } else { int_digits.parse::<u64>().ok()? };

		let fraction = frac_part.and_then(|part| {
			let digits: String = part.chars().filter(char::is_ascii_digit).collect();
			let trimmed = digits.trim_end_matches('0');
			(!trimmed.is_empty()).then(|| trimmed.to_owned())
		});

		Some((integer, fraction))
	}

	fn format_decimal(integer: u64, fraction: Option<&str>, lang: TtsLang) -> String {
		match fraction {
			Some(frac) => match lang {
				TtsLang::Vi => format!("{integer},{frac}"),
				TtsLang::En => format!("{integer}.{frac}"),
			},
			None => integer.to_string(),
		}
	}

	fn speak_vnd(amount: u64, lang: TtsLang) -> String {
		match lang {
			TtsLang::Vi => Self::speak_vnd_vi(amount),
			TtsLang::En => Self::speak_vnd_en(amount),
		}
	}

	fn speak_vnd_vi(amount: u64) -> String {
		if amount >= 1_000_000_000 {
			let billions = amount / 1_000_000_000;
			let rem = amount % 1_000_000_000;
			if rem == 0 {
				return format!("{billions} tỷ đồng");
			}
			let millions = rem / 1_000_000;
			let sub_rem = rem % 1_000_000;
			if sub_rem == 0 {
				return format!("{billions} tỷ {millions} triệu đồng");
			}
			return format!("{billions} tỷ {rem} đồng");
		}
		if amount >= 1_000_000 {
			let millions = amount / 1_000_000;
			let rem = amount % 1_000_000;
			if rem == 0 {
				return format!("{millions} triệu đồng");
			}
			if rem.is_multiple_of(1_000) {
				let thousands = rem / 1_000;
				return format!("{millions} triệu {thousands} nghìn đồng");
			}
			return format!("{millions} triệu {rem} đồng");
		}
		if amount >= 1_000 {
			let thousands = amount / 1_000;
			let rem = amount % 1_000;
			if rem == 0 {
				return format!("{thousands} nghìn đồng");
			}
			return format!("{thousands} nghìn {rem} đồng");
		}
		format!("{amount} đồng")
	}

	fn speak_vnd_en(amount: u64) -> String {
		if amount >= 1_000_000_000 {
			let billions = amount / 1_000_000_000;
			let rem = amount % 1_000_000_000;
			if rem == 0 {
				return format!("{billions} billion dong");
			}
			if rem.is_multiple_of(100_000_000) {
				return format!("{billions}.{} billion dong", rem / 100_000_000);
			}
			return format!("{amount} dong");
		}
		if amount >= 1_000_000 {
			let millions = amount / 1_000_000;
			let rem = amount % 1_000_000;
			if rem == 0 {
				return format!("{millions} million dong");
			}
			if rem.is_multiple_of(100_000) {
				return format!("{millions}.{} million dong", rem / 100_000);
			}
			if rem.is_multiple_of(10_000) {
				let frac = format!("{:02}", rem / 10_000);
				let frac = frac.trim_end_matches('0');
				return format!("{millions}.{frac} million dong");
			}
			if rem.is_multiple_of(1_000) {
				return format!("{millions} million {} thousand dong", rem / 1_000);
			}
			return format!("{amount} dong");
		}
		if amount >= 1_000 {
			let thousands = amount / 1_000;
			let rem = amount % 1_000;
			if rem == 0 {
				return format!("{thousands} thousand dong");
			}
			return format!("{thousands} thousand {rem} dong");
		}
		format!("{amount} dong")
	}
}

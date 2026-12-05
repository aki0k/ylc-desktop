import { DEFAULT_READER_SETTINGS, readerPrefsPatch, type ReaderPrefs } from "@/entries/reader/reader-settings";
import type { SelectOption } from "@/components/CustomSelect";
import type { I18nKey, I18nParams } from "@/i18n";
import { OVERLAY_SIZE } from "@/shared/overlay-settings";
import type {
  AppPrefs,
  Lang,
  ModerationAction,
  ModerationListsPayload,
  ModerationReason,
  ModerationSettingsPayload,
  OverlayPrefs,
  TextSpan,
  TtsRules,
} from "@/types/api";

export type TranslateFn = (key: I18nKey, params?: I18nParams) => string;

export const DEFAULT_OVERLAY_PREFS: OverlayPrefs = {
  max: OVERLAY_SIZE.max.default,
  fade: 0,
  avatar: true,
  badges: true,
  align: "left",
  only: "all",
  hide_commands: true,
  celebrate: true,
  theme: "default",
  layout: "small",
};

export const DEFAULT_TTS_RULES: TtsRules = {
  enabled: true,
  lang: "vi",
  provider: "google_translate",
  fallback_to_translate: true,
  voice: "vi-VN-Standard-A",
  read_super_chat: true,
  read_gift_purchase: true,
  min_amount_vnd: 20000,
  max_message_chars: 150,
  volume: 0.9,
  rate: 1.0,
  super_chat_template: "{name} donate {amount}. {message}",
  gift_template: "{name} tặng {count} gói hội viên",
  blocked_words: [],
};

export const DEFAULT_PREFS: AppPrefs = {
  lang: "vi",
  last_url: "",
  port: 7878,
  open_browser_on_start: true,
  auto_reconnect: true,
  overlay: DEFAULT_OVERLAY_PREFS,
  reader: readerPrefsPatch(DEFAULT_READER_SETTINGS) as ReaderPrefs,
  tts: DEFAULT_TTS_RULES,
  has_cloud_api_key: false,
  cloud_api_key_masked: null,
  config_path: "",
  tts_last_error: null,
  ml_status: {
    available: false,
    model_name: "Horizon-Labs/multilingual-toxicity-small",
    model_version: "ModernBERT · int8 ONNX",
    reason: null,
  },
};

export const DEFAULT_MODERATION_SETTINGS: ModerationSettingsPayload = {
  enabled: true,
  enable_vi_profanity: true,
  enable_en_profanity: true,
  enable_allowlist: true,
  enable_denylist: true,
  profanity_action: "hide",
  sensitive_mode: "strict",
  topic_groups: {
    leaders: true,
    party_state: true,
  },
  auto_block_sensitive_threshold: 2,
  hide_links: true,
  max_message_chars: 300,
  ml_enabled: true,
  toxicity_flag_threshold: 0.55,
  toxicity_hide_threshold: 0.8,
  sensitive_insult_toxicity_threshold: 0.5,
  overlay_hold_ms: 400,
};

export const DEFAULT_MODERATION_PAYLOAD: ModerationListsPayload = {
  lists: {
    vi_profanity: [],
    en_profanity: [],
    vi_sensitive: [],
    allowlist_vi: [],
    custom: [],
  },
  blocked_users: [],
  settings: DEFAULT_MODERATION_SETTINGS,
};

export interface ParsedTarget {
  kind: "video" | "channel";
  id: string;
}

const VIDEO_ID_RE = /^[A-Za-z0-9_-]{11}$/;
const CHANNEL_ID_RE = /^UC[A-Za-z0-9_-]{22}$/;
const HANDLE_RE = /^@[A-Za-z0-9._-]{3,30}$/;

export const parseYouTubeTarget = (raw: string): ParsedTarget | null => {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  if (VIDEO_ID_RE.test(trimmed)) {
    return { kind: "video", id: trimmed };
  }
  if (CHANNEL_ID_RE.test(trimmed)) {
    return { kind: "channel", id: trimmed };
  }
  if (HANDLE_RE.test(trimmed)) {
    return { kind: "channel", id: trimmed };
  }

  let normalized = trimmed;
  if (!/^https?:\/\//i.test(normalized)) {
    if (/^(?:www\.|m\.|studio\.)?(?:youtube\.com|youtu\.be)\//i.test(normalized)) {
      normalized = `https://${normalized}`;
    } else {
      return null;
    }
  }

  let parsed: URL;
  try {
    parsed = new URL(normalized);
  } catch {
    return null;
  }

  const host = parsed.hostname.toLowerCase().replace(/^www\./, "");
  const segments = parsed.pathname.split("/").filter(Boolean);

  if (host === "youtu.be") {
    const candidate = segments[0] ?? "";
    return VIDEO_ID_RE.test(candidate) ? { kind: "video", id: candidate } : null;
  }

  if (host === "youtube.com" || host === "m.youtube.com" || host === "studio.youtube.com") {
    const vParam = parsed.searchParams.get("v");
    if (vParam && VIDEO_ID_RE.test(vParam)) {
      return { kind: "video", id: vParam };
    }

    const first = segments[0] ?? "";
    const second = segments[1] ?? "";

    if ((first === "live" || first === "shorts" || first === "embed" || first === "video") && VIDEO_ID_RE.test(second)) {
      return { kind: "video", id: second };
    }
    if (first === "channel" && CHANNEL_ID_RE.test(second)) {
      return { kind: "channel", id: second };
    }
    if (HANDLE_RE.test(first)) {
      return { kind: "channel", id: first };
    }
  }

  return null;
};

export const validateCloudApiKeyFormat = (value: string): boolean => {
  const trimmed = value.trim();
  return (
    trimmed.startsWith("AIza") &&
    trimmed.length >= 20 &&
    trimmed.length <= 128 &&
    /^[A-Za-z0-9_-]+$/.test(trimmed)
  );
};

export const copyToClipboard = async (text: string): Promise<boolean> => {
  if (!text) return false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall back to execCommand below.
  }

  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "true");
    area.style.position = "fixed";
    area.style.opacity = "0";
    area.style.pointerEvents = "none";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
};

export const formatVnd = (amount: number, lang: Lang): string => {
  const safe = Number.isFinite(amount) ? Math.max(0, Math.round(amount)) : 0;
  const locale = lang === "vi" ? "vi-VN" : "en-US";
  return `${new Intl.NumberFormat(locale).format(safe)} ₫`;
};

export const buildSampleSentence = (tts: TtsRules): string => {
  const isEn = tts.lang === "en";
  const sampleName = isEn ? "An Nguyen" : "An Nguyễn";
  const sampleAmount = isEn ? "50 thousand dong" : "50 nghìn đồng";
  const rawMessage = isEn
    ? "Great stream today, keep it up!"
    : "Stream hôm nay hay quá, cố lên nha!";
  const maxChars = Math.max(0, Math.round(tts.max_message_chars || 0));
  const message =
    maxChars > 0 && rawMessage.length > maxChars
      ? `${rawMessage.slice(0, maxChars).trimEnd()}…`
      : rawMessage;
  const tpl =
    tts.super_chat_template.trim() ||
    (isEn ? "{name} donated {amount}. {message}" : "{name} donate {amount}. {message}");

  return tpl
    .replaceAll("{name}", sampleName)
    .replaceAll("{amount}", sampleAmount)
    .replaceAll("{message}", message)
    .replaceAll("{count}", "5")
    .trim();
};

export const getCloudVoicePresets = (lang: Lang, uiLang: Lang): SelectOption<string>[] => {
  const female = uiLang === "vi" ? "Nữ" : "Female";
  const male = uiLang === "vi" ? "Nam" : "Male";
  if (lang === "en") {
    return [
      { value: "en-US-Standard-C", label: "en-US-Standard-C", sub: `Standard · ${female}` },
      { value: "en-US-Standard-D", label: "en-US-Standard-D", sub: `Standard · ${male}` },
      { value: "en-US-Wavenet-C", label: "en-US-Wavenet-C", sub: `WaveNet · ${female}` },
      { value: "en-US-Wavenet-D", label: "en-US-Wavenet-D", sub: `WaveNet · ${male}` },
      { value: "en-US-Neural2-C", label: "en-US-Neural2-C", sub: `Neural2 · ${female}` },
      { value: "en-US-Neural2-D", label: "en-US-Neural2-D", sub: `Neural2 · ${male}` },
    ];
  }
  return [
    { value: "vi-VN-Standard-A", label: "vi-VN-Standard-A", sub: `Standard · ${female}` },
    { value: "vi-VN-Standard-B", label: "vi-VN-Standard-B", sub: `Standard · ${male}` },
    { value: "vi-VN-Standard-C", label: "vi-VN-Standard-C", sub: `Standard · ${female}` },
    { value: "vi-VN-Standard-D", label: "vi-VN-Standard-D", sub: `Standard · ${male}` },
    { value: "vi-VN-Wavenet-A", label: "vi-VN-Wavenet-A", sub: `WaveNet · ${female}` },
    { value: "vi-VN-Wavenet-B", label: "vi-VN-Wavenet-B", sub: `WaveNet · ${male}` },
    { value: "vi-VN-Wavenet-C", label: "vi-VN-Wavenet-C", sub: `WaveNet · ${female}` },
    { value: "vi-VN-Wavenet-D", label: "vi-VN-Wavenet-D", sub: `WaveNet · ${male}` },
    { value: "vi-VN-Neural2-A", label: "vi-VN-Neural2-A", sub: `Neural2 · ${female}` },
    { value: "vi-VN-Neural2-D", label: "vi-VN-Neural2-D", sub: `Neural2 · ${male}` },
  ];
};

export const defaultVoiceForLang = (lang: Lang): string =>
  lang === "en" ? "en-US-Standard-C" : "vi-VN-Standard-A";

export const countActiveRules = (lines: readonly string[] | undefined): number => {
  if (!lines) return 0;
  let count = 0;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line || line.startsWith("#") || (line.startsWith("[") && line.endsWith("]"))) {
      continue;
    }
    count += 1;
  }
  return count;
};

export const buildYouTubeStudioBlockedWords = (lists: Record<string, string[]>): string => {
  const keys = ["vi_profanity", "en_profanity", "vi_sensitive", "custom"] as const;
  const seen = new Set<string>();
  const terms: string[] = [];

  for (const key of keys) {
    const lines = lists[key] ?? [];
    for (const raw of lines) {
      const trimmed = raw.trim();
      if (
        !trimmed ||
        trimmed.startsWith("#") ||
        trimmed.startsWith("!") ||
        (trimmed.startsWith("[") && trimmed.endsWith("]")) ||
        (trimmed.startsWith("/") && trimmed.endsWith("/") && trimmed.length > 2)
      ) {
        continue;
      }
      const cleaned = trimmed.startsWith("~") ? trimmed.slice(1).trim() : trimmed;
      if (!cleaned) continue;
      const lower = cleaned.toLowerCase();
      if (seen.has(lower)) continue;
      seen.add(lower);
      terms.push(cleaned);
    }
  }

  return terms.join(", ");
};

export const maskTextWithSpans = (text: string, spans?: TextSpan[]): string => {
  if (!spans || spans.length === 0) return text;
  const sorted = [...spans]
    .filter((s) => s.start >= 0 && s.end > s.start && s.start < text.length)
    .sort((a, b) => a.start - b.start);
  if (sorted.length === 0) return text;

  let out = "";
  let cursor = 0;
  for (const span of sorted) {
    const start = Math.max(cursor, span.start);
    const end = Math.min(text.length, span.end);
    if (start > cursor) {
      out += text.slice(cursor, start);
    }
    if (end > start) {
      out += "•••";
      cursor = end;
    }
  }
  if (cursor < text.length) {
    out += text.slice(cursor);
  }
  return out;
};

export const describeModerationAction = (action: ModerationAction, t: TranslateFn): string => {
  switch (action) {
    case "hide":
      return t("moderation.action_hide");
    case "mask":
      return t("moderation.action_mask");
    case "flag":
      return t("moderation.action_flag");
    default:
      return t("moderation.action_allow");
  }
};

export const describeModerationReason = (
  reason: ModerationReason | null | undefined,
  t: TranslateFn,
): string => {
  if (!reason) return t("moderation.reason_allow");
  switch (reason.kind) {
    case "profanity":
      return t("moderation.reason_profanity");
    case "blocked_user":
      return t("moderation.reason_blocked");
    case "sensitive":
      if (reason.insult) return t("moderation.reason_sensitive_insult");
      return reason.group === "leaders"
        ? t("moderation.reason_sensitive_leaders")
        : t("moderation.reason_sensitive_party_state");
    case "spam":
      return reason.spam_kind === "link"
        ? t("moderation.reason_spam_link")
        : t("moderation.reason_spam_long_text");
    case "toxicity":
      return t("moderation.reason_toxicity");
  }
};

export const normalizePrefs = (raw: Partial<AppPrefs> | null | undefined): AppPrefs => ({
  ...DEFAULT_PREFS,
  ...raw,
  overlay: {
    ...DEFAULT_OVERLAY_PREFS,
    ...raw?.overlay,
  },
  tts: {
    ...DEFAULT_TTS_RULES,
    ...raw?.tts,
    blocked_words: Array.isArray(raw?.tts?.blocked_words) ? raw.tts.blocked_words : [],
  },
  ml_status: {
    ...DEFAULT_PREFS.ml_status,
    ...raw?.ml_status,
  },
});

export const normalizeModerationPayload = (
  raw: Partial<ModerationListsPayload> | null | undefined,
): ModerationListsPayload => ({
  lists: {
    vi_profanity: raw?.lists?.vi_profanity ?? [],
    en_profanity: raw?.lists?.en_profanity ?? [],
    vi_sensitive: raw?.lists?.vi_sensitive ?? [],
    allowlist_vi: raw?.lists?.allowlist_vi ?? [],
    custom: raw?.lists?.custom ?? [],
  },
  blocked_users: Array.isArray(raw?.blocked_users) ? raw.blocked_users : [],
  blocked_user_records: raw?.blocked_user_records ?? [],
  session_blocked_users: raw?.session_blocked_users ?? [],
  settings: {
    ...DEFAULT_MODERATION_SETTINGS,
    ...raw?.settings,
    topic_groups: {
      leaders: raw?.settings?.topic_groups?.leaders ?? DEFAULT_MODERATION_SETTINGS.topic_groups.leaders,
      party_state:
        raw?.settings?.topic_groups?.party_state ?? DEFAULT_MODERATION_SETTINGS.topic_groups.party_state,
    },
  },
});

import type { ReaderPrefs } from "@/entries/reader/reader-settings";

// Shared strict TypeScript types matching ylc-core, ylc-server, ylc-moderation, ylc-tts, and apps/ylc.

export type Role = "owner" | "moderator" | "verified" | "member";

export interface ImageRef {
  url: string;
  alt?: string | null;
}

export interface MemberBadge {
  image?: ImageRef | null;
  label: string;
  months?: number | null;
}

export interface Author {
  name: string;
  channel_id?: string | null;
  avatar?: ImageRef | null;
  roles: Role[];
  member?: MemberBadge | null;
}

export type MessagePart =
  | { text: string }
  | { emoji: string }
  | { custom: ImageRef };

export type ModerationAction = "allow" | "mask" | "hide" | "flag";
export type TopicGroup = "leaders" | "party_state";
export type SpamKind = "link" | "long_text";

export type ModerationReason =
  | { kind: "profanity" }
  | { kind: "blocked_user" }
  | { kind: "sensitive"; group: TopicGroup; insult: boolean }
  | { kind: "spam"; spam_kind: SpamKind }
  | { kind: "toxicity" };

export interface TextSpan {
  start: number;
  end: number;
}

export interface ModerationVerdict {
  action: ModerationAction;
  reason: ModerationReason;
  spans?: TextSpan[];
  score?: number | null;
}

export interface PaidColors {
  header?: string | null;
  body?: string | null;
  text?: string | null;
  header_text?: string | null;
}

export type PaidTier = 1 | 2 | 3 | 4 | 5 | 6 | 7;

export interface StreamInfo {
  video_id: string;
  title?: string | null;
  channel?: string | null;
}

export type SessionState =
  | { state: "idle" }
  | { state: "connecting" }
  | { state: "live"; info: StreamInfo }
  | { state: "reconnecting"; attempt: number }
  | { state: "ended" }
  | { state: "failed"; reason: string };

export interface ChatMessageEvent {
  kind: "message";
  id: string;
  author: Author;
  t?: number | null;
  parts: MessagePart[];
  moderation?: ModerationVerdict | null;
}

export interface SuperChatEvent {
  kind: "super_chat";
  id: string;
  author: Author;
  t?: number | null;
  parts: MessagePart[];
  amount: string;
  colors: PaidColors;
  tier?: PaidTier | null;
  moderation?: ModerationVerdict | null;
}

export interface SuperStickerEvent {
  kind: "super_sticker";
  id: string;
  author: Author;
  t?: number | null;
  sticker: ImageRef;
  amount: string;
  colors: PaidColors;
  tier?: PaidTier | null;
}

export type MembershipEvent = {
  kind: "membership";
  id: string;
  author: Author;
  t?: number | null;
  headline: string;
  label?: string | null;
  moderation?: ModerationVerdict | null;
} & (
  | { variant: "new_member" }
  | { variant: "milestone"; months?: number | null; parts: MessagePart[] }
  | { variant: "gift_purchase"; count?: number | null }
  | { variant: "gift_redeemed"; from?: string | null }
);

export interface RemovedEvent {
  kind: "removed";
  id: string;
}

export interface ModeratedEvent {
  kind: "moderated";
  id: string;
  verdict: ModerationVerdict;
}

export interface StatusEvent {
  kind: "status";
  state: SessionState["state"];
  info?: StreamInfo;
  attempt?: number;
  reason?: string;
}

export type ChatEvent =
  | ChatMessageEvent
  | SuperChatEvent
  | SuperStickerEvent
  | MembershipEvent
  | RemovedEvent
  | ModeratedEvent
  | StatusEvent;

export interface SequencedEvent {
  session: string;
  seq: number;
  t: number;
  event: ChatEvent;
}

export interface TtsCue {
  id: string;
  event_id: string;
  session: string;
  url: string;
}

export interface ResyncPayload {
  session: string;
  oldest_t: number | null;
  newest_t: number | null;
  oldest_seq: number | null;
  newest_seq: number | null;
  high_water_seq: number;
}

export interface HubMetrics {
  captured: number;
  evicted_age: number;
  evicted_count: number;
  evicted_bytes: number;
  rejected_events: number;
  upstream_errors: number;
  capture_gaps: number;
  subscriber_lags: number;
  retained_entries: number;
  retained_bytes: number;
  active_sse: number;
  active_history: number;
}

export interface SessionSnapshot {
  app: string;
  session: string;
  state: SessionState;
  stopping: boolean;
  metrics: HubMetrics;
}

export interface DensityBucket {
  start_t: number;
  end_t: number;
  count: number;
}

export type HighlightKind = "super_chat" | "super_sticker" | "membership";

export interface HighlightMarker {
  seq: number;
  t: number;
  id: string;
  kind: HighlightKind;
  amount?: string;
  tier?: PaidTier;
  author: string;
}

export interface HistoryBounds {
  session: string;
  frozen: boolean;
  oldest_t: number | null;
  newest_t: number | null;
  oldest_seq: number | null;
  newest_seq: number | null;
  high_water_seq: number;
  buckets: DensityBucket[];
  markers: HighlightMarker[];
}

export interface HistoryPage {
  session: string;
  items: SequencedEvent[];
  oldest_t: number | null;
  newest_t: number | null;
  oldest_seq: number | null;
  newest_seq: number | null;
  high_water_seq: number;
  next_cursor: string | null;
}

export interface RevealResponse {
  session: string;
  id: string;
  text: string;
}

export interface ApiErrorPayload {
  code: string;
  params?: Record<string, string | number | boolean | null | undefined>;
}

export type Lang = "vi" | "en";
export type OverlayAlign = "left" | "right";
export type OverlayOnly = "all" | "members" | "paid";
export type OverlayTheme = "default" | "dark" | "high-contrast";

export type OverlayLayout = "small" | "big";

export interface OverlayPrefs {
  max: number;
  fade: number;
  avatar: boolean;
  badges: boolean;
  align: OverlayAlign;
  only: OverlayOnly;
  hide_commands: boolean;
  celebrate: boolean;
  theme: OverlayTheme;
  layout: OverlayLayout;
}

export type TtsProviderChoice = "google_translate" | "google_cloud";

export interface TtsRules {
  enabled: boolean;
  lang: Lang;
  provider: TtsProviderChoice;
  fallback_to_translate: boolean;
  voice: string;
  read_super_chat: boolean;
  read_gift_purchase: boolean;
  min_amount_vnd: number;
  max_message_chars: number;
  volume: number;
  rate: number;
  super_chat_template: string;
  gift_template: string;
  blocked_words: string[];
}

export interface MlStatus {
  available: boolean;
  model_name: string;
  model_version: string;
  reason?: string | null;
}

export interface AppPrefs {
  lang: Lang;
  last_url: string;
  port: number;
  open_browser_on_start: boolean;
  auto_reconnect: boolean;
  overlay: OverlayPrefs;
  reader: ReaderPrefs;
  tts: TtsRules;
  has_cloud_api_key: boolean;
  cloud_api_key_masked: string | null;
  config_path: string;
  tts_last_error: string | null;
  ml_status: MlStatus;
}

export interface PrefsUpdatePayload {
  lang?: Lang;
  last_url?: string;
  port?: number;
  open_browser_on_start?: boolean;
  auto_reconnect?: boolean;
  overlay?: Partial<OverlayPrefs>;
  reader?: Partial<ReaderPrefs>;
  tts?: Partial<TtsRules>;
  cloud_api_key?: string;
}

export type SensitiveTopicMode = "off" | "block_insults" | "strict";

export interface ModerationSettingsPayload {
  enabled: boolean;
  enable_vi_profanity: boolean;
  enable_en_profanity: boolean;
  enable_allowlist: boolean;
  enable_denylist: boolean;
  profanity_action: ModerationAction;
  sensitive_mode: SensitiveTopicMode;
  topic_groups: {
    leaders: boolean;
    party_state: boolean;
  };
  auto_block_sensitive_threshold: number;
  hide_links: boolean;
  max_message_chars: number;
  ml_enabled: boolean;
  toxicity_flag_threshold: number;
  toxicity_hide_threshold: number;
  sensitive_insult_toxicity_threshold: number;
  overlay_hold_ms: number;
}

export interface ModerationListsPayload {
  lists: Record<string, string[]>;
  blocked_users: string[];
  blocked_user_records?: BlockedUserRecord[];
  session_blocked_users?: string[];
  settings: ModerationSettingsPayload;
}

export interface ModerationTestResult {
  verdict: ModerationVerdict | null;
}

export interface BlockUserResponse {
  channel_id: string;
  added: boolean;
}

export interface BlockedUserRecord {
  channel_id: string;
  author_name: string | null;
  reason: string | null;
  last_message: string | null;
  blocked_at: number;
  updated_at: number;
}

export interface ModerationLogEntry {
  id: number;
  message_id: string | null;
  channel_id: string | null;
  author_name: string;
  message_text: string;
  action: "hide" | "mask" | "auto_block";
  reason_kind: string;
  reason_detail: string | null;
  created_at: number;
}

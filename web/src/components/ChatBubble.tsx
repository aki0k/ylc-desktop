import { useState, type CSSProperties, type ReactNode } from "react";
import type {
  Author,
  ChatEvent,
  MemberBadge,
  MessagePart,
  ModerationReason,
  ModerationVerdict,
  PaidTier,
} from "@/types/api";
import { useI18n, type I18nKey } from "@/i18n";

export const COLORS = {
  owner: "#E53935",
  moderator: "#3D5AFE",
  verified: "#5F6368",
  m1: "#12A150",
  m2: "#7C4DFF",
  m3: "#00A3C4",
  mem: "#12A150",
  tts: "#FF7A1A",
} as const;

const TIER_FALLBACK: Record<PaidTier, { header: string; body: string; text: string }> = {
  1: { header: "#1565C0", body: "#1E88E5", text: "#FFFFFF" },
  2: { header: "#00B8D4", body: "#00E5FF", text: "#0B1A1F" },
  3: { header: "#00BFA5", body: "#1DE9B6", text: "#08201B" },
  4: { header: "#FFB300", body: "#FFCA28", text: "#231A00" },
  5: { header: "#E65100", body: "#F57C00", text: "#FFFFFF" },
  6: { header: "#C2185B", body: "#E91E63", text: "#FFFFFF" },
  7: { header: "#D00000", body: "#E62117", text: "#FFFFFF" },
};

const AVATAR_PALETTE = [
  "#7E57C2", "#F06292", "#FF7043", "#26A69A", "#5C6BC0",
  "#8D6E63", "#29B6F6", "#EF5350", "#66BB6A", "#AB47BC",
  "#FFA726", "#EC407A",
];

const GLYPHS = {
  crown: "M2.5 8.2 7.2 12 12 4.2 16.8 12l4.7-3.8-2.1 11.3H4.6z M4.8 20.6h14.4v2H4.8z",
  wrench: "M22.6 18.9 13.3 9.6c.9-2.4.4-5.1-1.6-7.1C9.7.6 6.8.1 4.4 1.2L8.8 5.6 5.7 8.7 1.2 4.3C0 6.7.6 9.7 2.6 11.6c1.9 1.9 4.7 2.5 7.1 1.6l9.3 9.3c.4.4 1 .4 1.4 0l2.2-2.2c.4-.4.4-1.1 0-1.4z",
  sprout: "M10.8 12h2.4v10h-2.4z M12 13.2C5.6 13.2 3.8 8.6 3.8 5 9 5 12 7.8 12 13.2z M12 11c6.4 0 8.2-4.4 8.2-7.6C15 3.4 12 6 12 11z",
  star: "M12 1.8l3.1 6.6 7.2.8-5.3 4.9 1.5 7.1L12 17.6l-6.5 3.6 1.5-7.1L1.7 9.2l7.2-.8z",
  gem: "M6.2 3h11.6l4.4 6.2L12 21.6 1.8 9.2z M8.2 9.2 12 18l3.8-8.8z",
  gift: "M3 9.5A1.5 1.5 0 0 1 4.5 8h15A1.5 1.5 0 0 1 21 9.5V12H3zM4.5 13.5h6.5V21H6a1.5 1.5 0 0 1-1.5-1.5zM13 13.5h6.5v6A1.5 1.5 0 0 1 18 21h-5zM11 8h2v4h-2zM12 8C10.5 4.5 6.5 3.8 6.5 6.2 6.5 7.8 9 8 12 8zm0 0c1.5-3.5 5.5-4.2 5.5-1.8C17.5 7.8 15 8 12 8z",
  cake: "M11 6h2v4h-2zM12 1.8c.9 1.3 1.6 2 1.6 2.9a1.6 1.6 0 0 1-3.2 0c0-.9.7-1.6 1.6-2.9zM4 12a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v2.2c-1.3 0-1.3 1-2.7 1s-1.3-1-2.6-1-1.4 1-2.7 1-1.3-1-2.7-1-1.3 1-2.6 1S5.3 14.2 4 14.2zM4 16.2c1.3 0 1.3 1 2.7 1s1.3-1 2.6-1 1.4 1 2.7 1 1.3-1 2.7-1 1.3 1 2.6 1 1.4-1 2.7-1V20a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1z",
  party: "M2.5 21.5 8 6l10 10zM14 3.5l1.6-1.6 1.4 1.4L15.4 5zM18.6 7.6l3-1 .6 1.9-3 1zM16.5 2.2l1.9.6-.8 2.6-1.9-.6zM11.5 4.3c1.1-1 1-2.3.2-3.1l1.4-1.2c1.4 1.4 1.4 3.6-.2 5.3z",
  speaker: "M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 8v8a4.5 4.5 0 0 0 2.5-4zM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6z",
} as const;

export type GlyphName = keyof typeof GLYPHS | "check";

export const isSafeImageUrl = (url: string | null | undefined): url is string =>
  Boolean(url && (url.startsWith("https://") || url.startsWith("http://") || url.startsWith("/")));

const hashColor = (name: string): string => {
  let h = 2166136261;
  for (let i = 0; i < name.length; i++) {
    h ^= name.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return AVATAR_PALETTE[Math.abs(h) % AVATAR_PALETTE.length] ?? "#7E57C2";
};

const initialOf = (name: string): string => {
  const clean = name.replace(/^@+/, "").trim();
  return (clean[0] ?? "?").toUpperCase();
};

export const primaryRole = (author: Author): "owner" | "moderator" | "verified" | "viewer" => {
  if (author.roles.includes("owner")) return "owner";
  if (author.roles.includes("moderator")) return "moderator";
  if (author.roles.includes("verified")) return "verified";
  return "viewer";
};

export const moderationReasonKey = (reason: ModerationReason): I18nKey => {
  switch (reason.kind) {
    case "profanity":
      return "chat.hidden_reason_profanity";
    case "blocked_user":
      return "chat.hidden_reason_blocked";
    case "sensitive":
      return reason.insult ? "chat.hidden_reason_insult" : "chat.hidden_reason_political";
    case "spam":
      return reason.spam_kind === "link"
        ? "chat.hidden_reason_spam_link"
        : "chat.hidden_reason_spam_long_text";
    case "toxicity":
      return "chat.hidden_reason_toxicity";
  }
};

export const GlyphToken = ({
  glyph,
  fill,
  title,
  extraClass,
  ink = "#fff",
}: {
  glyph: GlyphName;
  fill: string;
  title: string;
  extraClass?: string;
  ink?: string;
}) => (
  <span
    className={`ytok${extraClass ? ` ${extraClass}` : ""}`}
    title={title}
    role="img"
    aria-label={title}
  >
    <svg viewBox="0 0 36 36" aria-hidden="true">
      <circle cx="18" cy="18" r="16.5" fill={fill} stroke="#fff" strokeWidth="3" />
      {glyph === "check" ? (
        <path
          d="M11.5 18.5 16 23 24.5 13.5"
          fill="none"
          stroke={ink}
          strokeWidth="3.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      ) : (
        <path
          transform="translate(7.5 7.5) scale(.875)"
          d={GLYPHS[glyph]}
          fill={ink}
          fillRule="evenodd"
        />
      )}
    </svg>
  </span>
);

const MemberToken = ({ member }: { member: MemberBadge }) => {
  const [imgFailed, setImgFailed] = useState(false);
  if (!imgFailed && isSafeImageUrl(member.image?.url)) {
    return (
      <span className="ytok ytok-img" title={member.label} role="img" aria-label={member.label}>
        <img src={member.image.url} alt="" onError={() => setImgFailed(true)} />
      </span>
    );
  }
  const months = member.months ?? 1;
  const [glyph, color]: [GlyphName, string] =
    months >= 12 ? ["gem", COLORS.m3] : months >= 6 ? ["star", COLORS.m2] : ["sprout", COLORS.m1];
  return <GlyphToken glyph={glyph} fill={color} title={member.label} />;
};

const AvatarView = ({ author }: { author: Author }) => {
  const [failed, setFailed] = useState(false);
  const bg = hashColor(author.name);
  const style = { "--av": bg } as CSSProperties;

  if (!failed && isSafeImageUrl(author.avatar?.url)) {
    return (
      <span className="ylc-avatar" style={style} aria-hidden="true">
        <img src={author.avatar.url} alt="" loading="lazy" onError={() => setFailed(true)} />
      </span>
    );
  }

  return (
    <span className="ylc-avatar" style={style} aria-hidden="true">
      {initialOf(author.name)}
    </span>
  );
};

const maskPlainText = (raw: string, verdict: ModerationVerdict): ReactNode[] => {
  const spans = verdict.spans ?? [];
  if (spans.length === 0) {
    return [<span key="m-all" className="b-mask">•••</span>];
  }
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const bytes = encoder.encode(raw);
  const sorted = [...spans]
    .filter((s) => s.start >= 0 && s.end > s.start && s.start < bytes.length)
    .sort((a, b) => a.start - b.start);

  if (sorted.length === 0) {
    return [<span key="m-all" className="b-mask">•••</span>];
  }

  const out: ReactNode[] = [];
  let cursor = 0;
  for (let i = 0; i < sorted.length; i++) {
    const span = sorted[i]!;
    const start = Math.max(cursor, span.start);
    const end = Math.min(bytes.length, span.end);
    if (start > cursor) {
      out.push(decoder.decode(bytes.slice(cursor, start)));
    }
    if (end > start) {
      out.push(
        <span key={`m-${i}`} className="b-mask">
          •••
        </span>,
      );
      cursor = end;
    }
  }
  if (cursor < bytes.length) {
    out.push(decoder.decode(bytes.slice(cursor)));
  }
  return out;
};

const highlightText = (text: string, keywords: readonly string[], keyPrefix: string): ReactNode => {
  if (keywords.length === 0) return text;
  const escaped = keywords
    .map((k) => k.trim())
    .filter(Boolean)
    .map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (escaped.length === 0) return text;
  const re = new RegExp(`(${escaped.join("|")})`, "gi");
  const segments = text.split(re);
  if (segments.length <= 1) return text;
  return segments.map((seg, i) =>
    i % 2 === 1 ? <mark key={`${keyPrefix}-hl-${i}`}>{seg}</mark> : seg,
  );
};

const MessagePartsView = ({
  parts,
  moderation,
  className,
  highlightKeywords = [],
}: {
  parts: readonly MessagePart[];
  moderation?: ModerationVerdict | null;
  className?: string;
  highlightKeywords?: readonly string[];
}) => {
  if (moderation?.action === "mask") {
    const plain = parts
      .map((p) => ("text" in p ? p.text : "emoji" in p ? p.emoji : ""))
      .join("");
    return (
      <span className={className ?? "ylc-text"} translate="no">
        {maskPlainText(plain, moderation)}
      </span>
    );
  }

  return (
    <span className={className ?? "ylc-text"} translate="no">
      {parts.map((part, idx) => {
        if ("text" in part) {
          return (
            <span key={idx}>{highlightText(part.text, highlightKeywords, `p-${idx}`)}</span>
          );
        }
        if ("emoji" in part) {
          return <span key={idx}>{part.emoji}</span>;
        }
        if (isSafeImageUrl(part.custom.url)) {
          return (
            <img
              key={idx}
              className="ylc-custom"
              src={part.custom.url}
              alt={part.custom.alt ?? ""}
              title={part.custom.alt ?? ""}
              loading="lazy"
            />
          );
        }
        return <span key={idx}>{part.custom.alt ?? ""}</span>;
      })}
    </span>
  );
};

export interface ChatBubbleProps {
  event: Exclude<ChatEvent, { kind: "removed" } | { kind: "moderated" } | { kind: "status" }>;
  mode: "overlay" | "reader";
  speaking?: boolean;
  removed?: boolean;
  entering?: boolean;
  leaving?: boolean;
  repeatCount?: number;
  highlightKeywords?: readonly string[];
  revealedText?: string | null;
  onReveal?: (id: string) => void;
  onBlockUser?: (channelId: string, name: string) => void;
}

export const ChatBubble = ({
  event,
  mode,
  speaking = false,
  removed = false,
  entering = false,
  leaving = false,
  repeatCount = 1,
  highlightKeywords = [],
  revealedText,
  onReveal,
  onBlockUser,
}: ChatBubbleProps) => {
  const { t } = useI18n();
  const moderation = "moderation" in event ? event.moderation : null;
  const isPaid = event.kind === "super_chat" || event.kind === "super_sticker";
  const isHidden = !isPaid && moderation?.action === "hide";
  const isFlagged = moderation?.action === "flag";

  if (mode === "overlay" && isHidden) {
    return null;
  }

  const role = primaryRole(event.author);
  const isMember = Boolean(event.author.member || event.author.roles.includes("member"));
  const classes = [
    "b-row",
    `role-${role}`,
    isMember ? "is-member" : "",
    speaking ? "speaking" : "",
    isPaid ? "paid" : "",
    event.kind === "membership" && event.variant === "gift_redeemed" ? "redeem" : "",
    event.kind === "membership" && event.variant !== "gift_redeemed" ? "mem" : "",
    removed ? "removed" : "",
    isHidden ? "moderated-hidden" : "",
    isFlagged ? "moderated-flagged" : "",
    entering ? "ylc-enter" : "",
    leaving ? "ylc-leave" : "",
  ]
    .filter(Boolean)
    .join(" ");

  let paidStyle: CSSProperties | undefined;
  if (isPaid) {
    const fb = TIER_FALLBACK[event.tier ?? 1];
    paidStyle = {
      "--sc-h": event.colors.header ?? fb.header,
      "--sc-b": event.colors.body ?? fb.body,
      "--sc-t": event.colors.text ?? fb.text,
      "--sc-ht": event.colors.header_text ?? event.colors.text ?? fb.text,
    } as CSSProperties;
  }

  return (
    <div className={classes} data-id={event.id} style={paidStyle} translate="no">
      <AvatarView author={event.author} />
      <div className="b-body">
        <span className="b-handle">
          <span className="b-handle-name" title={event.author.name}>{event.author.name}</span>
          {role === "owner" ? <GlyphToken glyph="crown" fill={COLORS.owner} title={t("chat.owner")} /> : null}
          {role === "moderator" ? (
            <GlyphToken glyph="wrench" fill={COLORS.moderator} title={t("chat.moderator")} />
          ) : null}
          {role === "verified" ? (
            <GlyphToken glyph="check" fill={COLORS.verified} title={t("chat.verified")} />
          ) : null}
          {event.author.member ? <MemberToken member={event.author.member} /> : null}
          {speaking ? (
            <GlyphToken glyph="speaker" fill={COLORS.tts} title={t("chat.speaking")} extraClass="tts" />
          ) : null}
        </span>

        <div className="b-bubble">
          {removed ? (
            <span className="b-removed" translate="yes">
              {t("chat.removed")}
            </span>
          ) : isHidden && moderation ? (
            <div className="b-mod-stub" translate="yes">
              <span className="b-mod-reason">
                {t("chat.hidden_stub", { reason: t(moderationReasonKey(moderation.reason)) })}
              </span>
              <div className="b-mod-actions">
                {onReveal ? (
                  <button type="button" className="b-mod-btn" onClick={() => onReveal(event.id)}>
                    {revealedText ? t("chat.hide_again") : t("chat.reveal")}
                  </button>
                ) : null}
                {onBlockUser && event.author.channel_id ? (
                  <button
                    type="button"
                    className="b-mod-btn danger"
                    onClick={() => onBlockUser(event.author.channel_id!, event.author.name)}
                  >
                    {t("chat.block_user")}
                  </button>
                ) : null}
              </div>
              {revealedText ? (
                <div className="b-mod-revealed" translate="no">
                  {revealedText}
                </div>
              ) : null}
            </div>
          ) : event.kind === "message" ? (
            <>
              <MessagePartsView
                parts={event.parts}
                moderation={moderation}
                highlightKeywords={highlightKeywords}
              />
              {repeatCount > 1 ? <span className="dup">×{repeatCount}</span> : null}
              {mode === "reader" && isFlagged && moderation ? (
                <span className="b-flag-tag" translate="yes">
                  {t("chat.flagged_badge")} · {t(moderationReasonKey(moderation.reason))}
                </span>
              ) : null}
            </>
          ) : event.kind === "super_chat" ? (
            <>
              <span className="b-amount">{event.amount}</span>
              {event.parts.length > 0 ? (
                <MessagePartsView
                  parts={event.parts}
                  moderation={moderation}
                  highlightKeywords={highlightKeywords}
                />
              ) : null}
            </>
          ) : event.kind === "super_sticker" ? (
            <div className="b-sticker">
              {isSafeImageUrl(event.sticker.url) ? (
                <img
                  className="ylc-sticker"
                  src={event.sticker.url}
                  alt={event.sticker.alt ?? ""}
                  loading="lazy"
                />
              ) : null}
              <span className="b-amount">{event.amount}</span>
            </div>
          ) : event.variant === "gift_redeemed" ? (
            <div className="b-redeem">
              <GlyphToken glyph="gift" fill={COLORS.mem} title={t("chat.gift_received")} />
              <span>{event.headline}</span>
            </div>
          ) : (
            <>
              <div className="b-mem-head">
                {event.variant === "gift_purchase" ? (
                  <>
                    <GlyphToken glyph="gift" fill="#fff" ink={COLORS.mem} title={t("chat.gift_purchase")} />
                    <span className="b-gift-count">×{event.count ?? 1}</span>
                    <span translate="yes">
                      {event.label
                        ? t("chat.memberships_label", { label: event.label })
                        : event.headline}
                    </span>
                  </>
                ) : (
                  <>
                    <GlyphToken
                      glyph={event.variant === "milestone" ? "cake" : "party"}
                      fill="#fff"
                      ink={COLORS.mem}
                      title={event.variant === "milestone" ? t("chat.milestone") : t("chat.new_member")}
                    />
                    <span>{event.headline}</span>
                  </>
                )}
              </div>
              {event.variant === "milestone" && event.parts.length > 0 ? (
                <MessagePartsView
                  parts={event.parts}
                  moderation={moderation}
                  className="b-mem-msg"
                  highlightKeywords={highlightKeywords}
                />
              ) : null}
            </>
          )}
        </div>
      </div>
    </div>
  );
};

export const PinnedCard = ({
  event,
  speaking = false,
  onClick,
}: {
  event: Extract<ChatEvent, { kind: "super_chat" } | { kind: "super_sticker" } | { kind: "membership" }>;
  speaking?: boolean;
  onClick?: () => void;
}) => {
  const { t } = useI18n();
  let style: CSSProperties | undefined;
  let badge = "";

  if (event.kind === "super_chat" || event.kind === "super_sticker") {
    const fb = TIER_FALLBACK[event.tier ?? 1];
    style = {
      "--pin-b": event.colors.body ?? fb.body,
      "--pin-t": event.colors.text ?? fb.text,
    } as CSSProperties;
    badge = event.amount;
  } else {
    style = { "--pin-b": COLORS.mem, "--pin-t": "#FFFFFF" } as CSSProperties;
    if (event.variant === "gift_purchase") {
      badge = t("chat.gift_count_short", { n: event.count ?? 1 });
    } else if (event.variant === "milestone") {
      badge = event.months ? t("chat.months_short", { n: event.months }) : t("chat.milestone");
    } else if (event.variant === "new_member") {
      badge = t("chat.new_member");
    } else {
      badge = t("chat.gift_received_short");
    }
  }

  const parts =
    event.kind === "super_chat"
      ? event.parts
      : event.kind === "membership" && event.variant === "milestone"
        ? event.parts
        : [];
  const moderation = "moderation" in event ? event.moderation : null;
  const plain =
    moderation?.action === "mask"
      ? "•••"
      : parts.map((p) => ("text" in p ? p.text : "emoji" in p ? p.emoji : "")).join("").trim();

  return (
    <div
      className="pin"
      data-id={event.id}
      style={style}
      onClick={onClick}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onClick?.();
        }
      }}
    >
      <div className="pin-top">
        <b>{badge}</b>
        {speaking ? (
          <GlyphToken glyph="speaker" fill={COLORS.tts} title={t("chat.speaking")} extraClass="tts" />
        ) : null}
      </div>
      <span className="pin-who" translate="no">
        {event.author.name}
      </span>
      {plain ? (
        <span className="pin-msg" translate="no">
          {plain}
        </span>
      ) : null}
    </div>
  );
};

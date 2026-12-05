import type {
  ChatEvent,
  Lang,
  OverlayAlign,
  OverlayLayout,
  OverlayOnly,
  OverlayPrefs,
  OverlayTheme,
} from "@/types/api";

export const OVERLAY_SIZE = {
  max: { min: 1, max: 20, default: 4, step: 1 },
} as const;

/** Browser Source frames in 1080p canvas pixels. */
export const OVERLAY_FRAMES: Record<OverlayLayout, { width: number; height: number }> = {
  small: { width: 600, height: 320 },
  big: { width: 600, height: 960 },
};

export interface OverlayConfig {
  max: number;
  fade: number;
  avatar: boolean;
  badges: boolean;
  align: OverlayAlign;
  only: OverlayOnly;
  hideCommands: boolean;
  celebrate: boolean;
  tts: boolean;
  lang: Lang | null;
  theme: OverlayTheme;
  preview: "night" | "day" | null;
  holdMs: number | null;
}

/** Chat bots never shown on the overlay, matched by display name without the leading "@". */
const ALWAYS_HIDDEN_BOTS = new Set(["nightbot"]);

export const isAlwaysHiddenBot = (name: string): boolean =>
  ALWAYS_HIDDEN_BOTS.has(name.trim().replace(/^@+/, "").toLowerCase());

const clampNum = (raw: string | null, fallback: number, min: number, max: number): number => {
  if (raw === null || raw.trim() === "") return fallback;
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) return fallback;
  return Math.min(max, Math.max(min, parsed));
};

const readSize = (q: URLSearchParams, key: keyof typeof OVERLAY_SIZE): number => {
  const limits = OVERLAY_SIZE[key];
  return Math.round(clampNum(q.get(key), limits.default, limits.min, limits.max));
};

export class OverlaySettings {
  readonly max: number;
  readonly fade: number;
  readonly avatar: boolean;
  readonly badges: boolean;
  readonly align: OverlayAlign;
  readonly only: OverlayOnly;
  readonly hideCommands: boolean;
  readonly celebrate: boolean;
  readonly tts: boolean;
  readonly lang: Lang | null;
  readonly theme: OverlayTheme;
  readonly preview: "night" | "day" | null;
  readonly holdMs: number | null;

  constructor(config: OverlayConfig) {
    this.max = config.max;
    this.fade = config.fade;
    this.avatar = config.avatar;
    this.badges = config.badges;
    this.align = config.align;
    this.only = config.only;
    this.hideCommands = config.hideCommands;
    this.celebrate = config.celebrate;
    this.tts = config.tts;
    this.lang = config.lang;
    this.theme = config.theme;
    this.preview = config.preview;
    this.holdMs = config.holdMs;
  }

  static fromSearch = (search: string = window.location.search): OverlaySettings => {
    const q = new URLSearchParams(search);
    const onlyRaw = q.get("only");
    const only: OverlayOnly = onlyRaw === "members" || onlyRaw === "paid" ? onlyRaw : "all";
    const themeRaw = q.get("theme");
    const theme: OverlayTheme =
      themeRaw === "dark" || themeRaw === "high-contrast" ? themeRaw : "default";
    const langRaw = q.get("lang");
    const lang: Lang | null = langRaw === "vi" || langRaw === "en" ? langRaw : null;
    const previewRaw = q.get("preview");
    const preview: "night" | "day" | null =
      previewRaw === "night" || previewRaw === "day" ? previewRaw : null;
    const holdRaw = q.get("holdMs");
    const holdMs = holdRaw === null ? null : Math.round(clampNum(holdRaw, 0, 0, 1500));

    return new OverlaySettings({
      max: readSize(q, "max"),
      fade: Math.round(clampNum(q.get("fade"), 0, 0, 600)),
      avatar: q.get("avatar") !== "0",
      badges: q.get("badges") !== "0",
      align: q.get("align") === "right" ? "right" : "left",
      only,
      hideCommands: q.get("hideCommands") === "1",
      celebrate: q.get("celebrate") !== "0",
      tts: q.get("tts") !== "0",
      lang,
      theme,
      preview,
      holdMs,
    });
  };

  static fromPrefs = (
    prefs: OverlayPrefs,
    extras?: { preview?: "night" | "day" | null; lang?: Lang | null },
  ): OverlaySettings =>
    new OverlaySettings({
      max: prefs.max,
      fade: prefs.fade,
      avatar: prefs.avatar,
      badges: prefs.badges,
      align: prefs.align,
      only: prefs.only,
      hideCommands: prefs.hide_commands,
      celebrate: prefs.celebrate,
      tts: true,
      lang: extras?.lang ?? null,
      theme: prefs.theme,
      preview: extras?.preview ?? null,
      holdMs: null,
    });

  matches = (event: ChatEvent): boolean => {
    if (event.kind === "removed" || event.kind === "moderated" || event.kind === "status") {
      return true;
    }
    if ("author" in event && isAlwaysHiddenBot(event.author.name)) return false;
    if (this.hideCommands && event.kind === "message") {
      const text = event.parts.map((p) => ("text" in p ? p.text : "")).join("");
      if (text.trimStart().startsWith("!")) return false;
    }
    if (this.only === "paid") {
      return event.kind === "super_chat" || event.kind === "super_sticker";
    }
    if (this.only === "members") {
      return (
        event.kind !== "message" ||
        Boolean(event.author.member || event.author.roles.includes("member"))
      );
    }
    return true;
  };

  toQueryString = (options?: { includePreview?: boolean }): string => {
    const q = new URLSearchParams();
    if (this.max !== OVERLAY_SIZE.max.default) q.set("max", String(this.max));
    if (this.fade !== 0) q.set("fade", String(this.fade));
    if (!this.avatar) q.set("avatar", "0");
    if (!this.badges) q.set("badges", "0");
    if (this.align !== "left") q.set("align", this.align);
    if (this.only !== "all") q.set("only", this.only);
    if (this.hideCommands) q.set("hideCommands", "1");
    if (!this.celebrate) q.set("celebrate", "0");
    if (!this.tts) q.set("tts", "0");
    if (this.theme !== "default") q.set("theme", this.theme);
    if (this.lang) q.set("lang", this.lang);
    if (options?.includePreview && this.preview) q.set("preview", this.preview);
    const str = q.toString();
    return str ? `?${str}` : "";
  };
}

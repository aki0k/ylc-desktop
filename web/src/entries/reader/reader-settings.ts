import { apiJson } from "@/shared/api-client";

export const READER_SPEEDS = [0.1, 0.25, 0.5, 1, 2, 4, 8] as const;

export type ReaderSpeed = (typeof READER_SPEEDS)[number];
export type ReaderDensity = "comfortable" | "compact";
export type ReaderTheme = "light" | "dark";

export interface ReaderSettingsState {
  fontSize: number;
  railAutoCollapseSec: number;
  density: ReaderDensity;
  theme: ReaderTheme;
  rate: ReaderSpeed;
  onlyMembers: boolean;
  onlyMentions: boolean;
  onlyQuestions: boolean;
  mentionHandle: string;
  hideCommands: boolean;
  mergeRepeats: boolean;
  pauseOnHover: boolean;
  highlightKeywords: string;
  railLocked: boolean;
  /** The scrub timeline is hidden until the viewer turns it on. */
  showTimeline: boolean;
}

export const READER_SETTINGS_STORAGE_KEY = "ylc.reader.settings";

/** Chat rows render at 70% of the stored size so more messages fit on screen. */
export const readerDisplayPx = (fontSize: number): number =>
  Math.max(11, Math.round(fontSize * 0.7));

export const DEFAULT_READER_SETTINGS: Readonly<ReaderSettingsState> = {
  fontSize: 24,
  railAutoCollapseSec: 20,
  density: "comfortable",
  theme: "light",
  rate: 1,
  onlyMembers: false,
  onlyMentions: false,
  onlyQuestions: false,
  mentionHandle: "",
  hideCommands: false,
  mergeRepeats: true,
  pauseOnHover: true,
  highlightKeywords: "",
  railLocked: false,
  showTimeline: false,
};

const clampNumber = (value: unknown, min: number, max: number, fallback: number): number => {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
};

const clampRate = (value: unknown): ReaderSpeed => {
  if (typeof value !== "number" || !Number.isFinite(value)) return DEFAULT_READER_SETTINGS.rate;
  let best: ReaderSpeed = DEFAULT_READER_SETTINGS.rate;
  let bestDiff = Number.POSITIVE_INFINITY;
  for (const speed of READER_SPEEDS) {
    const diff = Math.abs(speed - value);
    if (diff < bestDiff) {
      bestDiff = diff;
      best = speed;
    }
  }
  return best;
};

const clampBool = (value: unknown, fallback: boolean): boolean =>
  typeof value === "boolean" ? value : fallback;

const clampString = (value: unknown, maxLen: number, fallback: string): string =>
  typeof value === "string" ? value.slice(0, maxLen) : fallback;

export const clampReaderSettings = (raw: unknown): ReaderSettingsState => {
  const src =
    raw && typeof raw === "object" ? (raw as Record<string, unknown>) : ({} as Record<string, unknown>);

  const density: ReaderDensity =
    src.density === "compact" || src.density === "comfortable"
      ? src.density
      : DEFAULT_READER_SETTINGS.density;

  const theme: ReaderTheme =
    src.theme === "dark" || src.theme === "light" ? src.theme : DEFAULT_READER_SETTINGS.theme;

  return {
    fontSize: Math.round(clampNumber(src.fontSize, 16, 38, DEFAULT_READER_SETTINGS.fontSize)),
    railAutoCollapseSec: Math.round(
      clampNumber(src.railAutoCollapseSec, 0, 120, DEFAULT_READER_SETTINGS.railAutoCollapseSec),
    ),
    density,
    theme,
    rate: clampRate(src.rate),
    onlyMembers: clampBool(src.onlyMembers, DEFAULT_READER_SETTINGS.onlyMembers),
    onlyMentions: clampBool(src.onlyMentions, DEFAULT_READER_SETTINGS.onlyMentions),
    onlyQuestions: clampBool(src.onlyQuestions, DEFAULT_READER_SETTINGS.onlyQuestions),
    mentionHandle: clampString(src.mentionHandle, 80, DEFAULT_READER_SETTINGS.mentionHandle),
    hideCommands: clampBool(src.hideCommands, DEFAULT_READER_SETTINGS.hideCommands),
    mergeRepeats: clampBool(src.mergeRepeats, DEFAULT_READER_SETTINGS.mergeRepeats),
    pauseOnHover: clampBool(src.pauseOnHover, DEFAULT_READER_SETTINGS.pauseOnHover),
    highlightKeywords: clampString(
      src.highlightKeywords,
      300,
      DEFAULT_READER_SETTINGS.highlightKeywords,
    ),
    railLocked: clampBool(src.railLocked, DEFAULT_READER_SETTINGS.railLocked),
    showTimeline: clampBool(src.showTimeline, DEFAULT_READER_SETTINGS.showTimeline),
  };
};

const READER_FIELDS = {
  fontSize: "font_size",
  railAutoCollapseSec: "rail_auto_collapse_sec",
  density: "density",
  theme: "theme",
  rate: "rate",
  onlyMembers: "only_members",
  onlyMentions: "only_mentions",
  onlyQuestions: "only_questions",
  mentionHandle: "mention_handle",
  hideCommands: "hide_commands",
  mergeRepeats: "merge_repeats",
  pauseOnHover: "pause_on_hover",
  highlightKeywords: "highlight_keywords",
  railLocked: "rail_locked",
  showTimeline: "show_timeline",
} as const satisfies Record<keyof ReaderSettingsState, string>;

export type ReaderPrefs = {
  [Field in keyof ReaderSettingsState as (typeof READER_FIELDS)[Field]]: ReaderSettingsState[Field];
};

export const readerPrefsPatch = (patch: Partial<ReaderSettingsState>): Partial<ReaderPrefs> =>
  Object.fromEntries(Object.entries(patch).map(([key, value]) => [
    READER_FIELDS[key as keyof ReaderSettingsState], value,
  ]));

export const decodeReaderPrefs = (reader?: Partial<ReaderPrefs>): ReaderSettingsState =>
  clampReaderSettings(Object.fromEntries(Object.entries(READER_FIELDS).map(([key, wireKey]) => [
    key, reader?.[wireKey],
  ])));

let writeQueue = Promise.resolve<unknown>(undefined);

export const saveReaderSettings = (patch: Partial<ReaderSettingsState>): Promise<void> => {
  const write = writeQueue.catch(() => undefined).then(() => apiJson("/api/prefs", {
    method: "PUT",
    keepalive: true,
    body: JSON.stringify({ reader: readerPrefsPatch(patch) }),
  }));
  writeQueue = write;
  return write.then(() => undefined);
};

export const loadReaderSettings = async (signal: AbortSignal): Promise<ReaderSettingsState> => {
  const { reader } = await apiJson<{ reader?: Partial<ReaderPrefs> }>("/api/prefs", { signal });
  const saved = decodeReaderPrefs(reader);
  let storage: Storage;
  let raw: string | null;
  try {
    storage = window.localStorage;
    raw = storage.getItem(READER_SETTINGS_STORAGE_KEY);
  } catch {
    return saved;
  }
  if (raw === null || signal.aborted) return saved;

  let legacy: ReaderSettingsState;
  try {
    legacy = clampReaderSettings(JSON.parse(raw));
  } catch {
    // Leave malformed data alone and continue with the server settings.
    return saved;
  }
  const savedIsDefault = (Object.keys(DEFAULT_READER_SETTINGS) as (keyof ReaderSettingsState)[])
    .every((key) => saved[key] === DEFAULT_READER_SETTINGS[key]);
  if (savedIsDefault) await saveReaderSettings(legacy);
  try {
    storage.removeItem(READER_SETTINGS_STORAGE_KEY);
  } catch {
    // Storage may become unavailable after reading it.
  }
  return savedIsDefault ? legacy : saved;
};

export const parseHighlightKeywords = (raw: string): string[] =>
  raw
    .split(",")
    .map((item) => item.trim())
    .filter((item) => item.length > 0)
    .slice(0, 24);

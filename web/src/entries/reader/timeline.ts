import { ApiClientError, apiJson } from "@/shared/api-client";
import type {
  ChatEvent,
  HistoryBounds,
  HistoryPage,
  MessagePart,
  ModerationVerdict,
  SequencedEvent,
} from "@/types/api";
import { READER_SPEEDS, type ReaderSettingsState, type ReaderSpeed } from "@/entries/reader/reader-settings";

export const MAX_VISIBLE_BUBBLES = 40;
export const MAX_BUFFER_ENTRIES = 1000;
export const MAX_BUFFER_BYTES = 2 * 1024 * 1024;
export const MAX_PAID_CARDS = 50;

export type RenderableChatEvent = Exclude<
  ChatEvent,
  { kind: "removed" } | { kind: "moderated" } | { kind: "status" }
>;

export type PaidCardEvent = Extract<
  ChatEvent,
  { kind: "super_chat" } | { kind: "super_sticker" } | { kind: "membership" }
>;

export interface BufferedEntry {
  session: string;
  seq: number;
  t: number;
  id: string;
  event: RenderableChatEvent;
  removed: boolean;
  bytes: number;
}

export interface PaidCardEntry {
  session: string;
  seq: number;
  t: number;
  id: string;
  event: PaidCardEvent;
  removed: boolean;
  bytes: number;
}

export interface VisibleItem {
  entry: BufferedEntry;
  repeatCount: number;
}

export interface VisibleWindowOptions {
  limit?: number;
  mergeRepeats?: boolean;
}

export interface HistoryBufferLimits {
  maxEntries?: number;
  maxBytes?: number;
  maxPaidCards?: number;
}

export type FetchHistoryFn = (url: string, signal: AbortSignal) => Promise<HistoryPage>;

export interface HistoryBufferCallbacks {
  onStaleSession?: (serverSession?: string) => void;
  onCursorExpired?: () => void;
  onPaidEvent?: (card: PaidCardEntry) => void;
  onChange?: () => void;
}

export interface HistoryBufferOptions {
  limits?: HistoryBufferLimits;
  fetcher?: FetchHistoryFn;
  callbacks?: HistoryBufferCallbacks;
}

export interface SseIngestOptions {
  behindLive: boolean;
  paused: boolean;
  playheadTime: number | null;
  aheadSlackMs?: number;
}

export interface SseIngestResult {
  accepted: boolean;
  reason?: "stale_session" | "status" | "unread_deferred" | "duplicate";
  paidAdded?: boolean;
  mutated?: boolean;
}

export interface FetchWindowParams {
  since?: number | null;
  until?: number | null;
  limit?: number;
  cursor?: string | null;
  anchorTime?: number | null;
}

export interface FetchHistoryResult {
  status: "ok" | "aborted" | "stale_session" | "cursor_expired" | "error";
  page?: HistoryPage;
  error?: unknown;
}

export const isRenderableChatEvent = (event: ChatEvent): event is RenderableChatEvent =>
  event.kind === "message" ||
  event.kind === "super_chat" ||
  event.kind === "super_sticker" ||
  event.kind === "membership";

export const isPaidCardEvent = (event: ChatEvent): event is PaidCardEvent =>
  event.kind === "super_chat" || event.kind === "super_sticker" || event.kind === "membership";

export const extractPartsText = (parts: readonly MessagePart[]): string => {
  let out = "";
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
    if (!part) continue;
    if ("text" in part) out += part.text;
    else if ("emoji" in part) out += part.emoji;
    else if ("custom" in part) out += part.custom.alt ?? "";
  }
  return out;
};

export const extractEventPlainText = (event: RenderableChatEvent): string => {
  if (event.kind === "message" || event.kind === "super_chat") {
    return extractPartsText(event.parts);
  }
  if (event.kind === "membership") {
    if (event.variant === "milestone" && event.parts.length > 0) {
      return `${event.headline} ${extractPartsText(event.parts)}`.trim();
    }
    return event.headline;
  }
  return event.sticker.alt ?? "";
};

const normalizeRepeatKey = (event: RenderableChatEvent): string | null => {
  if (event.kind !== "message") return null;
  if (event.moderation?.action === "hide") return null;
  let raw = "";
  for (let i = 0; i < event.parts.length; i++) {
    const part = event.parts[i];
    if (!part) continue;
    if ("text" in part) raw += part.text;
    else if ("emoji" in part) raw += part.emoji;
    else raw += `:${part.custom.alt || part.custom.url}:`;
  }
  const normalized = raw.trim().replace(/\s+/g, " ").toLowerCase();
  return normalized.length > 0 ? normalized : null;
};

export const estimatePayloadBytes = (value: unknown): number => {
  const json = JSON.stringify(value);
  if (!json) return 0;
  let bytes = 0;
  for (let i = 0; i < json.length; i++) {
    const code = json.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff) {
      bytes += 4;
      i += 1;
    } else bytes += 3;
  }
  return bytes;
};

const applyVerdictToEvent = <T extends RenderableChatEvent>(
  event: T,
  verdict: ModerationVerdict,
): T => {
  if (event.kind === "super_sticker") return event;
  return { ...event, moderation: verdict };
};

const extractErrorCode = (err: unknown): string | null => {
  if (err instanceof ApiClientError) return err.payload.code;
  if (err && typeof err === "object") {
    const record = err as Record<string, unknown>;
    if (
      record.payload &&
      typeof record.payload === "object" &&
      typeof (record.payload as Record<string, unknown>).code === "string"
    ) {
      return (record.payload as Record<string, unknown>).code as string;
    }
    if (typeof record.code === "string") return record.code;
  }
  return null;
};

const isAbortError = (err: unknown): boolean => {
  if (!err || typeof err !== "object") return false;
  const name = (err as { name?: unknown }).name;
  return name === "AbortError";
};

const defaultFetchHistory: FetchHistoryFn = (url, signal) =>
  apiJson<HistoryPage>(url, { signal });

/** Messages the moderation pipeline hid. Paid events are never hidden, matching the bubble renderer. */
export const isHiddenEntry = (entry: BufferedEntry): boolean => {
  const { event } = entry;
  if (event.kind === "super_chat" || event.kind === "super_sticker") return false;
  return "moderation" in event && event.moderation?.action === "hide";
};

export const matchesReaderFilter = (
  entry: BufferedEntry,
  settings: Pick<
    ReaderSettingsState,
    "onlyMembers" | "onlyMentions" | "onlyQuestions" | "mentionHandle" | "hideCommands"
  >,
  channelHint?: string | null,
): boolean => {
  const { event } = entry;
  const text = extractEventPlainText(event).trim();

  if (settings.hideCommands && event.kind === "message" && text.startsWith("!")) {
    return false;
  }

  const anyOnly = settings.onlyMembers || settings.onlyMentions || settings.onlyQuestions;
  if (!anyOnly) return true;

  if (settings.onlyMembers) {
    const isMemberOrMod =
      event.author.roles.includes("owner") ||
      event.author.roles.includes("moderator") ||
      event.author.roles.includes("member") ||
      Boolean(event.author.member) ||
      event.kind === "membership" ||
      event.kind === "super_chat" ||
      event.kind === "super_sticker";
    if (isMemberOrMod) return true;
  }

  if (settings.onlyMentions) {
    const rawHandle = (settings.mentionHandle.trim() || channelHint?.trim() || "").replace(/^@+/, "");
    const lowerText = text.toLowerCase();
    if (rawHandle.length > 0) {
      const needle = rawHandle.toLowerCase();
      if (lowerText.includes(`@${needle}`) || lowerText.includes(needle)) {
        return true;
      }
    } else if (lowerText.includes("@")) {
      return true;
    }
  }

  if (settings.onlyQuestions) {
    if (text.includes("?") || text.includes("？")) {
      return true;
    }
  }

  return false;
};

export const formatClockDelta = (deltaMs: number): string => {
  const totalSec = Math.max(0, Math.round(deltaMs / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${mins}:${secs < 10 ? "0" : ""}${secs}`;
};

export class HistoryBuffer {
  private readonly maxEntries: number;
  private readonly maxBytes: number;
  private readonly maxPaidCards: number;
  private readonly fetcher: FetchHistoryFn;
  private readonly callbacks: HistoryBufferCallbacks;

  private sessionId: string | null = null;
  private entries: BufferedEntry[] = [];
  private bySeq = new Map<number, BufferedEntry>();
  private seqByMessageId = new Map<string, number>();

  private paidCardsList: PaidCardEntry[] = [];
  private paidBySeq = new Map<number, PaidCardEntry>();
  private paidByMessageId = new Map<string, number>();

  private chatBytesTotal = 0;
  private paidBytesTotal = 0;
  private boundsState: HistoryBounds | null = null;
  private inflightController: AbortController | null = null;
  private requestGeneration = 0;
  private disposed = false;
  private lastAnchorTime: number | null = null;
  private versionCounter = 0;
  private lastFetchKey: string | null = null;
  private lastFetchAt = 0;

  constructor(options: HistoryBufferOptions = {}) {
    this.maxEntries = Math.max(1, options.limits?.maxEntries ?? MAX_BUFFER_ENTRIES);
    this.maxBytes = Math.max(1024, options.limits?.maxBytes ?? MAX_BUFFER_BYTES);
    this.maxPaidCards = Math.max(1, options.limits?.maxPaidCards ?? MAX_PAID_CARDS);
    this.fetcher = options.fetcher ?? defaultFetchHistory;
    this.callbacks = options.callbacks ?? {};
  }

  get session(): string | null {
    return this.sessionId;
  }

  get bounds(): HistoryBounds | null {
    return this.boundsState;
  }

  get version(): number {
    return this.versionCounter;
  }

  get entryCount(): number {
    return this.entries.length;
  }

  get paidCount(): number {
    return this.paidCardsList.length;
  }

  get totalEntries(): number {
    return this.entries.length + this.paidCardsList.length;
  }

  get chatBytes(): number {
    return this.chatBytesTotal;
  }

  get paidBytes(): number {
    return this.paidBytesTotal;
  }

  get totalBytes(): number {
    return this.chatBytesTotal + this.paidBytesTotal;
  }

  get hasInFlightRequest(): boolean {
    return this.inflightController !== null;
  }

  get messageIndexSize(): number {
    return this.seqByMessageId.size;
  }

  get paidCards(): readonly PaidCardEntry[] {
    return this.paidCardsList;
  }

  getAllEntries = (): readonly BufferedEntry[] => this.entries;

  getBySeq = (seq: number): BufferedEntry | undefined => this.bySeq.get(seq);

  getByMessageId = (id: string): BufferedEntry | undefined => {
    const seq = this.seqByMessageId.get(id);
    return seq !== undefined ? this.bySeq.get(seq) : undefined;
  };

  abortInFlight = (): void => {
    if (this.inflightController) {
      const ctrl = this.inflightController;
      this.inflightController = null;
      this.requestGeneration += 1;
      ctrl.abort();
    }
  };

  teardown = (): void => {
    this.disposed = true;
    this.abortInFlight();
  };

  /** Re-enables fetching after a teardown, e.g. when React StrictMode re-runs the mount effect. */
  activate = (): void => {
    this.disposed = false;
  };

  reset = (nextSessionId: string | null): void => {
    this.abortInFlight();
    this.sessionId = nextSessionId;
    this.entries = [];
    this.bySeq.clear();
    this.seqByMessageId.clear();
    this.paidCardsList = [];
    this.paidBySeq.clear();
    this.paidByMessageId.clear();
    this.chatBytesTotal = 0;
    this.paidBytesTotal = 0;
    this.boundsState = null;
    this.lastAnchorTime = null;
    this.lastFetchKey = null;
    this.lastFetchAt = 0;
    this.bumpVersion();
  };

  applyBounds = (nextBounds: HistoryBounds, playheadTime?: number | null): void => {
    if (this.sessionId !== null && nextBounds.session !== this.sessionId) {
      this.reset(nextBounds.session);
    } else if (this.sessionId === null) {
      this.sessionId = nextBounds.session;
    }

    this.boundsState = nextBounds;
    if (playheadTime !== undefined && playheadTime !== null) {
      this.lastAnchorTime = playheadTime;
    }

    const prunedChat = this.pruneChatToBounds(nextBounds);
    const prunedPaid = this.prunePaidToBounds(nextBounds);
    if (prunedChat || prunedPaid) {
      this.bumpVersion();
    }
  };

  ingestSse = (envelope: SequencedEvent, options: SseIngestOptions): SseIngestResult => {
    if (this.sessionId === null) {
      this.sessionId = envelope.session;
    } else if (envelope.session !== this.sessionId) {
      return { accepted: false, reason: "stale_session" };
    }

    if (options.playheadTime !== null) {
      this.lastAnchorTime = options.playheadTime;
    }

    this.touchBoundsFromEnvelope(envelope);

    const { event } = envelope;
    if (event.kind === "status") {
      return { accepted: false, reason: "status" };
    }

    if (event.kind === "removed") {
      const mutated = this.applyRemoved(event.id);
      if (mutated) this.bumpVersion();
      return { accepted: true, mutated };
    }

    if (event.kind === "moderated") {
      const mutated = this.applyModerated(event.id, event.verdict);
      if (mutated) this.bumpVersion();
      return { accepted: true, mutated };
    }

    let paidAdded = false;
    if (isPaidCardEvent(event)) {
      paidAdded = this.upsertPaidCard(envelope, event, true);
    }

    const aheadSlackMs = options.aheadSlackMs ?? 5_000;
    const deferUnread =
      (options.paused || options.behindLive) &&
      options.playheadTime !== null &&
      envelope.t > options.playheadTime + aheadSlackMs;

    if (deferUnread) {
      if (paidAdded) {
        this.enforceBudgets(options.playheadTime ?? envelope.t);
        this.bumpVersion();
      }
      return { accepted: paidAdded, reason: "unread_deferred", paidAdded };
    }

    const inserted = this.upsertChatEntry(envelope, event);
    if (!inserted && !paidAdded) {
      return { accepted: false, reason: "duplicate", paidAdded: false };
    }

    this.enforceBudgets(options.playheadTime ?? envelope.t);
    this.bumpVersion();
    return { accepted: true, paidAdded };
  };

  ingestPage = (page: HistoryPage, anchorTime?: number | null): boolean => {
    if (this.sessionId !== null && page.session !== this.sessionId) {
      return false;
    }
    if (this.sessionId === null) {
      this.sessionId = page.session;
    }

    if (anchorTime !== undefined && anchorTime !== null) {
      this.lastAnchorTime = anchorTime;
    }

    this.mergePageBounds(page);

    let changed = false;
    for (let i = 0; i < page.items.length; i++) {
      const envelope = page.items[i];
      if (!envelope) continue;
      if (envelope.session !== this.sessionId) continue;

      const { event } = envelope;
      if (event.kind === "status") continue;
      if (event.kind === "removed") {
        if (this.applyRemoved(event.id)) changed = true;
        continue;
      }
      if (event.kind === "moderated") {
        if (this.applyModerated(event.id, event.verdict)) changed = true;
        continue;
      }

      if (isPaidCardEvent(event)) {
        if (this.upsertPaidCard(envelope, event, false)) changed = true;
      }
      if (this.upsertChatEntry(envelope, event)) {
        changed = true;
      }
    }

    const evictAnchor = anchorTime ?? this.lastAnchorTime ?? page.newest_t ?? Date.now();
    this.enforceBudgets(evictAnchor);
    if (changed) {
      this.bumpVersion();
    }
    return true;
  };

  fetchWindow = async (params: FetchWindowParams): Promise<FetchHistoryResult> => {
    if (this.disposed) return { status: "aborted" };

    this.abortInFlight();

    const controller = new AbortController();
    this.inflightController = controller;
    const generation = ++this.requestGeneration;
    const requestedSession = this.sessionId;

    const url = this.buildHistoryUrl(params);

    try {
      const page = await this.fetcher(url, controller.signal);

      if (this.disposed || controller.signal.aborted || generation !== this.requestGeneration) {
        return { status: "aborted" };
      }
      this.inflightController = null;

      if (requestedSession !== null && page.session !== requestedSession) {
        return { status: "stale_session" };
      }
      if (this.sessionId !== null && page.session !== this.sessionId) {
        return { status: "stale_session" };
      }

      this.ingestPage(page, params.anchorTime);
      return { status: "ok", page };
    } catch (err) {
      if (generation === this.requestGeneration) {
        this.inflightController = null;
      }
      if (isAbortError(err) || controller.signal.aborted || this.disposed) {
        return { status: "aborted" };
      }
      const code = extractErrorCode(err);
      if (code === "history.stale_session") {
        this.callbacks.onStaleSession?.();
        return { status: "stale_session", error: err };
      }
      if (code === "history.cursor_expired") {
        this.callbacks.onCursorExpired?.();
        return { status: "cursor_expired", error: err };
      }
      return { status: "error", error: err };
    }
  };

  needsFetchFor = (
    playheadTime: number | null,
    nowMs = Date.now(),
    windowHalfMs = 30_000,
  ): { since: number; until: number } | null => {
    if (this.disposed || this.inflightController !== null) return null;
    if (playheadTime === null || !this.boundsState) return null;
    const { oldest_t: oldestT, newest_t: newestT } = this.boundsState;
    if (oldestT === null || newestT === null) return null;

    let needed = false;
    if (this.entries.length === 0) {
      needed = true;
    } else {
      const first = this.entries[0];
      const last = this.entries[this.entries.length - 1];
      if (first && playheadTime < first.t && first.t > oldestT + 1_000) {
        needed = true;
      } else if (last && playheadTime > last.t + 1_500 && last.t < newestT - 1_000) {
        needed = true;
      }
    }

    if (!needed) return null;

    const since = Math.max(oldestT, Math.floor(playheadTime - windowHalfMs));
    const until = Math.min(newestT, Math.ceil(playheadTime + windowHalfMs));
    const key = `${this.sessionId ?? ""}:${Math.floor(since / 2000)}:${Math.floor(until / 2000)}`;
    if (this.lastFetchKey === key && nowMs - this.lastFetchAt < 1_500) {
      return null;
    }
    this.lastFetchKey = key;
    this.lastFetchAt = nowMs;
    return { since, until };
  };

  visibleWindow = (
    playheadTime: number | null,
    filterFn?: (entry: BufferedEntry) => boolean,
    options: VisibleWindowOptions = {},
  ): VisibleItem[] => {
    if (playheadTime === null || this.entries.length === 0) return [];

    const limit = Math.max(1, Math.min(MAX_VISIBLE_BUBBLES, options.limit ?? MAX_VISIBLE_BUBBLES));
    const mergeRepeats = options.mergeRepeats === true;

    const endIdx = this.findLastIndexAtOrBefore(playheadTime);
    if (endIdx < 0) return [];

    const reversed: VisibleItem[] = [];
    let lastRepeatKey: string | null = null;

    for (let i = endIdx; i >= 0; i--) {
      const entry = this.entries[i];
      if (!entry) continue;
      if (filterFn && !filterFn(entry)) continue;

      const repeatKey = mergeRepeats && !entry.removed ? normalizeRepeatKey(entry.event) : null;
      if (
        mergeRepeats &&
        repeatKey !== null &&
        lastRepeatKey !== null &&
        repeatKey === lastRepeatKey &&
        reversed.length > 0
      ) {
        const tail = reversed[reversed.length - 1];
        if (tail) {
          tail.repeatCount += 1;
          continue;
        }
      }

      if (reversed.length >= limit) {
        break;
      }

      reversed.push({ entry, repeatCount: 1 });
      lastRepeatKey = repeatKey;
    }

    reversed.reverse();
    return reversed;
  };

  private buildHistoryUrl = (params: FetchWindowParams): string => {
    const qs = new URLSearchParams();
    if (params.cursor) {
      qs.set("cursor", params.cursor);
      return `/api/history?${qs.toString()}`;
    }
    if (this.sessionId) qs.set("session", this.sessionId);
    if (params.since !== undefined && params.since !== null) {
      qs.set("since", String(Math.floor(params.since)));
    }
    if (params.until !== undefined && params.until !== null) {
      qs.set("until", String(Math.ceil(params.until)));
    }
    qs.set("limit", String(params.limit ?? 200));
    return `/api/history?${qs.toString()}`;
  };

  private touchBoundsFromEnvelope = (envelope: SequencedEvent): void => {
    if (!this.boundsState) {
      this.boundsState = {
        session: envelope.session,
        frozen: false,
        oldest_t: envelope.t,
        newest_t: envelope.t,
        oldest_seq: envelope.seq,
        newest_seq: envelope.seq,
        high_water_seq: envelope.seq,
        buckets: [],
        markers: [],
      };
      return;
    }

    const b = this.boundsState;
    if (b.oldest_t === null || envelope.t < b.oldest_t) b.oldest_t = envelope.t;
    if (b.newest_t === null || envelope.t > b.newest_t) b.newest_t = envelope.t;
    if (b.oldest_seq === null || envelope.seq < b.oldest_seq) b.oldest_seq = envelope.seq;
    if (b.newest_seq === null || envelope.seq > b.newest_seq) b.newest_seq = envelope.seq;
    if (envelope.seq > b.high_water_seq) b.high_water_seq = envelope.seq;
  };

  private mergePageBounds = (page: HistoryPage): void => {
    if (!this.boundsState) {
      this.boundsState = {
        session: page.session,
        frozen: false,
        oldest_t: page.oldest_t,
        newest_t: page.newest_t,
        oldest_seq: page.oldest_seq,
        newest_seq: page.newest_seq,
        high_water_seq: page.high_water_seq,
        buckets: [],
        markers: [],
      };
      return;
    }

    this.boundsState = {
      ...this.boundsState,
      oldest_t: page.oldest_t ?? this.boundsState.oldest_t,
      newest_t: page.newest_t ?? this.boundsState.newest_t,
      oldest_seq: page.oldest_seq ?? this.boundsState.oldest_seq,
      newest_seq: page.newest_seq ?? this.boundsState.newest_seq,
      high_water_seq: Math.max(this.boundsState.high_water_seq, page.high_water_seq),
    };
  };

  private upsertChatEntry = (envelope: SequencedEvent, event: RenderableChatEvent): boolean => {
    if (this.bySeq.has(envelope.seq)) {
      return false;
    }
    const bytes = estimatePayloadBytes(envelope);
    const entry: BufferedEntry = {
      session: envelope.session,
      seq: envelope.seq,
      t: envelope.t,
      id: event.id,
      event,
      removed: false,
      bytes,
    };
    this.bySeq.set(entry.seq, entry);
    this.seqByMessageId.set(entry.id, entry.seq);
    this.chatBytesTotal += entry.bytes;
    this.insertSortedEntry(entry);
    return true;
  };

  private insertSortedEntry = (entry: BufferedEntry): void => {
    const len = this.entries.length;
    if (len === 0 || (this.entries[len - 1]?.seq ?? -1) < entry.seq) {
      this.entries.push(entry);
      return;
    }
    let lo = 0;
    let hi = len;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      const item = this.entries[mid];
      if (item && item.seq < entry.seq) lo = mid + 1;
      else hi = mid;
    }
    this.entries.splice(lo, 0, entry);
  };

  private upsertPaidCard = (
    envelope: SequencedEvent,
    event: PaidCardEvent,
    notifyLive: boolean,
  ): boolean => {
    if (this.paidBySeq.has(envelope.seq)) {
      return false;
    }
    const bytes = estimatePayloadBytes(envelope);
    const card: PaidCardEntry = {
      session: envelope.session,
      seq: envelope.seq,
      t: envelope.t,
      id: event.id,
      event,
      removed: false,
      bytes,
    };

    this.paidBySeq.set(card.seq, card);
    this.paidByMessageId.set(card.id, card.seq);
    this.paidBytesTotal += card.bytes;

    // Keep paidCardsList sorted newest-first (descending seq).
    if (this.paidCardsList.length === 0 || (this.paidCardsList[0]?.seq ?? -1) < card.seq) {
      this.paidCardsList.unshift(card);
    } else {
      let lo = 0;
      let hi = this.paidCardsList.length;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        const item = this.paidCardsList[mid];
        if (item && item.seq > card.seq) lo = mid + 1;
        else hi = mid;
      }
      this.paidCardsList.splice(lo, 0, card);
    }

    this.trimPaidCardLimit();
    if (notifyLive && this.paidBySeq.has(card.seq)) {
      this.callbacks.onPaidEvent?.(card);
    }
    return true;
  };

  private trimPaidCardLimit = (): void => {
    while (this.paidCardsList.length > this.maxPaidCards) {
      const dropped = this.paidCardsList.pop();
      if (!dropped) break;
      this.removePaidCardRefs(dropped);
    }
  };

  private removePaidCardRefs = (card: PaidCardEntry): void => {
    this.paidBySeq.delete(card.seq);
    if (this.paidByMessageId.get(card.id) === card.seq) {
      this.paidByMessageId.delete(card.id);
    }
    this.paidBytesTotal = Math.max(0, this.paidBytesTotal - card.bytes);
  };

  private removeChatEntryRefs = (entry: BufferedEntry): void => {
    this.bySeq.delete(entry.seq);
    if (this.seqByMessageId.get(entry.id) === entry.seq) {
      this.seqByMessageId.delete(entry.id);
    }
    this.chatBytesTotal = Math.max(0, this.chatBytesTotal - entry.bytes);
  };

  private enforceBudgets = (anchorTime: number): void => {
    this.trimPaidCardLimit();

    while (
      this.entries.length > 0 &&
      (this.entries.length + this.paidCardsList.length > this.maxEntries ||
        this.chatBytesTotal + this.paidBytesTotal > this.maxBytes)
    ) {
      const first = this.entries[0];
      const last = this.entries[this.entries.length - 1];
      if (!first || !last) break;

      const distFirst = Math.abs(anchorTime - first.t);
      const distLast = Math.abs(last.t - anchorTime);
      const evicted = distLast > distFirst ? this.entries.pop() : this.entries.shift();
      if (!evicted) break;
      this.removeChatEntryRefs(evicted);
    }

    while (
      this.paidCardsList.length > 0 &&
      (this.paidCardsList.length > this.maxPaidCards ||
        this.entries.length + this.paidCardsList.length > this.maxEntries ||
        this.chatBytesTotal + this.paidBytesTotal > this.maxBytes)
    ) {
      const dropped = this.paidCardsList.pop();
      if (!dropped) break;
      this.removePaidCardRefs(dropped);
    }
  };

  private pruneChatToBounds = (bounds: HistoryBounds): boolean => {
    const oldestSeq = bounds.oldest_seq;
    const oldestT = bounds.oldest_t;
    if (oldestSeq === null && oldestT === null) return false;

    let cut = 0;
    while (cut < this.entries.length) {
      const item = this.entries[cut];
      if (!item) break;
      const expiredBySeq = oldestSeq !== null && item.seq < oldestSeq;
      const expiredByTime = oldestSeq === null && oldestT !== null && item.t < oldestT;
      if (!expiredBySeq && !expiredByTime) break;
      this.removeChatEntryRefs(item);
      cut += 1;
    }

    if (cut > 0) {
      this.entries.splice(0, cut);
      return true;
    }
    return false;
  };

  private prunePaidToBounds = (bounds: HistoryBounds): boolean => {
    const oldestSeq = bounds.oldest_seq;
    const oldestT = bounds.oldest_t;
    if (oldestSeq === null && oldestT === null) return false;

    let pruned = false;
    for (let i = this.paidCardsList.length - 1; i >= 0; i--) {
      const card = this.paidCardsList[i];
      if (!card) continue;
      const expiredBySeq = oldestSeq !== null && card.seq < oldestSeq;
      const expiredByTime = oldestSeq === null && oldestT !== null && card.t < oldestT;
      if (!expiredBySeq && !expiredByTime) continue;
      this.paidCardsList.splice(i, 1);
      this.removePaidCardRefs(card);
      pruned = true;
    }
    return pruned;
  };

  private applyRemoved = (id: string): boolean => {
    let mutated = false;
    const chatSeq = this.seqByMessageId.get(id);
    if (chatSeq !== undefined) {
      const entry = this.bySeq.get(chatSeq);
      if (entry && !entry.removed) {
        entry.removed = true;
        mutated = true;
      }
    }
    const paidSeq = this.paidByMessageId.get(id);
    if (paidSeq !== undefined) {
      const card = this.paidBySeq.get(paidSeq);
      if (card && !card.removed) {
        card.removed = true;
        mutated = true;
      }
    }
    return mutated;
  };

  private applyModerated = (id: string, verdict: ModerationVerdict): boolean => {
    let mutated = false;
    const chatSeq = this.seqByMessageId.get(id);
    if (chatSeq !== undefined) {
      const entry = this.bySeq.get(chatSeq);
      if (entry) {
        entry.event = applyVerdictToEvent(entry.event, verdict);
        mutated = true;
      }
    }
    const paidSeq = this.paidByMessageId.get(id);
    if (paidSeq !== undefined) {
      const card = this.paidBySeq.get(paidSeq);
      if (card) {
        card.event = applyVerdictToEvent(card.event, verdict);
        mutated = true;
      }
    }
    return mutated;
  };

  private findLastIndexAtOrBefore = (targetTime: number): number => {
    let lo = 0;
    let hi = this.entries.length - 1;
    let ans = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >>> 1;
      const item = this.entries[mid];
      if (item && item.t <= targetTime) {
        ans = mid;
        lo = mid + 1;
      } else {
        hi = mid - 1;
      }
    }
    return ans;
  };

  private bumpVersion = (): void => {
    this.versionCounter += 1;
    this.callbacks.onChange?.();
  };
}

export interface PlayheadBoundsInput {
  oldest_t: number | null;
  newest_t: number | null;
  frozen?: boolean;
  captureActive?: boolean;
}

export interface PlayheadExpiredEvent {
  previousTime: number;
  nextTime: number;
}

export interface PlayheadOptions {
  rate?: ReaderSpeed;
  onExpired?: (info: PlayheadExpiredEvent) => void;
}

export class Playhead {
  private currentTime: number | null = null;
  private currentRate: ReaderSpeed;
  private isPaused = false;
  private isHoverPaused = false;
  private isLiveLocked = true;
  private oldestT: number | null = null;
  private newestT: number | null = null;
  private isFrozen = false;
  private isCaptureActive = true;
  private readonly onExpired?: (info: PlayheadExpiredEvent) => void;

  constructor(options: PlayheadOptions = {}) {
    this.currentRate = options.rate ?? 1;
    this.onExpired = options.onExpired;
  }

  get time(): number | null {
    return this.currentTime;
  }

  get rate(): ReaderSpeed {
    return this.currentRate;
  }

  get paused(): boolean {
    return this.isPaused;
  }

  get hoverPaused(): boolean {
    return this.isHoverPaused;
  }

  get effectivelyPaused(): boolean {
    return this.isPaused || this.isHoverPaused;
  }

  get liveLocked(): boolean {
    return this.isLiveLocked;
  }

  get frozen(): boolean {
    return this.isFrozen;
  }

  get captureActive(): boolean {
    return this.isCaptureActive;
  }

  get oldestTime(): number | null {
    return this.oldestT;
  }

  get newestTime(): number | null {
    return this.newestT;
  }

  private canLockLive = (): boolean => !this.isFrozen && this.isCaptureActive;

  reset = (): void => {
    this.currentTime = null;
    this.isHoverPaused = false;
    this.isLiveLocked = true;
    this.oldestT = null;
    this.newestT = null;
    this.isFrozen = false;
    this.isCaptureActive = true;
  };

  setBounds = (next: PlayheadBoundsInput): void => {
    this.oldestT = next.oldest_t;
    this.newestT = next.newest_t;
    if (next.frozen !== undefined) this.isFrozen = next.frozen;
    if (next.captureActive !== undefined) this.isCaptureActive = next.captureActive;

    if (!this.canLockLive()) {
      this.isLiveLocked = false;
    }

    if (this.oldestT === null || this.newestT === null) {
      return;
    }

    if (this.currentTime === null) {
      this.currentTime = this.newestT;
      this.isLiveLocked = this.canLockLive() && !this.isPaused && this.currentRate >= 1;
      return;
    }

    if (this.isLiveLocked && !this.effectivelyPaused && this.canLockLive() && this.currentRate >= 1) {
      this.currentTime = this.newestT;
      return;
    }

    if (this.currentTime < this.oldestT) {
      const previousTime = this.currentTime;
      this.currentTime = this.oldestT;
      this.isLiveLocked = false;
      this.onExpired?.({ previousTime, nextTime: this.oldestT });
      return;
    }

    if (this.currentTime > this.newestT) {
      this.currentTime = this.newestT;
      if (!this.effectivelyPaused && this.canLockLive() && this.currentRate >= 1) {
        this.isLiveLocked = true;
      }
    }
  };

  tick = (dtMs: number): number | null => {
    if (dtMs <= 0 || this.currentTime === null || this.oldestT === null || this.newestT === null) {
      return this.currentTime;
    }

    if (this.effectivelyPaused) {
      this.isLiveLocked = false;
      return this.currentTime;
    }

    if (this.isLiveLocked) {
      if (!this.canLockLive() || this.currentRate < 1) {
        this.isLiveLocked = false;
      } else {
        this.currentTime = this.newestT;
        return this.currentTime;
      }
    }

    const nextTime = this.currentTime + dtMs * this.currentRate;
    if (nextTime >= this.newestT) {
      this.currentTime = this.newestT;
      this.isLiveLocked = this.canLockLive() && this.currentRate >= 1;
    } else if (nextTime < this.oldestT) {
      this.currentTime = this.oldestT;
      this.isLiveLocked = false;
    } else {
      this.currentTime = nextTime;
      this.isLiveLocked = false;
    }

    return this.currentTime;
  };

  seek = (targetTime: number): number | null => {
    if (this.oldestT === null || this.newestT === null) {
      return this.currentTime;
    }
    const clamped = Math.min(this.newestT, Math.max(this.oldestT, targetTime));
    this.currentTime = clamped;
    this.isLiveLocked =
      this.canLockLive() &&
      !this.effectivelyPaused &&
      this.currentRate >= 1 &&
      clamped >= this.newestT;
    return this.currentTime;
  };

  skip = (deltaMs: number): number | null => {
    if (this.currentTime === null) return null;
    return this.seek(this.currentTime + deltaMs);
  };

  goLive = (): number | null => {
    if (this.newestT === null) return this.currentTime;
    this.currentTime = this.newestT;
    this.isPaused = false;
    this.isHoverPaused = false;
    if (this.currentRate < 1) {
      this.currentRate = 1;
    }
    this.isLiveLocked = this.canLockLive();
    return this.currentTime;
  };

  setRate = (nextRate: ReaderSpeed): void => {
    this.currentRate = nextRate;
    if (nextRate < 1) {
      this.isLiveLocked = false;
    } else if (
      this.currentTime !== null &&
      this.newestT !== null &&
      this.currentTime >= this.newestT &&
      !this.effectivelyPaused &&
      this.canLockLive()
    ) {
      this.isLiveLocked = true;
    }
  };

  stepRate = (direction: -1 | 1): ReaderSpeed => {
    const idx = READER_SPEEDS.indexOf(this.currentRate);
    const baseIdx = idx === -1 ? READER_SPEEDS.indexOf(1) : idx;
    const nextIdx = Math.min(READER_SPEEDS.length - 1, Math.max(0, baseIdx + direction));
    const nextRate = READER_SPEEDS[nextIdx] ?? 1;
    this.setRate(nextRate);
    return nextRate;
  };

  setPaused = (paused: boolean): void => {
    this.isPaused = paused;
    if (paused) {
      this.isLiveLocked = false;
      this.isHoverPaused = false;
      return;
    }
    if (
      this.currentTime !== null &&
      this.newestT !== null &&
      this.currentTime >= this.newestT &&
      this.canLockLive() &&
      this.currentRate >= 1
    ) {
      this.isLiveLocked = true;
    }
  };

  togglePause = (): boolean => {
    this.setPaused(!this.isPaused);
    return this.isPaused;
  };

  setHoverPaused = (hovering: boolean): void => {
    if (!hovering) {
      this.isHoverPaused = false;
      return;
    }
    if (!this.isLiveLocked && !this.isPaused) {
      this.isHoverPaused = true;
    }
  };

  behindLiveMs = (): number => {
    if (this.currentTime === null || this.newestT === null || this.isLiveLocked) {
      return 0;
    }
    return Math.max(0, this.newestT - this.currentTime);
  };
}

const HIDDEN_FEED_CAP = 30;
const HIDDEN_FEED_RECENT = 400;

/**
 * Hidden (moderated) messages collected straight from the stream and fetched history pages,
 * independent of the playhead: the review column always runs to live, even while the chat
 * itself is played back slowly. A later `moderated` verdict promotes or releases a message.
 */
export class HiddenFeed {
  private sessionId: string | null = null;
  private readonly recent = new Map<string, SequencedEvent>();
  private hidden: BufferedEntry[] = [];
  private version = 0;

  get revision(): number {
    return this.version;
  }

  /** Oldest first, capped to the newest messages. */
  get items(): readonly BufferedEntry[] {
    return this.hidden;
  }

  reset = (nextSessionId: string | null): void => {
    this.sessionId = nextSessionId;
    this.recent.clear();
    if (this.hidden.length > 0) {
      this.hidden = [];
      this.version += 1;
    }
  };

  ingest = (envelope: SequencedEvent): void => {
    if (this.sessionId === null) this.sessionId = envelope.session;
    else if (envelope.session !== this.sessionId) return;

    const { event } = envelope;
    if (event.kind === "moderated") {
      if (event.verdict.action === "hide") {
        const original = this.recent.get(event.id);
        if (original && isRenderableChatEvent(original.event)) {
          this.add({ ...original, event: applyVerdictToEvent(original.event, event.verdict) });
        }
      } else {
        this.release(event.id);
      }
      return;
    }
    if (event.kind === "removed") {
      this.release(event.id);
      return;
    }
    if (!isRenderableChatEvent(event)) return;

    const entry = { ...envelope, event };
    if (isHiddenEntry({ ...entry, id: event.id, removed: false, bytes: 0 })) {
      this.add(entry);
      return;
    }
    this.recent.set(event.id, envelope);
    if (this.recent.size > HIDDEN_FEED_RECENT) {
      const oldest = this.recent.keys().next().value;
      if (oldest !== undefined) this.recent.delete(oldest);
    }
  };

  ingestPage = (page: HistoryPage): void => {
    if (this.sessionId !== null && page.session !== this.sessionId) return;
    for (const envelope of page.items) this.ingest(envelope);
  };

  private add = (envelope: SequencedEvent): void => {
    if (!isRenderableChatEvent(envelope.event)) return;
    const id = envelope.event.id;
    if (this.hidden.some((e) => e.id === id)) return;
    const entry: BufferedEntry = { ...envelope, event: envelope.event, id, removed: false, bytes: 0 };
    const next = [...this.hidden, entry].sort((a, b) => a.t - b.t || a.seq - b.seq);
    this.hidden = next.slice(-HIDDEN_FEED_CAP);
    this.version += 1;
  };

  private release = (id: string): void => {
    const next = this.hidden.filter((e) => e.id !== id);
    if (next.length !== this.hidden.length) {
      this.hidden = next;
      this.version += 1;
    }
  };
}

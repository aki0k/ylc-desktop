/// Dev-only fixture backend for the Reader. Loaded from main.tsx only when
/// `import.meta.env.DEV` is true and the URL has `?fixture`, so it never ships in a build.
///
/// It stands in for the Rust server inside the browser: `/api/*` fetches are answered from an
/// in-memory chat history, and the chat WebSocket is replaced by a fake socket that streams new
/// events in real time. The history is seeded, so every reload shows the same first six minutes.

import type { Lang } from "@/types/api";
import type { ReaderPrefs } from "@/entries/reader/reader-settings";

import type {
  Author,
  ChatEvent,
  DensityBucket,
  HighlightMarker,
  HistoryBounds,
  HistoryPage,
  MessagePart,
  ModerationReason,
  ModerationVerdict,
  PaidTier,
  SequencedEvent,
} from "@/types/api";

let readerPrefs: Partial<ReaderPrefs> = {};
let lang: Lang = "vi";

const SESSION = "s-fixture";
const HISTORY_MS = 6 * 60_000;
const RETAIN_MS = 10 * 60_000;
const BUCKET_MS = 5_000;
const STREAM_TITLE = "Chill tối thứ 6 · map mới cùng cả nhà";

// Deterministic PRNG so the seeded history is identical on every reload.
const mulberry32 = (seed: number) => () => {
  seed |= 0;
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
let rand = mulberry32(20261205);
const pick = <T,>(list: readonly T[]): T => list[Math.floor(rand() * list.length)] as T;
const chance = (p: number): boolean => rand() < p;

const OWNER: Author = { name: "@YLC Streamer", channel_id: "UCowner", roles: ["owner"] };
const MODS: Author[] = [
  { name: "@mod.linh", channel_id: "UCmodlinh", roles: ["moderator"] },
  { name: "@bap.mod", channel_id: "UCbapmod", roles: ["moderator", "member"], member: { label: "Hội viên 12 tháng", months: 12 } },
];
const VERIFIED: Author = { name: "@Gia Đình Game Việt", channel_id: "UCverified", roles: ["verified"] };

const HANDLE_HEADS = ["minh", "thu", "khoa", "linh", "quang", "vy", "dat", "hoa", "an", "huy", "tuan", "ngoc", "phuc", "trang", "long", "mai", "son", "yen", "kiet", "bao"];
const HANDLE_TAILS = [".gaming", "_vn", "99", ".pixel", "2k5", ".lun", "", ".tv", "xinh", "pro"];
// Names long enough to test that the handle chip always shows in full, even past the bubble width.
const LONG_NAMES = ["@nguyen.thi.thanh.huyen.official.channel", "@Hội Những Người Thích Xem Stream Lúc 2 Giờ Sáng", "@x"];

const VIEWERS: Author[] = Array.from({ length: 44 }, (_, i) => {
  const name = i < LONG_NAMES.length ? (LONG_NAMES[i] as string) : `@${pick(HANDLE_HEADS)}${pick(HANDLE_TAILS)}`;
  const months = chance(0.22) ? pick([1, 2, 6, 12, 24]) : 0;
  return {
    name,
    channel_id: `UCv${i}`,
    roles: months ? ["member"] : [],
    member: months ? { label: `Hội viên ${months} tháng`, months } : null,
  };
});

// Two channels start on the block list, so the hidden column has "Unblock" cases right away.
const BLOCKED_AUTHORS: Author[] = [
  { name: "@tuan.nguyen", channel_id: "UCblockedtuan", roles: [] },
  { name: "@spam.bot.vn", channel_id: "UCblockedspam", roles: [] },
];
const blockedUsers = new Set(BLOCKED_AUTHORS.map((a) => a.channel_id as string));

const LINES = [
  "vừa vào xem nè", "map này khó ghê", "anh ơi chơi lại ván nữa đi", "hahaha", "cho xin tên bài nhạc với", "thua oan quá",
  "kèo này thơm", "ai nhắc anh coi góc trái kìa", "hôm nay mấy giờ off vậy anh", "đỉnh quá trời", "chào cả nhà", "lag không mọi người",
  "nhạc chill ghê", "anh nhớ uống nước nha", "map mới đẹp quá", "lần đầu xem kênh, hay quá", "anh @YLC Streamer ơi đọc chat em với",
  "map này có bao nhiêu màn vậy?", "sao anh không đi đường bên phải?", "mai có stream không anh?", "!sr lofi chill", "!uptime",
  "Đoạn vừa rồi xử lý quá hay, em xem lại ba lần vẫn chưa hiểu sao anh né được con boss đó luôn á",
];
const BURST_LINES = ["666", "gg", "gg wp", "😂😂😂", "đỉnh"];
const EMOJI = ["🔥", "😂", "❤️", "👏", "🎉"];
const PROFANE = ["đm game này lag vl", "thằng kia ngu vl", "vcl thật sự"];
const SPAM = ["vào link nhận quà free: bit.ly/qua-free-123", "sub chéo không ae? youtube.com/@subcheo"];

const TIER_COLORS: Record<PaidTier, { header: string; body: string; text: string }> = {
  1: { header: "#1565C0", body: "#1E88E5", text: "#FFFFFF" },
  2: { header: "#00B8D4", body: "#00E5FF", text: "#0B1A1F" },
  3: { header: "#00BFA5", body: "#1DE9B6", text: "#08201B" },
  4: { header: "#FFB300", body: "#FFCA28", text: "#231A00" },
  5: { header: "#E65100", body: "#F57C00", text: "#FFFFFF" },
  6: { header: "#C2185B", body: "#E91E63", text: "#FFFFFF" },
  7: { header: "#D00000", body: "#E62117", text: "#FFFFFF" },
};
const TIER_AMOUNTS: Record<PaidTier, string> = {
  1: "₫20.000", 2: "₫50.000", 3: "₫100.000", 4: "₫200.000", 5: "₫500.000", 6: "₫1.000.000", 7: "₫2.000.000",
};
const PAID_LINES = ["ủng hộ anh ly cà phê nha", "chúc kênh 100k sub sớm!", "anh hát bài cũ đi mà", "", "cảm ơn anh vì những buổi stream vui vẻ, xem từ hồi kênh mới có 200 sub tới giờ luôn đó"];

// ── In-memory history (what the server's history buffer would hold)
const entries: SequencedEvent[] = [];
const originals = new Map<string, string>();
let seq = 0;
let lastPaidAt = 0;
let lastBurstAt = 0;

const hidden = (reason: ModerationReason): ModerationVerdict => ({ action: "hide", reason });

const push = (t: number, event: ChatEvent): SequencedEvent => {
  const envelope: SequencedEvent = { session: SESSION, seq: ++seq, t, event };
  entries.push(envelope);
  return envelope;
};

const makeMessage = (t: number): ChatEvent => {
  const id = `fx-m${seq + 1}`;
  const roll = rand();

  // Moderation cases, about one message in twenty.
  if (roll < 0.012) {
    const author = pick(BLOCKED_AUTHORS);
    const text = author.channel_id === "UCblockedspam" ? pick(SPAM) : pick(LINES);
    originals.set(id, text);
    return { kind: "message", id, author, parts: [{ text }], moderation: hidden({ kind: "blocked_user" }) };
  }
  if (roll < 0.022) {
    const text = pick(PROFANE);
    originals.set(id, text);
    return { kind: "message", id, author: pick(VIEWERS), parts: [{ text }], moderation: hidden({ kind: "profanity" }) };
  }
  if (roll < 0.03) {
    const text = pick(SPAM);
    originals.set(id, text);
    return { kind: "message", id, author: pick(VIEWERS), parts: [{ text }], moderation: hidden({ kind: "spam", spam_kind: "link" }) };
  }
  if (roll < 0.035) {
    const text = "streamer chơi dở mà cũng bày đặt live, nghỉ đi cho rồi";
    originals.set(id, text);
    return { kind: "message", id, author: pick(VIEWERS), parts: [{ text }], moderation: { action: "hide", reason: { kind: "toxicity" }, score: 0.91 } };
  }
  if (roll < 0.042) {
    const text = "chơi gà thật sự, tắt máy đi";
    return { kind: "message", id, author: pick(VIEWERS), parts: [{ text }], moderation: { action: "flag", reason: { kind: "toxicity" }, score: 0.62 } };
  }
  if (roll < 0.047) {
    const text = "game này đm khó quá";
    originals.set(id, text);
    const start = new TextEncoder().encode("game này ").length;
    return {
      kind: "message", id, author: pick(VIEWERS), parts: [{ text }],
      moderation: { action: "mask", reason: { kind: "profanity" }, spans: [{ start, end: start + new TextEncoder().encode("đm").length }] },
    };
  }

  // Ordinary chat.
  const author = roll < 0.06 ? OWNER : roll < 0.075 ? pick(MODS) : roll < 0.08 ? VERIFIED : pick(VIEWERS);
  if (t - lastBurstAt < 6_000) return { kind: "message", id, author, parts: [{ text: pick(BURST_LINES) }] };
  const parts: MessagePart[] = [{ text: pick(LINES) }];
  if (chance(0.15)) parts.push({ emoji: ` ${pick(EMOJI)}` });
  return { kind: "message", id, author, parts };
};

const makePaid = (): ChatEvent => {
  const id = `fx-p${seq + 1}`;
  const author = pick(VIEWERS);
  const roll = rand();
  if (roll < 0.62) {
    const tier = (1 + Math.floor(rand() * 7)) as PaidTier;
    const line = pick(PAID_LINES);
    return { kind: "super_chat", id, author, amount: TIER_AMOUNTS[tier], tier, colors: TIER_COLORS[tier], parts: line ? [{ text: line }] : [] };
  }
  if (roll < 0.74) return { kind: "membership", id, author, variant: "new_member", headline: "Chào mừng tới Hội Mèo Con!" };
  if (roll < 0.86) {
    const months = pick([2, 6, 12, 24]);
    return { kind: "membership", id, author: { ...author, roles: ["member"], member: { label: `Hội viên ${months} tháng`, months } }, variant: "milestone", months, headline: `Hội viên ${months} tháng`, parts: [{ text: "mãi ủng hộ anh nha" }] };
  }
  if (roll < 0.94) {
    const count = pick([5, 10, 20]);
    return { kind: "membership", id, author, variant: "gift_purchase", count, label: "Hội Mèo Con", headline: `Đã tặng ${count} gói hội viên Hội Mèo Con` };
  }
  return { kind: "membership", id, author, variant: "gift_redeemed", from: author.name, headline: `đã nhận gói hội viên từ ${pick(VIEWERS).name}` };
};

// Chat rate in messages per second: a slow wave, plus short spikes that produce ×N repeat bursts.
const rateAt = (t: number): number => 3.2 + 2.4 * Math.sin(t / 41_000) + (Math.sin(t / 8_500) > 0.9 ? 9 : 0);

const sockets = new Set<FakeSocket>();
const broadcast = (envelope: SequencedEvent): void => {
  const frame = JSON.stringify({ event: "chat", data: envelope });
  for (const s of sockets) if (s.acceptsChat) s.deliver(frame);
};

const generate = (from: number, to: number, live: boolean): void => {
  for (let t = from; t < to; t += 100) {
    const expected = rateAt(t) * 0.1;
    const n = Math.floor(expected) + (chance(expected % 1) ? 1 : 0);
    if (n >= 1 && Math.sin(t / 8_500) > 0.9 && t - lastBurstAt > 20_000) lastBurstAt = t;
    for (let i = 0; i < n; i++) {
      const env = push(Math.round(t + rand() * 99), makeMessage(t));
      if (live) broadcast(env);
    }
    if (t - lastPaidAt > 18_000 && chance(0.012)) {
      lastPaidAt = t;
      const env = push(t + 50, makePaid());
      if (live) broadcast(env);
    }
    if (chance(0.0008) && entries.length > 40) {
      const victim = entries[entries.length - 1 - Math.floor(rand() * 30)];
      if (victim && victim.event.kind === "message" && !victim.event.moderation) {
        const env = push(t + 60, { kind: "removed", id: victim.event.id });
        if (live) broadcast(env);
      }
    }
  }
};

// ── HTTP emulation
const bounds = (): HistoryBounds => {
  const oldest = entries[0]?.t ?? null;
  const newest = entries[entries.length - 1]?.t ?? null;
  const buckets: DensityBucket[] = [];
  const markers: HighlightMarker[] = [];
  if (oldest !== null && newest !== null) {
    const start = Math.floor(oldest / BUCKET_MS) * BUCKET_MS;
    for (let b = start; b <= newest; b += BUCKET_MS) buckets.push({ start_t: b, end_t: b + BUCKET_MS, count: 0 });
    for (const e of entries) {
      if (e.event.kind === "message") {
        const bucket = buckets[Math.floor((e.t - start) / BUCKET_MS)];
        if (bucket) bucket.count += 1;
      } else if (e.event.kind === "super_chat" || e.event.kind === "super_sticker") {
        markers.push({ seq: e.seq, t: e.t, id: e.event.id, kind: e.event.kind, amount: e.event.amount, tier: e.event.tier ?? 1, author: e.event.author.name });
      } else if (e.event.kind === "membership") {
        markers.push({ seq: e.seq, t: e.t, id: e.event.id, kind: "membership", author: e.event.author.name });
      }
    }
  }
  return {
    session: SESSION, frozen: false, oldest_t: oldest, newest_t: newest,
    oldest_seq: entries[0]?.seq ?? null, newest_seq: entries[entries.length - 1]?.seq ?? null, high_water_seq: seq,
    buckets, markers,
  };
};

const historyPage = (url: URL): HistoryPage => {
  const since = Number(url.searchParams.get("since") ?? -Infinity);
  const until = Number(url.searchParams.get("until") ?? Infinity);
  const items = entries.filter((e) => e.t >= since && e.t <= until);
  const b = bounds();
  return { session: SESSION, items, oldest_t: b.oldest_t, newest_t: b.newest_t, oldest_seq: b.oldest_seq, newest_seq: b.newest_seq, high_water_seq: seq, next_cursor: null };
};

const moderationLists = () => ({
  lists: {},
  blocked_users: [...blockedUsers],
  settings: {},
});

const respond = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const fixtureState = () => ({
      app: "ylc", session: SESSION, stopping: false,
      state: { state: "live", info: { video_id: "fixture", title: STREAM_TITLE, channel: "YLC Streamer" } },
      metrics: { captured: seq, evicted_age: 0, evicted_count: 0, evicted_bytes: 0, rejected_events: 0, upstream_errors: 0, capture_gaps: 0, subscriber_lags: 0, retained_entries: entries.length, retained_bytes: 0, active_sse: sockets.size, active_history: 0 },
});

const handleApi = async (url: URL, init?: RequestInit): Promise<Response | null> => {
  const method = (init?.method ?? "GET").toUpperCase();
  const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : {};
  const path = url.pathname;

  if (path === "/api/state") return respond(fixtureState());
  if (path === "/api/prefs") {
    if (method === "PUT") {
      if (body.lang === "en" || body.lang === "vi") lang = body.lang;
      readerPrefs = { ...readerPrefs, ...(body.reader as Partial<ReaderPrefs> | undefined) };
    }
    return respond({ lang, reader: readerPrefs });
  }
  if (path === "/api/history/bounds") return respond(bounds());
  if (path === "/api/history") return respond(historyPage(url));
  if (path.startsWith("/api/history/reveal/")) {
    const id = decodeURIComponent(path.slice("/api/history/reveal/".length));
    const text = originals.get(id);
    return text === undefined
      ? respond({ code: "history.not_found", message: "not found" }, 404)
      : respond({ session: SESSION, id, text });
  }
  if (path === "/api/moderation/lists") {
    if (method === "PUT") {
      blockedUsers.clear();
      for (const id of (body.blocked_users as string[] | undefined) ?? []) blockedUsers.add(id);
    }
    return respond(moderationLists());
  }
  if (path === "/api/moderation/block" && method === "POST") {
    const id = String(body.channel_id ?? "");
    const added = !blockedUsers.has(id);
    blockedUsers.add(id);
    return respond({ channel_id: id, added });
  }
  if (path.startsWith("/api/moderation/block/") && method === "DELETE") {
    blockedUsers.delete(decodeURIComponent(path.slice("/api/moderation/block/".length)));
    return new Response(null, { status: 204 });
  }
  return null;
};

// ── Fake chat socket (the app talks to `/api/ws` through EventStream)
class FakeSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readyState = FakeSocket.CONNECTING;
  onopen: ((ev: Event) => void) | null = null;
  onmessage: ((ev: MessageEvent) => void) | null = null;
  onerror: ((ev: Event) => void) | null = null;
  onclose: ((ev: CloseEvent) => void) | null = null;

  private readonly url: URL;
  private topics: Set<string>;

  get acceptsChat(): boolean { return this.topics.has("chat"); }

  constructor(url: string | URL) {
    this.url = new URL(url);
    this.topics = new Set((this.url.searchParams.get("topics") ?? "status,chat,tts").split(","));
    setTimeout(() => {
      if (this.readyState !== FakeSocket.CONNECTING) return;
      this.readyState = FakeSocket.OPEN;
      sockets.add(this);
      this.onopen?.(new Event("open"));
      this.replay(
        this.url.searchParams.get("snapshot") !== "0",
        this.url.searchParams.get("session"),
        this.url.searchParams.get("since_seq"),
      );
    }, 30);
  }

  deliver(frame: string): void {
    if (this.readyState === FakeSocket.OPEN) this.onmessage?.(new MessageEvent("message", { data: frame }));
  }

  private replay(snapshot: boolean, session: unknown, since: unknown): boolean {
    const cursor = typeof since === "number" ? since : typeof since === "string" ? Number(since) : -1;
    const resumed = session === SESSION && cursor >= (entries[0]?.seq ?? 1) - 1 && cursor <= seq;
    if (this.topics.has("status")) this.deliver(JSON.stringify({ event: "status", data: fixtureState() }));
    if (this.acceptsChat) {
      const items = resumed ? entries.filter((entry) => entry.seq > cursor) : snapshot ? entries.slice(-200) : [];
      for (const entry of items) this.deliver(JSON.stringify({ event: "chat", replay: true, data: entry }));
    }
    return resumed;
  }

  async send(raw: string): Promise<void> {
    const { id, method, params = {} } = JSON.parse(raw) as { id: number; method: string; params?: Record<string, unknown> };
    const request = async (path: string, init?: RequestInit): Promise<Response | null> =>
      handleApi(new URL(path, this.url), init);
    let response: Response | null;
    switch (method) {
      case "state.get":
        response = await request("/api/state");
        break;
      case "history.bounds":
        response = await request("/api/history/bounds");
        break;
      case "history.page": {
        const query = new URLSearchParams();
        for (const [key, value] of Object.entries(params)) query.set(key, String(value));
        response = await request(`/api/history?${query}`);
        break;
      }
      case "history.reveal":
        response = await request(`/api/history/reveal/${encodeURIComponent(String(params.id))}`);
        break;
      case "moderation.lists.get":
        response = await request("/api/moderation/lists");
        break;
      case "moderation.block":
        response = await request("/api/moderation/block", { method: "POST", body: JSON.stringify(params) });
        break;
      case "moderation.unblock": {
        const removed = blockedUsers.delete(String(params.channel_id));
        response = respond({ channel_id: params.channel_id, removed });
        break;
      }
      case "stream.subscribe": {
        if (Array.isArray(params.topics)) this.topics = new Set(params.topics as string[]);
        const resumed = this.replay(params.include_snapshot !== false, params.session, params.since_seq);
        response = respond({ session: SESSION, high_water_seq: seq, resumed });
        break;
      }
      case "ping":
        response = respond({ server_time_ms: Date.now() });
        break;
      default:
        response = respond({ code: "rpc.method_not_found" }, 404);
    }
    const body: unknown = response ? await response.json() : null;
    const payload = response?.ok ? { result: body } : { error: { ...(body as object), status: response?.status ?? 404 } };
    this.deliver(JSON.stringify({ jsonrpc: "2.0", id, ...payload }));
  }

  close(): void {
    this.readyState = FakeSocket.CLOSED;
    sockets.delete(this);
    this.onclose?.(new CloseEvent("close"));
  }
}

export const installReaderFixture = (): void => {
  const now = Date.now();
  rand = mulberry32(20261205);
  generate(now - HISTORY_MS, now, false);
  let filled = now;
  setInterval(() => {
    const t = Date.now();
    generate(filled, t, true);
    filled = t;
    while (entries.length && (entries[0] as SequencedEvent).t < t - RETAIN_MS) entries.shift();
  }, 100);

  const realFetch = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const raw = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    const url = new URL(raw, window.location.origin);
    if (url.origin === window.location.origin && url.pathname.startsWith("/api/")) {
      const res = await handleApi(url, init);
      if (res) return res;
    }
    return realFetch(input, init);
  };

  window.WebSocket = FakeSocket as unknown as typeof WebSocket;
  console.info("[ylc] reader fixture active: /api/* and the chat socket are simulated in this tab.");
};

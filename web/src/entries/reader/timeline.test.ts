import { describe, expect, test } from "bun:test";
import { ApiClientError } from "@/shared/api-client";
import type {
  HistoryBounds,
  HistoryPage,
  SequencedEvent,
} from "@/types/api";
import {
  clampReaderSettings,
  DEFAULT_READER_SETTINGS,
  decodeReaderPrefs,
  readerPrefsPatch,
  READER_SPEEDS,
} from "@/entries/reader/reader-settings";
import {
  HiddenFeed,
  HistoryBuffer,
  isHiddenEntry,
  matchesReaderFilter,
  MAX_BUFFER_BYTES,
  MAX_BUFFER_ENTRIES,
  MAX_PAID_CARDS,
  MAX_VISIBLE_BUBBLES,
  Playhead,
} from "@/entries/reader/timeline";

const makeMessage = (
  seq: number,
  t: number,
  text: string,
  opts: {
    session?: string;
    id?: string;
    author?: string;
    roles?: ("owner" | "moderator" | "verified" | "member")[];
  } = {},
): SequencedEvent => ({
  session: opts.session ?? "sess-1",
  seq,
  t,
  event: {
    kind: "message",
    id: opts.id ?? `msg-${seq}`,
    author: {
      name: opts.author ?? `user-${seq}`,
      roles: opts.roles ?? [],
    },
    t,
    parts: [{ text }],
  },
});

const makeSuperChat = (
  seq: number,
  t: number,
  amount: string,
  text: string,
  opts: { session?: string; id?: string; author?: string; tier?: 1 | 2 | 3 | 4 | 5 | 6 | 7 } = {},
): SequencedEvent => ({
  session: opts.session ?? "sess-1",
  seq,
  t,
  event: {
    kind: "super_chat",
    id: opts.id ?? `sc-${seq}`,
    author: {
      name: opts.author ?? `donor-${seq}`,
      roles: [],
    },
    t,
    parts: [{ text }],
    amount,
    colors: { header: "#D00000", body: "#E62117", text: "#FFFFFF" },
    tier: opts.tier ?? 7,
  },
});

const makeBounds = (
  session: string,
  oldestT: number,
  newestT: number,
  oldestSeq: number,
  newestSeq: number,
  frozen = false,
): HistoryBounds => ({
  session,
  frozen,
  oldest_t: oldestT,
  newest_t: newestT,
  oldest_seq: oldestSeq,
  newest_seq: newestSeq,
  high_water_seq: newestSeq,
  buckets: [],
  markers: [],
});

describe("HistoryBuffer caps and eviction", () => {
  test("enforces 1,000-entry combined cap and evicts entries farthest from playhead without leaking keys", () => {
    const buf = new HistoryBuffer();
    const baseT = 1_700_000_000_000;

    // Playhead anchored near seq 100 (t = baseT + 100_000).
    const anchor = baseT + 100_000;
    for (let seq = 1; seq <= 1_250; seq++) {
      buf.ingestSse(makeMessage(seq, baseT + seq * 1_000, `hello ${seq}`), {
        behindLive: false,
        paused: false,
        playheadTime: anchor,
      });
    }

    expect(buf.totalEntries).toBeLessThanOrEqual(MAX_BUFFER_ENTRIES);
    expect(buf.entryCount).toBe(MAX_BUFFER_ENTRIES);
    expect(buf.messageIndexSize).toBe(buf.entryCount);

    // Entries around the anchor (seq 100) must still be retained while far-ahead seq 1250 was evicted.
    expect(buf.getBySeq(100)).toBeDefined();
    expect(buf.getByMessageId("msg-100")).toBeDefined();
    expect(buf.getBySeq(1_250)).toBeUndefined();
    expect(buf.getByMessageId("msg-1250")).toBeUndefined();
  });

  test("enforces 2-MiB byte cap across chat entries and paid cards", () => {
    const buf = new HistoryBuffer();
    const baseT = 1_700_000_000_000;
    const bigPayload = "x".repeat(20_000);

    for (let seq = 1; seq <= 200; seq++) {
      const env =
        seq % 10 === 0
          ? makeSuperChat(seq, baseT + seq * 100, "500.000 ₫", bigPayload)
          : makeMessage(seq, baseT + seq * 100, bigPayload);
      buf.ingestSse(env, {
        behindLive: false,
        paused: false,
        playheadTime: baseT + seq * 100,
      });
    }

    expect(buf.totalBytes).toBeLessThanOrEqual(MAX_BUFFER_BYTES);
    expect(buf.totalEntries).toBeLessThanOrEqual(MAX_BUFFER_ENTRIES);
    expect(buf.messageIndexSize).toBe(buf.entryCount);
  });

  test("caps paid rail at 50 newest cards and prunes cards outside server bounds", () => {
    const buf = new HistoryBuffer();
    const baseT = 1_700_000_000_000;

    for (let seq = 1; seq <= 80; seq++) {
      buf.ingestSse(makeSuperChat(seq, baseT + seq * 1_000, "50.000 ₫", `SC ${seq}`), {
        behindLive: false,
        paused: false,
        playheadTime: baseT + seq * 1_000,
      });
    }

    expect(buf.paidCount).toBe(MAX_PAID_CARDS);
    expect(buf.paidCards[0]?.seq).toBe(80);
    expect(buf.paidCards[buf.paidCards.length - 1]?.seq).toBe(31);

    // Server retention advances to seq 60: older paid cards must prune cleanly.
    buf.applyBounds(makeBounds("sess-1", baseT + 60_000, baseT + 80_000, 60, 80));
    expect(buf.paidCount).toBe(21);
    expect(buf.paidCards[buf.paidCards.length - 1]?.seq).toBe(60);
  });
});

describe("HistoryBuffer behind-live discipline and live updates", () => {
  test("drops far-ahead unread chat while keeping paid cards, bounds, Removed, and Moderated updates", () => {
    const paidSeen: number[] = [];
    const buf = new HistoryBuffer({
      callbacks: {
        onPaidEvent: (card) => paidSeen.push(card.seq),
      },
    });
    const baseT = 1_700_000_000_000;

    // Seed initial loaded messages at t = baseT .. baseT + 2000.
    buf.ingestSse(makeMessage(1, baseT, "first"), {
      behindLive: false,
      paused: false,
      playheadTime: baseT,
    });
    buf.ingestSse(makeMessage(2, baseT + 1_000, "second"), {
      behindLive: false,
      paused: false,
      playheadTime: baseT + 1_000,
    });

    // Now paused at baseT + 1_000 while live stream jumps 60s ahead.
    const farUnread = buf.ingestSse(makeMessage(3, baseT + 60_000, "unread far ahead"), {
      behindLive: true,
      paused: true,
      playheadTime: baseT + 1_000,
    });
    expect(farUnread.reason).toBe("unread_deferred");
    expect(buf.getBySeq(3)).toBeUndefined();
    expect(buf.bounds?.newest_t).toBe(baseT + 60_000);
    expect(buf.bounds?.high_water_seq).toBe(3);

    // Paid event 65s ahead STILL lands immediately in paidCards even while paused!
    const farPaid = buf.ingestSse(makeSuperChat(4, baseT + 65_000, "100.000 ₫", "Live SC!"), {
      behindLive: true,
      paused: true,
      playheadTime: baseT + 1_000,
    });
    expect(farPaid.paidAdded).toBe(true);
    expect(buf.paidCount).toBe(1);
    expect(paidSeen).toEqual([4]);
    expect(buf.getBySeq(4)).toBeUndefined();

    // Removed event mutates loaded entry seq 1 even while paused.
    buf.ingestSse(
      {
        session: "sess-1",
        seq: 5,
        t: baseT + 66_000,
        event: { kind: "removed", id: "msg-1" },
      },
      { behindLive: true, paused: true, playheadTime: baseT + 1_000 },
    );
    expect(buf.getBySeq(1)?.removed).toBe(true);

    // Moderated event mutates loaded entry seq 2 even while paused.
    buf.ingestSse(
      {
        session: "sess-1",
        seq: 6,
        t: baseT + 67_000,
        event: {
          kind: "moderated",
          id: "msg-2",
          verdict: { action: "hide", reason: { kind: "profanity" } },
        },
      },
      { behindLive: true, paused: true, playheadTime: baseT + 1_000 },
    );
    const updated2 = buf.getBySeq(2);
    expect(updated2?.event.kind).toBe("message");
    if (updated2 && updated2.event.kind === "message") {
      expect(updated2.event.moderation?.action).toBe("hide");
    }
  });
});

describe("HistoryBuffer single in-flight abort and session isolation", () => {
  test("aborts previous in-flight request on new fetch and ignores stale-session responses", async () => {
    const signals: AbortSignal[] = [];
    const resolvers: Array<(page: HistoryPage) => void> = [];

    const buf = new HistoryBuffer({
      fetcher: (_url, signal) => {
        signals.push(signal);
        return new Promise<HistoryPage>((resolve, reject) => {
          signal.addEventListener("abort", () => {
            const abortErr = new Error("aborted");
            abortErr.name = "AbortError";
            reject(abortErr);
          });
          resolvers.push(resolve);
        });
      },
    });

    buf.reset("sess-A");

    const p1 = buf.fetchWindow({ since: 0, until: 10_000, anchorTime: 5_000 });
    expect(buf.hasInFlightRequest).toBe(true);
    expect(signals).toHaveLength(1);
    expect(signals[0]?.aborted).toBe(false);

    // Second fetch cancels first request immediately.
    const p2 = buf.fetchWindow({ since: 20_000, until: 30_000, anchorTime: 25_000 });
    expect(signals[0]?.aborted).toBe(true);
    expect(signals).toHaveLength(2);
    expect(signals[1]?.aborted).toBe(false);
    expect((await p1).status).toBe("aborted");

    // Switching session cancels p2 as well.
    buf.reset("sess-B");
    expect(signals[1]?.aborted).toBe(true);
    expect((await p2).status).toBe("aborted");

    // Even if a fetcher resolves with an old session ID, HistoryBuffer refuses to merge it.
    const p3 = buf.fetchWindow({ since: 0, until: 50_000, anchorTime: 25_000 });
    resolvers[2]?.({
      session: "sess-A",
      items: [makeMessage(1, 1000, "leaked from sess-A", { session: "sess-A" })],
      oldest_t: 1000,
      newest_t: 1000,
      oldest_seq: 1,
      newest_seq: 1,
      high_water_seq: 1,
      next_cursor: null,
    });
    const r3 = await p3;
    expect(r3.status).toBe("stale_session");
    expect(buf.entryCount).toBe(0);

    // Stale SSE event from sess-A is also ignored after reset to sess-B.
    const sseRes = buf.ingestSse(makeMessage(2, 2000, "old sse", { session: "sess-A" }), {
      behindLive: false,
      paused: false,
      playheadTime: 2000,
    });
    expect(sseRes.accepted).toBe(false);
    expect(sseRes.reason).toBe("stale_session");
    expect(buf.entryCount).toBe(0);
  });

  test("handles history.stale_session and history.cursor_expired error codes", async () => {
    let staleCount = 0;
    let expiredCount = 0;
    let nextCode = "history.stale_session";

    const buf = new HistoryBuffer({
      fetcher: async () => {
        throw new ApiClientError(409, { code: nextCode });
      },
      callbacks: {
        onStaleSession: () => {
          staleCount += 1;
        },
        onCursorExpired: () => {
          expiredCount += 1;
        },
      },
    });

    buf.reset("sess-1");
    const r1 = await buf.fetchWindow({ since: 0, until: 1000 });
    expect(r1.status).toBe("stale_session");
    expect(staleCount).toBe(1);

    nextCode = "history.cursor_expired";
    const r2 = await buf.fetchWindow({ cursor: "abc" });
    expect(r2.status).toBe("cursor_expired");
    expect(expiredCount).toBe(1);
  });
});

describe("Playhead pacing, expiry recovery, and frozen windows", () => {
  test("at 0.5x behind-live grows; at 4x it shrinks and locks to LIVE", () => {
    const ph = new Playhead({ rate: 1 });
    const t0 = 1_700_000_000_000;

    ph.setBounds({ oldest_t: t0, newest_t: t0 + 60_000, frozen: false, captureActive: true });
    expect(ph.liveLocked).toBe(true);
    expect(ph.behindLiveMs()).toBe(0);

    // Slow down to 0.5x while live edge continues advancing by 10s.
    ph.setRate(0.5);
    expect(ph.liveLocked).toBe(false);
    ph.setBounds({ oldest_t: t0, newest_t: t0 + 70_000, frozen: false, captureActive: true });
    ph.tick(10_000); // advances 5s -> t0 + 65_000
    expect(ph.time).toBe(t0 + 65_000);
    expect(ph.behindLiveMs()).toBe(5_000);

    // Another 10s real time -> advances 5s -> behind grows to 10s.
    ph.setBounds({ oldest_t: t0, newest_t: t0 + 80_000, frozen: false, captureActive: true });
    ph.tick(10_000);
    expect(ph.behindLiveMs()).toBe(10_000);

    // Speed up to 4x: over 4s real time (live moves +4s to t0+84_000, playhead moves +16s -> clamps to t0+84_000 & locks LIVE!).
    ph.setRate(4);
    ph.setBounds({ oldest_t: t0, newest_t: t0 + 84_000, frozen: false, captureActive: true });
    ph.tick(4_000);
    expect(ph.time).toBe(t0 + 84_000);
    expect(ph.liveLocked).toBe(true);
    expect(ph.behindLiveMs()).toBe(0);
  });

  test("preserves pause and rate when playhead expires and fires onExpired", () => {
    const expiredEvents: Array<{ previousTime: number; nextTime: number }> = [];
    const ph = new Playhead({
      rate: 0.25,
      onExpired: (info) => expiredEvents.push(info),
    });
    const t0 = 1_700_000_000_000;

    ph.setBounds({ oldest_t: t0, newest_t: t0 + 60_000, frozen: false, captureActive: true });
    ph.seek(t0 + 5_000);
    ph.setPaused(true);

    // Retention window evicts past t0 + 5_000 -> oldest_t is now t0 + 20_000.
    ph.setBounds({ oldest_t: t0 + 20_000, newest_t: t0 + 80_000, frozen: false, captureActive: true });

    expect(ph.time).toBe(t0 + 20_000);
    expect(ph.paused).toBe(true);
    expect(ph.rate).toBe(0.25);
    expect(ph.liveLocked).toBe(false);
    expect(expiredEvents).toEqual([{ previousTime: t0 + 5_000, nextTime: t0 + 20_000 }]);
  });

  test("never locks to LIVE when frozen and clamps seeks to bounds", () => {
    const ph = new Playhead({ rate: 2 });
    const t0 = 1_700_000_000_000;

    ph.setBounds({ oldest_t: t0, newest_t: t0 + 30_000, frozen: true, captureActive: false });
    expect(ph.liveLocked).toBe(false);

    ph.seek(t0 - 10_000);
    expect(ph.time).toBe(t0);

    ph.tick(20_000); // 20s * 2 = 40s -> hits newest_t
    expect(ph.time).toBe(t0 + 30_000);
    expect(ph.liveLocked).toBe(false);

    ph.goLive();
    expect(ph.liveLocked).toBe(false);
  });

  test("steps cleanly across all READER_SPEEDS", () => {
    const ph = new Playhead({ rate: 1 });
    const down: number[] = [];
    for (let i = 0; i < 6; i++) down.push(ph.stepRate(-1));
    expect(down[down.length - 1]).toBe(READER_SPEEDS[0]);

    const up: number[] = [];
    for (let i = 0; i < 10; i++) up.push(ph.stepRate(1));
    expect(up[up.length - 1]).toBe(READER_SPEEDS[READER_SPEEDS.length - 1]);
  });
});

describe("Visible window 40-bubble cap, repeat coalescing, and filters", () => {
  test("caps visible window at 40 bubbles and coalesces adjacent repeats into xN", () => {
    const buf = new HistoryBuffer();
    const baseT = 1_700_000_000_000;
    let seq = 1;

    // 50 unique messages
    for (let i = 0; i < 50; i++) {
      buf.ingestSse(makeMessage(seq, baseT + seq * 100, `unique-${i}`), {
        behindLive: false,
        paused: false,
        playheadTime: baseT + seq * 100,
      });
      seq += 1;
    }

    // Followed by 12 identical "666" messages
    for (let i = 0; i < 12; i++) {
      buf.ingestSse(makeMessage(seq, baseT + seq * 100, "  666 "), {
        behindLive: false,
        paused: false,
        playheadTime: baseT + seq * 100,
      });
      seq += 1;
    }

    const playheadT = baseT + seq * 100;
    const merged = buf.visibleWindow(playheadT, undefined, {
      limit: MAX_VISIBLE_BUBBLES,
      mergeRepeats: true,
    });

    expect(merged).toHaveLength(MAX_VISIBLE_BUBBLES);
    expect(merged[merged.length - 1]?.repeatCount).toBe(12);
    expect(merged[merged.length - 2]?.repeatCount).toBe(1);

    const raw = buf.visibleWindow(playheadT, undefined, {
      limit: MAX_VISIBLE_BUBBLES,
      mergeRepeats: false,
    });
    expect(raw).toHaveLength(MAX_VISIBLE_BUBBLES);
    expect(raw[raw.length - 1]?.repeatCount).toBe(1);
  });

  test("applies OR-ed reader filters and hideCommands accurately", () => {
    const buf = new HistoryBuffer();
    const t = 1_700_000_000_000;
    buf.ingestSse(makeMessage(1, t + 100, "!uptime"), { behindLive: false, paused: false, playheadTime: t + 100 });
    buf.ingestSse(makeMessage(2, t + 200, "hello streamer", { roles: ["member"] }), { behindLive: false, paused: false, playheadTime: t + 200 });
    buf.ingestSse(makeMessage(3, t + 300, "hey @anh how are you"), { behindLive: false, paused: false, playheadTime: t + 300 });
    buf.ingestSse(makeMessage(4, t + 400, "what song is this?"), { behindLive: false, paused: false, playheadTime: t + 400 });
    buf.ingestSse(makeMessage(5, t + 500, "plain chatter"), { behindLive: false, paused: false, playheadTime: t + 500 });

    const filtered = buf.visibleWindow(
      t + 600,
      (entry) =>
        matchesReaderFilter(entry, {
          onlyMembers: true,
          onlyMentions: true,
          onlyQuestions: true,
          mentionHandle: "@anh",
          hideCommands: true,
        }),
      { limit: 40 },
    );

    expect(filtered.map((item) => item.entry.seq)).toEqual([2, 3, 4]);
  });
});

describe("30 msg/s x8 burst performance", () => {
  test("processes 30 msg/s burst at x8 within bounds and under 100ms per frame", () => {
    const buf = new HistoryBuffer();
    const ph = new Playhead({ rate: 8 });
    const startT = 1_700_000_000_000;

    // 10s of high-rate stream at 30 msg/s (plus 1,200 pre-existing messages = 1,500 total)
    const totalMsgs = 1_500;
    const stepMs = Math.round(1000 / 30); // ~33ms

    const tStart = performance.now();
    for (let seq = 1; seq <= totalMsgs; seq++) {
      const ts = startT + seq * stepMs;
      const text = seq % 5 === 0 ? "666" : `burst message #${seq}`;
      buf.ingestSse(makeMessage(seq, ts, text), {
        behindLive: false,
        paused: false,
        playheadTime: ts,
      });
    }

    ph.setBounds({
      oldest_t: startT + stepMs,
      newest_t: startT + totalMsgs * stepMs,
      frozen: false,
      captureActive: true,
    });
    ph.seek(startT + 500 * stepMs);
    ph.setRate(8);

    // Simulate 120 animation frames (~2s real time = 16s stream time at 8x)
    let maxFrameMs = 0;
    for (let f = 0; f < 120; f++) {
      const f0 = performance.now();
      ph.tick(16);
      const visible = buf.visibleWindow(ph.time, undefined, {
        limit: MAX_VISIBLE_BUBBLES,
        mergeRepeats: true,
      });
      const dt = performance.now() - f0;
      if (dt > maxFrameMs) maxFrameMs = dt;
      expect(visible.length).toBeLessThanOrEqual(MAX_VISIBLE_BUBBLES);
    }
    const totalElapsed = performance.now() - tStart;

    expect(buf.totalEntries).toBeLessThanOrEqual(MAX_BUFFER_ENTRIES);
    expect(buf.totalBytes).toBeLessThanOrEqual(MAX_BUFFER_BYTES);
    expect(maxFrameMs).toBeLessThan(100);
    expect(totalElapsed).toBeLessThan(1_000);
  });
});

describe("ReaderSettings clamping and persistence", () => {
  test("clamps out-of-range values and preserves partial server patches", () => {
    const clamped = clampReaderSettings({
      fontSize: 999,
      railAutoCollapseSec: -50,
      rate: 3.1,
      density: "invalid",
      theme: "dark",
      onlyMembers: true,
    });
    expect(clamped.fontSize).toBe(38);
    expect(clamped.railAutoCollapseSec).toBe(0);
    expect(clamped.rate).toBe(4);
    expect(clamped.density).toBe("comfortable");
    expect(clamped.theme).toBe("dark");
    expect(clamped.onlyMembers).toBe(true);

    const patch = readerPrefsPatch({ fontSize: 30, theme: "dark", rate: 0.25 });
    expect(patch).toEqual({ font_size: 30, theme: "dark", rate: 0.25 });
    const loaded = decodeReaderPrefs(patch);
    expect(loaded.fontSize).toBe(30);
    expect(loaded.theme).toBe("dark");
    expect(loaded.rate).toBe(0.25);
    expect(loaded.mergeRepeats).toBe(true);
  });
});

describe("Hidden-message column split", () => {
  test("separates moderation-hidden messages from the main chat window, including verdicts applied later", () => {
    const buf = new HistoryBuffer();
    const t = 1_700_000_000_000;
    const opts = (at: number) => ({ behindLive: false, paused: false, playheadTime: at });
    buf.ingestSse(makeMessage(1, t + 100, "hello"), opts(t + 100));
    const hidden = makeMessage(2, t + 200, "bad words");
    if (hidden.event.kind === "message") {
      hidden.event.moderation = { action: "hide", reason: { kind: "blocked_user" } };
    }
    buf.ingestSse(hidden, opts(t + 200));
    buf.ingestSse(makeMessage(3, t + 300, "later hidden", { id: "late" }), opts(t + 300));
    buf.ingestSse(
      { session: "sess-1", seq: 4, t: t + 400, event: { kind: "moderated", id: "late", verdict: { action: "hide", reason: { kind: "profanity" } } } },
      opts(t + 400),
    );
    buf.ingestSse(makeSuperChat(5, t + 500, "₫50.000", "paid is never hidden"), opts(t + 500));

    const main = buf.visibleWindow(t + 600, (e) => !isHiddenEntry(e), { limit: 40 });
    const side = buf.visibleWindow(t + 600, isHiddenEntry, { limit: 40 });

    expect(main.map((item) => item.entry.seq)).toEqual([1, 5]);
    expect(side.map((item) => item.entry.seq)).toEqual([2, 3]);
  });
});

describe("HistoryBuffer lifecycle", () => {
  test("fetches again after teardown + activate (StrictMode remount)", async () => {
    let calls = 0;
    const buf = new HistoryBuffer({
      fetcher: async () => {
        calls += 1;
        return { session: "sess-1", items: [], oldest_t: null, newest_t: null, oldest_seq: null, newest_seq: null, high_water_seq: 0, next_cursor: null };
      },
    });
    buf.teardown();
    expect((await buf.fetchWindow({ since: 0, until: 1 })).status).toBe("aborted");
    buf.activate();
    expect((await buf.fetchWindow({ since: 0, until: 1 })).status).toBe("ok");
    expect(calls).toBe(1);
  });
});

describe("HiddenFeed runs to live regardless of the playhead", () => {
  const t = 1_700_000_000_000;
  const hiddenMsg = (seq: number, id: string) => {
    const env = makeMessage(seq, t + seq * 100, "hidden text", { id });
    if (env.event.kind === "message") env.event.moderation = { action: "hide", reason: { kind: "blocked_user" } };
    return env;
  };

  test("collects hidden messages, promotes later hide verdicts, and releases on allow or removal", () => {
    const feed = new HiddenFeed();
    feed.ingest(makeMessage(1, t + 100, "ordinary", { id: "a" }));
    feed.ingest(hiddenMsg(2, "b"));
    feed.ingest({ session: "sess-1", seq: 3, t: t + 300, event: { kind: "moderated", id: "a", verdict: { action: "hide", reason: { kind: "profanity" } } } });
    expect(feed.items.map((e) => e.id)).toEqual(["a", "b"]);

    feed.ingest({ session: "sess-1", seq: 4, t: t + 400, event: { kind: "moderated", id: "a", verdict: { action: "allow", reason: { kind: "profanity" } } } });
    feed.ingest({ session: "sess-1", seq: 5, t: t + 500, event: { kind: "removed", id: "b" } });
    expect(feed.items).toHaveLength(0);
  });

  test("ignores other sessions, dedupes history pages, and keeps the newest 30", () => {
    const feed = new HiddenFeed();
    for (let i = 1; i <= 35; i++) feed.ingest(hiddenMsg(i, `h${i}`));
    feed.ingest({ ...hiddenMsg(36, "other"), session: "sess-2" });
    feed.ingestPage({ session: "sess-1", items: [hiddenMsg(35, "h35")], oldest_t: null, newest_t: null, oldest_seq: null, newest_seq: null, high_water_seq: 0, next_cursor: null });
    expect(feed.items).toHaveLength(30);
    expect(feed.items[0]?.id).toBe("h6");
    expect(feed.items.at(-1)?.id).toBe("h35");
  });
});

describe("Reader timeline visibility setting", () => {
  test("is hidden by default and keeps a saved choice", () => {
    expect(DEFAULT_READER_SETTINGS.showTimeline).toBe(false);
    expect(clampReaderSettings({}).showTimeline).toBe(false);
    expect(clampReaderSettings({ showTimeline: true }).showTimeline).toBe(true);
    expect(clampReaderSettings({ showTimeline: "yes" as unknown as boolean }).showTimeline).toBe(false);
  });
});

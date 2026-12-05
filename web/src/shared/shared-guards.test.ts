import { describe, expect, test } from "bun:test";
import * as bunTest from "bun:test";
import { ApiClientError, apiJson } from "@/shared/api-client";
import {
  EventStream,
  RpcConnectionError,
  isResyncPayload,
  isSequencedEvent,
  isSessionSnapshot,
  isTtsCue,
} from "@/shared/event-stream";

interface FakeTimer {
  callback: () => void;
  delay: number;
}

class FakeWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static readonly instances: FakeWebSocket[] = [];

  readonly url: string;
  readonly sent: string[] = [];
  readyState = FakeWebSocket.CONNECTING;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent<unknown>) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;

  constructor(url: string | URL) {
    this.url = String(url);
    FakeWebSocket.instances.push(this);
  }

  open(): void {
    this.readyState = FakeWebSocket.OPEN;
    this.onopen?.(new Event("open"));
  }

  receive(frame: unknown): void {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(frame) }));
  }

  send(data: string): void {
    if (this.readyState !== FakeWebSocket.OPEN) throw new Error("socket is not open");
    this.sent.push(data);
  }

  close(): void {
    this.readyState = FakeWebSocket.CLOSED;
    this.onclose?.(new CloseEvent("close"));
  }

  disconnect(): void {
    this.close();
  }
}

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const originalWebSocket = globalThis.WebSocket;
const afterEach = (bunTest as unknown as { afterEach: (callback: () => void) => void }).afterEach;

const installFakeBrowser = (): {
  timers: Map<number, FakeTimer>;
  runNextTimer: () => void;
} => {
  let nextTimerId = 1;
  const timers = new Map<number, FakeTimer>();
  const listeners = new Map<string, Set<EventListenerOrEventListenerObject>>();
  const fakeWindow = {
    location: new URL("https://example.test/overlay/"),
    addEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      const entries = listeners.get(type) ?? new Set<EventListenerOrEventListenerObject>();
      entries.add(listener);
      listeners.set(type, entries);
    },
    removeEventListener(type: string, listener: EventListenerOrEventListenerObject) {
      listeners.get(type)?.delete(listener);
    },
    setTimeout(callback: () => void, delay = 0) {
      const id = nextTimerId++;
      timers.set(id, { callback, delay });
      return id;
    },
    clearTimeout(id: number) {
      timers.delete(id);
    },
  };

  Object.defineProperty(globalThis, "window", {
    configurable: true,
    value: fakeWindow,
  });
  Object.defineProperty(globalThis, "WebSocket", {
    configurable: true,
    value: FakeWebSocket,
  });

  return {
    timers,
    runNextTimer: () => {
      const next = [...timers.entries()].sort((a, b) => a[1].delay - b[1].delay)[0];
      if (!next) throw new Error("No pending timer");
      timers.delete(next[0]);
      next[1].callback();
    },
  };
};

afterEach(() => {
  FakeWebSocket.instances.length = 0;
  if (originalWindow) {
    Object.defineProperty(globalThis, "window", originalWindow);
  } else {
    Reflect.deleteProperty(globalThis, "window");
  }
  Object.defineProperty(globalThis, "WebSocket", {
    configurable: true,
    value: originalWebSocket,
  });
});

describe("SSE runtime schema validation", () => {
  test("accepts valid session snapshot and rejects missing state", () => {
    expect(
      isSessionSnapshot({
        app: "ylc",
        session: "s-1",
        state: { state: "live", info: { video_id: "dQw4w9WgXcQ" } },
        stopping: false,
        metrics: { captured: 1 },
      }),
    ).toBe(true);

    expect(
      isSessionSnapshot({
        app: "ylc",
        session: "s-1",
        stopping: false,
        metrics: {},
      }),
    ).toBe(false);

    expect(
      isSessionSnapshot({
        app: "ylc",
        session: "s-1",
        state: { state: "unknown_state" },
        stopping: false,
        metrics: {},
      }),
    ).toBe(false);
  });

  test("accepts valid sequenced chat event and rejects missing event or malformed fields", () => {
    expect(
      isSequencedEvent({
        session: "s-1",
        seq: 1,
        t: 1_700_000_000_000,
        event: {
          kind: "message",
          id: "m-1",
          author: { name: "@viewer", roles: [] },
          parts: [{ text: "hello" }],
        },
      }),
    ).toBe(true);

    expect(
      isSequencedEvent({
        session: "s-1",
        seq: 1,
        t: 1_700_000_000_000,
      }),
    ).toBe(false);

    expect(
      isSequencedEvent({
        session: "s-1",
        seq: 1,
        t: 1_700_000_000_000,
        event: { kind: "message", id: "m-1" },
      }),
    ).toBe(false);
  });

  test("validates tts cue and resync payloads", () => {
    expect(
      isTtsCue({ id: "c1", event_id: "m1", session: "s-1", url: "/api/tts/c1.mp3" }),
    ).toBe(true);
    expect(isTtsCue({ id: "c1" })).toBe(false);

    expect(isResyncPayload({ session: "s-1", high_water_seq: 42 })).toBe(true);
    expect(isResyncPayload({ session: "s-1" })).toBe(false);
  });
});

describe("apiJson strict response handling", () => {
  test("returns undefined on HTTP 204 and rejects unreadable 2xx bodies", async () => {
    const originalFetch = globalThis.fetch;
    try {
      globalThis.fetch = (async () => new Response(null, { status: 204 })) as unknown as typeof fetch;
      const noContent = await apiJson<void>("/api/session", { method: "DELETE" });
      expect(noContent).toBeUndefined();

      globalThis.fetch = (async () =>
        new Response("<html>not json</html>", {
          status: 200,
          headers: { "Content-Type": "text/html" },
        })) as unknown as typeof fetch;

      let caught: unknown = null;
      try {
        await apiJson("/api/prefs", { method: "PUT", body: "{}" });
      } catch (err) {
        caught = err;
      }
      expect(caught instanceof ApiClientError).toBe(true);
      expect((caught as ApiClientError).payload.code).toBe("response.invalid_json");
    } finally {
      globalThis.fetch = originalFetch;
    }
  });
});

describe("EventStream direct WebSocket RPC", () => {
  test("correlates out-of-order responses by request id", async () => {
    installFakeBrowser();
    const stream = new EventStream();
    stream.start();
    const socket = FakeWebSocket.instances[0];
    expect(socket).toBeDefined();
    socket!.open();

    const first = stream.call<string>("history.reveal", { id: "first" });
    const second = stream.call<string>("history.reveal", { id: "second" });
    const firstFrame = JSON.parse(socket!.sent[0]!) as { id: number };
    const secondFrame = JSON.parse(socket!.sent[1]!) as { id: number };

    socket!.receive({ jsonrpc: "2.0", id: secondFrame.id, result: "second-result" });
    socket!.receive({ jsonrpc: "2.0", id: firstFrame.id, result: "first-result" });

    expect(await first).toBe("first-result");
    expect(await second).toBe("second-result");
    stream.close();
  });

  test("maps structured RPC errors to ApiClientError without losing params", async () => {
    installFakeBrowser();
    const stream = new EventStream();
    stream.start();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();

    const result = stream.call("history.page", { cursor: "bad" }).catch((error: unknown) => error);
    const { id } = JSON.parse(socket.sent[0]!) as { id: number };
    socket.receive({
      jsonrpc: "2.0",
      id,
      error: { status: 409, code: "history.cursor_expired", params: { cursor: "bad", retry: true } },
    });

    const error = await result;
    expect(error instanceof ApiClientError).toBe(true);
    expect((error as ApiClientError).status).toBe(409);
    expect((error as ApiClientError).payload).toEqual({
      code: "history.cursor_expired",
      params: { cursor: "bad", retry: true },
    });
    stream.close();
  });

  test("aborts a pending call and ignores its late response", async () => {
    const { timers } = installFakeBrowser();
    const stream = new EventStream();
    stream.start();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    const controller = new AbortController();
    const aborted = stream.call("history.page", {}, { signal: controller.signal })
      .catch((error: unknown) => error);
    const { id } = JSON.parse(socket.sent[0]!) as { id: number };

    controller.abort("scrub superseded");
    expect(await aborted).toBe("scrub superseded");
    expect(timers.size).toBe(0);
    socket.receive({ jsonrpc: "2.0", id, result: { items: [] } });
    stream.close();
  });

  test("reconnects with the last chat session and sequence cursor", () => {
    const { runNextTimer } = installFakeBrowser();
    const stream = new EventStream("/api/ws", {}, {
      topics: ["status", "chat"],
      snapshot: true,
    });
    stream.start();
    const firstSocket = FakeWebSocket.instances[0]!;
    firstSocket.open();
    firstSocket.receive({
      event: "chat",
      data: {
        session: "session-7",
        seq: 42,
        t: 1_700_000_000_000,
        event: {
          kind: "message",
          id: "message-42",
          author: { name: "viewer", roles: [] },
          parts: [{ text: "hello" }],
        },
      },
    });

    firstSocket.disconnect();
    runNextTimer();
    const reconnectUrl = new URL(FakeWebSocket.instances[1]!.url);
    expect(reconnectUrl.pathname).toBe("/api/ws");
    expect(reconnectUrl.searchParams.get("topics")).toBe("status,chat");
    expect(reconnectUrl.searchParams.get("snapshot")).toBe("1");
    expect(reconnectUrl.searchParams.get("session")).toBe("session-7");
    expect(reconnectUrl.searchParams.get("since_seq")).toBe("42");
    stream.close();
  });

  test("rejects pending calls on socket loss and never touches the legacy worker API", async () => {
    installFakeBrowser();
    const legacyWorkerName = ["Shared", "Worker"].join("");
    Object.defineProperty(window, legacyWorkerName, {
      configurable: true,
      get: () => {
        throw new Error("legacy worker API must not be accessed");
      },
    });
    const stream = new EventStream();
    stream.start();
    const socket = FakeWebSocket.instances[0]!;
    socket.open();
    const pending = stream.call("state.get").catch((error: unknown) => error);

    socket.disconnect();
    expect(await pending instanceof RpcConnectionError).toBe(true);
    stream.close();
  });
});

describe("overlay always-hidden bots", () => {
  test("matches Nightbot regardless of case or leading @", async () => {
    const { isAlwaysHiddenBot } = await import("@/shared/overlay-settings");
    expect(isAlwaysHiddenBot("Nightbot")).toBe(true);
    expect(isAlwaysHiddenBot("@nightbot")).toBe(true);
    expect(isAlwaysHiddenBot(" @NIGHTBOT ")).toBe(true);
    expect(isAlwaysHiddenBot("nightbotfan")).toBe(false);
    expect(isAlwaysHiddenBot("@longphamhoang8038")).toBe(false);
  });
});

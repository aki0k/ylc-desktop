import { ApiClientError } from "@/shared/api-client";
import type { ApiErrorPayload, ResyncPayload, SequencedEvent, SessionSnapshot, TtsCue } from "@/types/api";

export interface EventStreamHandlers {
  onStatus?: (snapshot: SessionSnapshot) => void;
  onChat?: (envelope: SequencedEvent, replay: boolean) => void;
  onTts?: (cue: TtsCue) => void;
  onResync?: (resync: ResyncPayload) => void;
  onOpen?: () => void;
  onError?: (err: Event) => void;
}

const VALID_SESSION_STATES = new Set([
  "idle",
  "connecting",
  "live",
  "reconnecting",
  "ended",
  "failed",
]);

const VALID_EVENT_KINDS = new Set([
  "message",
  "super_chat",
  "super_sticker",
  "membership",
  "removed",
  "moderated",
  "status",
]);

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isAuthor = (value: unknown): boolean =>
  isRecord(value) && typeof value.name === "string" && Array.isArray(value.roles);

export const isSessionSnapshot = (value: unknown): value is SessionSnapshot => {
  if (!isRecord(value)) return false;
  if (
    typeof value.app !== "string" ||
    typeof value.session !== "string" ||
    typeof value.stopping !== "boolean" ||
    !isRecord(value.state) ||
    !isRecord(value.metrics)
  ) {
    return false;
  }
  return typeof value.state.state === "string" && VALID_SESSION_STATES.has(value.state.state);
};

export const isSequencedEvent = (value: unknown): value is SequencedEvent => {
  if (!isRecord(value)) return false;
  if (
    typeof value.session !== "string" ||
    typeof value.seq !== "number" ||
    !Number.isFinite(value.seq) ||
    typeof value.t !== "number" ||
    !Number.isFinite(value.t) ||
    !isRecord(value.event)
  ) {
    return false;
  }
  const ev = value.event;
  if (typeof ev.kind !== "string" || !VALID_EVENT_KINDS.has(ev.kind)) return false;
  switch (ev.kind) {
    case "message":
      return typeof ev.id === "string" && isAuthor(ev.author) && Array.isArray(ev.parts);
    case "super_chat":
      return (
        typeof ev.id === "string" &&
        typeof ev.amount === "string" &&
        isRecord(ev.colors) &&
        isAuthor(ev.author) &&
        Array.isArray(ev.parts)
      );
    case "super_sticker":
      return (
        typeof ev.id === "string" &&
        typeof ev.amount === "string" &&
        isRecord(ev.colors) &&
        isAuthor(ev.author) &&
        isRecord(ev.sticker)
      );
    case "membership":
      return (
        typeof ev.id === "string" &&
        typeof ev.headline === "string" &&
        typeof ev.variant === "string" &&
        isAuthor(ev.author)
      );
    case "removed":
      return typeof ev.id === "string";
    case "moderated":
      return typeof ev.id === "string" && isRecord(ev.verdict) && typeof ev.verdict.action === "string";
    case "status":
      return typeof ev.state === "string" && VALID_SESSION_STATES.has(ev.state);
    default:
      return false;
  }
};

export const isTtsCue = (value: unknown): value is TtsCue =>
  isRecord(value) &&
  typeof value.id === "string" &&
  typeof value.event_id === "string" &&
  typeof value.session === "string" &&
  typeof value.url === "string";

export const isResyncPayload = (value: unknown): value is ResyncPayload =>
  isRecord(value) &&
  typeof value.session === "string" &&
  typeof value.high_water_seq === "number" &&
  Number.isFinite(value.high_water_seq);

type StreamEventName = "status" | "chat" | "tts" | "resync";

export type StreamTopic = "status" | "chat" | "tts";

interface EventStreamOptions {
  topics?: readonly StreamTopic[];
  snapshot?: boolean;
}

interface RpcOptions {
  signal?: AbortSignal;
  timeoutMs?: number;
}

interface PendingCall {
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
}

export class RpcConnectionError extends Error {}

const RECONNECT_MIN_MS = 500;
const RECONNECT_MAX_MS = 4000;

const resolveWsUrl = (rawUrl: string): string => {
  const path = rawUrl === "/api/events" || !rawUrl ? "/api/ws" : rawUrl;
  const resolved = new URL(path, window.location.href);
  resolved.protocol = resolved.protocol === "https:" || resolved.protocol === "wss:" ? "wss:" : "ws:";
  return resolved.toString();
};

export class EventStream {
  private readonly url: string;
  private readonly handlers: EventStreamHandlers;
  private socket: WebSocket | null = null;
  private readonly options: EventStreamOptions;
  private readonly pending = new Map<number, PendingCall>();
  private nextId = 1;
  private lastSession: string | null = null;
  private lastSeq: number | null = null;
  private reconnectTimer: number | null = null;
  private reconnectDelayMs = RECONNECT_MIN_MS;
  private closed = false;
  private unloadBound = false;

  constructor(url = "/api/ws", handlers: EventStreamHandlers = {}, options: EventStreamOptions = {}) {
    this.url = url;
    this.handlers = handlers;
    this.options = options;
  }

  private handlePageUnload = (): void => {
    this.close();
  };

  get connected(): boolean {
    return this.socket?.readyState === WebSocket.OPEN;
  }

  call<T>(method: string, params: object = {}, options: RpcOptions = {}): Promise<T> {
    const { signal, timeoutMs = 8_000 } = options;
    if (signal?.aborted) return Promise.reject(signal.reason);
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return Promise.reject(new RpcConnectionError("WebSocket is disconnected"));
    }
    if (this.pending.size >= 64) return Promise.reject(new RpcConnectionError("Too many pending RPC calls"));

    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const cleanup = () => {
        this.pending.delete(id);
        window.clearTimeout(timer);
        signal?.removeEventListener("abort", abort);
      };
      const fail = (reason: unknown) => {
        cleanup();
        reject(reason);
      };
      const abort = () => fail(signal?.reason);
      const timer = window.setTimeout(() => fail(new RpcConnectionError("WebSocket RPC timed out")), timeoutMs);
      signal?.addEventListener("abort", abort, { once: true });
      this.pending.set(id, {
        resolve: (value) => {
          cleanup();
          resolve(value as T);
        },
        reject: fail,
      });
      try {
        socket.send(JSON.stringify({ jsonrpc: "2.0", id, method, params }));
      } catch (error) {
        fail(error);
      }
    });
  }

  private rejectCalls(): void {
    for (const call of this.pending.values()) call.reject(new RpcConnectionError("WebSocket closed"));
  }

  private updateSession(session: string): void {
    if (session !== this.lastSession) {
      this.lastSession = session;
      this.lastSeq = null;
    }
  }

  private buildUrl(): string {
    const url = new URL(resolveWsUrl(this.url));
    const { topics, snapshot } = this.options;
    if (topics !== undefined) url.searchParams.set("topics", topics.join(","));
    if (snapshot !== undefined) url.searchParams.set("snapshot", snapshot ? "1" : "0");
    if (this.lastSession !== null && this.lastSeq !== null) {
      url.searchParams.set("session", this.lastSession);
      url.searchParams.set("since_seq", String(this.lastSeq));
    }
    return url.toString();
  }

  private dispatchRpc(frame: Record<string, unknown>): void {
    if (typeof frame.id !== "number") return;
    const call = this.pending.get(frame.id);
    if (!call) return;
    const { error } = frame;
    if (isRecord(error) && typeof error.code === "string") {
      call.reject(new ApiClientError(typeof error.status === "number" ? error.status : 400, {
        code: error.code,
        ...(isRecord(error.params) ? { params: error.params as ApiErrorPayload["params"] } : {}),
      }));
    } else if ("result" in frame) {
      call.resolve(frame.result);
    }
  }

  private dispatchDecoded = (name: StreamEventName, decoded: unknown, replay: boolean): void => {
    switch (name) {
      case "status": {
        if (isSessionSnapshot(decoded)) {
          this.updateSession(decoded.session);
          this.handlers.onStatus?.(decoded);
        } else {
          console.warn("[ylc] ignored malformed stream 'status' payload");
        }
        break;
      }
      case "chat": {
        if (isSequencedEvent(decoded)) {
          this.updateSession(decoded.session);
          if (this.lastSeq !== null && decoded.seq <= this.lastSeq) break;
          this.lastSeq = decoded.seq;
          this.handlers.onChat?.(decoded, replay);
        } else {
          console.warn("[ylc] ignored malformed stream 'chat' payload");
        }
        break;
      }
      case "tts": {
        if (isTtsCue(decoded)) {
          this.handlers.onTts?.(decoded);
        } else {
          console.warn("[ylc] ignored malformed stream 'tts' payload");
        }
        break;
      }
      case "resync": {
        if (isResyncPayload(decoded)) {
          this.updateSession(decoded.session);
          this.handlers.onResync?.(decoded);
        } else {
          console.warn("[ylc] ignored malformed stream 'resync' payload");
        }
        break;
      }
    }
  };

  private clearReconnect = (): void => {
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  };

  private scheduleDirectReconnect = (): void => {
    if (this.closed || this.reconnectTimer !== null) return;
    const delay = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(RECONNECT_MAX_MS, this.reconnectDelayMs * 2);
    this.reconnectTimer = window.setTimeout(() => {
      this.reconnectTimer = null;
      if (!this.closed) {
        this.startDirect();
      }
    }, delay);
  };

  private startDirect = (): void => {
    if (this.closed || this.socket) return;
    let ws: WebSocket;
    try {
      ws = new WebSocket(this.buildUrl());
    } catch {
      this.handlers.onError?.(new Event("error"));
      this.scheduleDirectReconnect();
      return;
    }
    this.socket = ws;

    ws.onopen = () => {
      if (this.socket !== ws || this.closed) return;
      this.reconnectDelayMs = RECONNECT_MIN_MS;
      this.handlers.onOpen?.();
    };

    ws.onmessage = (ev: MessageEvent<unknown>) => {
      if (this.socket !== ws || this.closed || typeof ev.data !== "string") return;
      try {
        const frame: unknown = JSON.parse(ev.data);
        if (!isRecord(frame)) return;
        if (frame.jsonrpc === "2.0") {
          this.dispatchRpc(frame);
        } else if (
          frame.event === "status" ||
          frame.event === "chat" ||
          frame.event === "tts" ||
          frame.event === "resync"
        ) {
          this.dispatchDecoded(frame.event, frame.data, frame.replay === true);
        }
      } catch {
        console.warn("[ylc] ignored unparseable WebSocket frame");
      }
    };

    ws.onerror = (ev) => {
      if (this.socket !== ws || this.closed) return;
      this.handlers.onError?.(ev);
    };

    ws.onclose = () => {
      if (this.socket !== ws) return;
      this.socket = null;
      this.rejectCalls();
      if (!this.closed) {
        this.scheduleDirectReconnect();
      }
    };
  };

  start = (): void => {
    if (this.closed || this.socket) return;

    if (typeof window !== "undefined" && !this.unloadBound) {
      window.addEventListener("pagehide", this.handlePageUnload);
      window.addEventListener("beforeunload", this.handlePageUnload);
      this.unloadBound = true;
    }

    this.startDirect();
  };

  close = (): void => {
    this.closed = true;
    this.clearReconnect();
    if (typeof window !== "undefined" && this.unloadBound) {
      window.removeEventListener("pagehide", this.handlePageUnload);
      window.removeEventListener("beforeunload", this.handlePageUnload);
      this.unloadBound = false;
    }
    this.rejectCalls();
    if (this.socket) {
      this.socket.onopen = null;
      this.socket.onmessage = null;
      this.socket.onerror = null;
      this.socket.onclose = null;
      try {
        this.socket.close();
      } catch {
        // Ignore close errors.
      }
      this.socket = null;
    }
  };
}

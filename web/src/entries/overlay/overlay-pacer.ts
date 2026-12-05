const MAX_QUEUE = 64;
const MAX_SPREAD_MS = 850;
const MAX_DELAY_MS = 1_200;

interface PacerOptions<T> {
  show: (item: T) => void;
  commit: () => void;
  now?: () => number;
  requestFrame?: (callback: FrameRequestCallback) => number;
  cancelFrame?: (id: number) => void;
}

interface Entry<T> {
  item: T;
  queuedAt: number;
  releaseAt: number | null;
}

/** Releases live bursts over their capture timeline and commits row changes once per frame. */
export class OverlayPacer<T extends { id: string; t?: number | null }> {
  private readonly queue: Entry<T>[] = [];
  private frame: number | null = null;
  private readonly now: () => number;
  private readonly requestFrame: (callback: FrameRequestCallback) => number;
  private readonly cancelFrame: (id: number) => void;

  constructor(private readonly options: PacerOptions<T>) {
    this.now = options.now ?? (() => performance.now());
    this.requestFrame = options.requestFrame ?? ((callback) => window.requestAnimationFrame(callback));
    this.cancelFrame = options.cancelFrame ?? ((id) => window.cancelAnimationFrame(id));
  }

  requestCommit = (): void => {
    if (this.frame === null) this.frame = this.requestFrame(this.flush);
  };

  push = (item: T): void => {
    const existing = this.queue.find((entry) => entry.item.id === item.id);
    if (existing) {
      existing.item = item;
    } else {
      if (this.queue.length >= MAX_QUEUE) {
        const oldest = this.queue.shift();
        if (oldest) this.options.show(oldest.item);
      }
      this.queue.push({ item, queuedAt: this.now(), releaseAt: null });
    }
    this.requestCommit();
  };

  take = (id: string): T | undefined => {
    const index = this.queue.findIndex((entry) => entry.item.id === id);
    return index < 0 ? undefined : this.queue.splice(index, 1)[0]?.item;
  };

  clear = (): void => {
    if (this.frame !== null) this.cancelFrame(this.frame);
    this.frame = null;
    this.queue.length = 0;
  };

  private flush = (now: number): void => {
    const pending = this.queue.filter((entry) => entry.releaseAt === null);
    const times = pending.flatMap(({ item }) => Number.isFinite(item.t) ? [item.t!] : []);
    const first = Math.min(...times);
    const span = Math.max(...times) - first;
    const spread = span > 0 ? Math.min(MAX_SPREAD_MS, span) : Math.min(MAX_SPREAD_MS, (pending.length - 1) * 60);
    let releaseAt = now;
    for (const [index, entry] of pending.entries()) {
      const offset = times.length === pending.length && span > 0
        ? (entry.item.t! - first) / span * spread
        : pending.length > 1 ? index / (pending.length - 1) * spread : 0;
      releaseAt = Math.max(releaseAt, now + offset);
      entry.releaseAt = Math.min(entry.queuedAt + MAX_DELAY_MS, releaseAt);
    }

    while (this.queue.length > 0 && (this.queue[0]?.releaseAt ?? Infinity) <= now) {
      const entry = this.queue.shift();
      if (entry) this.options.show(entry.item);
    }
    this.options.commit();
    this.frame = null;
    if (this.queue.length > 0) this.requestCommit();
  };
}

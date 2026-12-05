const MAX_QUEUE = 64;
/** The queue aims to drain within this window, so the release gap shrinks as chat gets busier. */
const DRAIN_WINDOW_MS = 3_000;
/** Fastest pace, for very busy chat. */
const MIN_GAP_MS = 100;
/** Slowest pace, so a small batch from a quiet chat is spread out instead of landing at once. */
const MAX_GAP_MS = 1_500;

/**
 * Time between two bubbles entering the overlay, given how many are waiting: quiet chat moves
 * slowly and evenly, busy chat moves fast. The stack only moves when a bubble enters.
 */
export const releaseGapMs = (queued: number): number =>
  Math.min(MAX_GAP_MS, Math.max(MIN_GAP_MS, DRAIN_WINDOW_MS / Math.max(1, queued)));

interface PacerOptions<T> {
  show: (item: T) => void;
  commit: () => void;
  requestFrame?: (callback: FrameRequestCallback) => number;
  cancelFrame?: (id: number) => void;
}

/** Releases live bubbles one at a time at a chat-rate-adaptive pace; commits once per frame. */
export class OverlayPacer<T extends { id: string }> {
  private readonly queue: T[] = [];
  private frame: number | null = null;
  private lastReleaseAt = Number.NEGATIVE_INFINITY;
  private readonly requestFrame: (callback: FrameRequestCallback) => number;
  private readonly cancelFrame: (id: number) => void;

  constructor(private readonly options: PacerOptions<T>) {
    this.requestFrame = options.requestFrame ?? ((callback) => window.requestAnimationFrame(callback));
    this.cancelFrame = options.cancelFrame ?? ((id) => window.cancelAnimationFrame(id));
  }

  requestCommit = (): void => {
    if (this.frame === null) this.frame = this.requestFrame(this.flush);
  };

  push = (item: T): void => {
    const index = this.queue.findIndex((queued) => queued.id === item.id);
    if (index >= 0) {
      this.queue[index] = item;
    } else {
      if (this.queue.length >= MAX_QUEUE) {
        const oldest = this.queue.shift();
        if (oldest) this.options.show(oldest);
      }
      this.queue.push(item);
    }
    this.requestCommit();
  };

  take = (id: string): T | undefined => {
    const index = this.queue.findIndex((queued) => queued.id === id);
    return index < 0 ? undefined : this.queue.splice(index, 1)[0];
  };

  clear = (): void => {
    if (this.frame !== null) this.cancelFrame(this.frame);
    this.frame = null;
    this.queue.length = 0;
  };

  private flush = (now: number): void => {
    const next = this.queue[0];
    if (next !== undefined && now - this.lastReleaseAt >= releaseGapMs(this.queue.length)) {
      this.queue.shift();
      this.lastReleaseAt = now;
      this.options.show(next);
    }
    this.options.commit();
    this.frame = null;
    if (this.queue.length > 0) this.requestCommit();
  };
}

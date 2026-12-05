import { describe, expect, test } from "bun:test";
import { OverlayPacer, releaseGapMs } from "@/entries/overlay/overlay-pacer";

interface Item {
  id: string;
}

const createHarness = () => {
  let nextFrameId = 1;
  const frames = new Map<number, FrameRequestCallback>();
  const shown: string[] = [];
  let commits = 0;
  const pacer = new OverlayPacer<Item>({
    show: (item) => shown.push(item.id),
    commit: () => {
      commits += 1;
    },
    requestFrame: (callback) => {
      const id = nextFrameId++;
      frames.set(id, callback);
      return id;
    },
    cancelFrame: (id) => {
      frames.delete(id);
    },
  });

  const frameAt = (time: number): void => {
    const pending = [...frames.values()];
    frames.clear();
    for (const callback of pending) callback(time);
  };

  /** Runs one frame every 16 ms up to `end`. */
  const runUntil = (start: number, end: number): void => {
    for (let time = start; time <= end; time += 16) frameAt(time);
  };

  return { pacer, shown, frames, frameAt, runUntil, commits: () => commits };
};

describe("releaseGapMs", () => {
  test("slows down for quiet chat and speeds up as the queue grows", () => {
    expect(releaseGapMs(1)).toBe(1_500);
    expect(releaseGapMs(2)).toBe(1_500);
    expect(releaseGapMs(3)).toBe(1_000);
    expect(releaseGapMs(10)).toBe(300);
    expect(releaseGapMs(60)).toBe(100);
    expect(releaseGapMs(0)).toBe(1_500);
  });
});

describe("OverlayPacer", () => {
  test("shows the first message after a quiet spell on the next frame", () => {
    const harness = createHarness();
    harness.pacer.push({ id: "one" });

    expect(harness.shown).toEqual([]);
    harness.frameAt(16);
    expect(harness.shown).toEqual(["one"]);
    expect(harness.commits()).toBe(1);
    expect(harness.frames.size).toBe(0);
  });

  test("releases a small quiet-chat batch one bubble at a time, slowly", () => {
    const harness = createHarness();
    for (const id of ["a", "b", "c"]) harness.pacer.push({ id });

    harness.frameAt(0);
    expect(harness.shown).toEqual(["a"]);
    // Two left in the queue: 1.5 s apart.
    harness.runUntil(16, 1_400);
    expect(harness.shown).toEqual(["a"]);
    harness.runUntil(1_416, 1_520);
    expect(harness.shown).toEqual(["a", "b"]);
    harness.runUntil(1_536, 3_100);
    expect(harness.shown).toEqual(["a", "b", "c"]);
    expect(harness.frames.size).toBe(0);
  });

  test("drains a busy burst quickly but never shows two bubbles in one frame", () => {
    const harness = createHarness();
    for (let index = 0; index < 30; index += 1) harness.pacer.push({ id: `item-${index}` });

    harness.frameAt(0);
    expect(harness.shown).toEqual(["item-0"]);
    harness.frameAt(16);
    expect(harness.shown).toHaveLength(1);
    // The pace slows as the queue empties: 100 ms gaps at the head, 1.5 s for the last two.
    harness.runUntil(32, 6_000);
    expect(harness.shown.length).toBeGreaterThan(20);
    expect(harness.shown.length).toBeLessThan(30);
    harness.runUntil(6_016, 12_000);
    expect(harness.shown).toHaveLength(30);
    expect(harness.shown.at(-1)).toBe("item-29");
  });

  test("bounds overload to 64 queued items by showing the oldest immediately", () => {
    const harness = createHarness();
    for (let index = 0; index < 70; index += 1) harness.pacer.push({ id: `item-${index}` });

    expect(harness.shown).toEqual(["item-0", "item-1", "item-2", "item-3", "item-4", "item-5"]);
    harness.runUntil(0, 20_000);
    expect(harness.shown).toHaveLength(70);
    expect(new Set(harness.shown).size).toBe(70);
  });

  test("coalesces replay bypass mutations into one frame commit", () => {
    const harness = createHarness();
    for (let index = 0; index < 10; index += 1) {
      // OverlayApp applies replay rows directly, then asks the pacer for one shared commit.
      harness.pacer.requestCommit();
    }

    expect(harness.frames.size).toBe(1);
    harness.frameAt(16);
    expect(harness.shown).toEqual([]);
    expect(harness.commits()).toBe(1);
  });

  test("clear cancels the scheduled frame and discards queued messages", () => {
    const harness = createHarness();
    harness.pacer.push({ id: "cancelled" });
    harness.pacer.clear();

    expect(harness.frames.size).toBe(0);
    harness.frameAt(16);
    expect(harness.shown).toEqual([]);
    expect(harness.commits()).toBe(0);
  });
});

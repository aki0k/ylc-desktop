import { describe, expect, test } from "bun:test";
import { OverlayPacer } from "@/entries/overlay/overlay-pacer";

interface Item {
  id: string;
  t?: number | null;
}

const createHarness = () => {
  let clock = 0;
  let nextFrameId = 1;
  const frames = new Map<number, FrameRequestCallback>();
  const shown: string[] = [];
  let commits = 0;
  const pacer = new OverlayPacer<Item>({
    show: (item) => shown.push(item.id),
    commit: () => {
      commits += 1;
    },
    now: () => clock,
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
    clock = time;
    const pending = [...frames.values()];
    frames.clear();
    for (const callback of pending) callback(time);
  };

  return {
    pacer,
    shown,
    frames,
    frameAt,
    commits: () => commits,
  };
};

describe("OverlayPacer", () => {
  test("commits one live message on the first animation frame", () => {
    const harness = createHarness();
    harness.pacer.push({ id: "one", t: 1_000 });

    expect(harness.shown).toEqual([]);
    expect(harness.frames.size).toBe(1);
    harness.frameAt(16);
    expect(harness.shown).toEqual(["one"]);
    expect(harness.commits()).toBe(1);
    expect(harness.frames.size).toBe(0);
  });

  test("paces a ten-message timestamped burst across the bounded window", () => {
    const harness = createHarness();
    for (let index = 0; index < 10; index += 1) {
      harness.pacer.push({ id: `item-${index}`, t: index * 100 });
    }

    harness.frameAt(0);
    expect(harness.shown).toEqual(["item-0"]);
    harness.frameAt(425);
    expect(harness.shown).toEqual([
      "item-0",
      "item-1",
      "item-2",
      "item-3",
      "item-4",
    ]);
    harness.frameAt(850);
    expect(harness.shown).toHaveLength(10);
    expect(harness.shown.at(-1)).toBe("item-9");
  });

  test("bounds overload to 64 queued items and drains the burst by 850ms", () => {
    const harness = createHarness();
    for (let index = 0; index < 70; index += 1) {
      harness.pacer.push({ id: `item-${index}`, t: index * 100 });
    }

    expect(harness.shown).toEqual([
      "item-0",
      "item-1",
      "item-2",
      "item-3",
      "item-4",
      "item-5",
    ]);
    expect(harness.frames.size).toBe(1);
    harness.frameAt(0);
    harness.frameAt(850);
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
    harness.pacer.push({ id: "cancelled", t: 1_000 });
    harness.pacer.clear();

    expect(harness.frames.size).toBe(0);
    harness.frameAt(16);
    expect(harness.shown).toEqual([]);
    expect(harness.commits()).toBe(0);
  });
});

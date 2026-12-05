import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import "@/styles/fonts.css";
import "@/styles/tokens.css";
import "@/styles/bubble.css";
import "@/styles/overlay.css";
import { ChatBubble } from "@/components/ChatBubble";
import { useI18n } from "@/i18n";
import { EventStream } from "@/shared/event-stream";
import { OverlaySettings } from "@/shared/overlay-settings";
import { CelebrationEngine } from "@/entries/overlay/celebrate";
import { TtsPlayer } from "@/entries/overlay/tts-player";
import { OverlayPacer } from "@/entries/overlay/overlay-pacer";
import type {
  AppPrefs,
  ChatEvent,
  Lang,
  ModerationListsPayload,
  ModerationVerdict,
  ResyncPayload,
  SequencedEvent,
  SessionSnapshot,
  TtsCue,
} from "@/types/api";

type DisplayableEvent = Exclude<
  ChatEvent,
  { kind: "removed" } | { kind: "moderated" } | { kind: "status" }
>;

interface OverlayRow {
  id: string;
  event: DisplayableEvent;
  entering: boolean;
  leaving: boolean;
}

interface HeldEntry {
  id: string;
  event: DisplayableEvent;
  live: boolean;
  timerId: number;
}

const MAX_HOLD_ENTRIES = 128;

/** Rows slide to their new place (and new rows rise in from below) over this duration. */
const SLIDE_MS = 380;
/** Live rows enter one at a time, each after the previous slide has settled. */
/** Most live rows waiting to enter; beyond it the oldest plain messages are skipped. */
const SLIDE_EASE = "cubic-bezier(.2, .8, .2, 1)";
const SLIDE_ID = "ylc-slide";

/** One-line sample measured at zoom 1 to size `max` rows to the viewport height. */
const FIT_PROBE: DisplayableEvent = {
  kind: "message",
  id: "fit-probe",
  author: { name: "@ylc", roles: [], avatar: null, member: null },
  parts: [{ text: "Hi" }],
};
const FIT_ZOOM = { min: 0.2, max: 3 };
/** Keeps the oldest row clear of the top edge after sub-pixel rounding. */
const FIT_SLACK_PX = 2;
const LEAVE_DURATION_MS = 520;

const isPaidEvent = (event: DisplayableEvent): boolean =>
  event.kind === "super_chat" || event.kind === "super_sticker";

const isHiddenOnOverlay = (event: DisplayableEvent): boolean =>
  !isPaidEvent(event) && "moderation" in event && event.moderation?.action === "hide";

const applyModerationVerdict = (
  event: DisplayableEvent,
  verdict: ModerationVerdict,
): DisplayableEvent => {
  switch (event.kind) {
    case "message":
      return { ...event, moderation: verdict };
    case "super_chat":
      return { ...event, moderation: verdict };
    case "membership":
      return { ...event, moderation: verdict };
    case "super_sticker":
      return event;
  }
};

const clampHoldMs = (value: number): number => {
  if (!Number.isFinite(value)) return 0;
  return Math.round(Math.min(1500, Math.max(0, value)));
};

const prefersReducedMotion = (): boolean =>
  typeof window !== "undefined" &&
  typeof window.matchMedia === "function" &&
  window.matchMedia("(prefers-reduced-motion: reduce)").matches;

const buildPreviewSamples = (lang: Lang): DisplayableEvent[] => [
  {
    kind: "message",
    id: "preview-1",
    author: {
      name: "@minh.anh",
      roles: [],
      avatar: null,
      member: null,
    },
    parts: [
      { text: "Chào mọi người! Nay stream nét căng quá " },
      { emoji: "🔥" },
    ],
  },
  {
    kind: "message",
    id: "preview-2",
    author: {
      name: "@huy.mod",
      roles: ["moderator"],
      avatar: null,
      member: null,
    },
    parts: [{ text: "Anh em nhớ giữ lịch sự trong chat nhé!" }],
  },
  {
    kind: "message",
    id: "preview-3",
    author: {
      name: "@linh.chi",
      roles: ["member"],
      avatar: null,
      member: {
        label: lang === "en" ? "Member (8 months)" : "Hội viên (8 tháng)",
        months: 8,
      },
    },
    parts: [
      { text: "Điểm danh hội viên tháng thứ 8 nè " },
      { emoji: "💚" },
    ],
  },
  {
    kind: "membership",
    id: "preview-4",
    variant: "new_member",
    author: {
      name: "@khoa.le",
      roles: ["member"],
      avatar: null,
      member: {
        label: lang === "en" ? "New member" : "Hội viên mới",
        months: 1,
      },
    },
    headline: lang === "en" ? "Welcome new member!" : "Chào mừng hội viên mới!",
  },
  {
    kind: "super_chat",
    id: "preview-5",
    author: {
      name: "@tuan.kiet",
      roles: ["member"],
      avatar: null,
      member: {
        label: lang === "en" ? "Member (14 months)" : "Hội viên (14 tháng)",
        months: 14,
      },
    },
    amount: "₫200.000",
    tier: 5,
    colors: {
      header: "#E65100",
      body: "#F57C00",
      text: "#FFFFFF",
      header_text: "#FFFFFF",
    },
    parts: [{ text: "Chúc anh buổi tối vui vẻ, làm ván chốt hạ nào!" }],
  },
  {
    kind: "message",
    id: "preview-6",
    author: {
      name: "@YLC.Studio",
      roles: ["owner"],
      avatar: null,
      member: null,
    },
    parts: [
      { text: "Cảm ơn mọi người đã ủng hộ tối nay nha " },
      { emoji: "❤️" },
    ],
  },
  {
    kind: "message",
    id: "preview-7",
    author: { name: "@phuong", roles: [], avatar: null, member: null },
    parts: [{ text: lang === "en" ? "That last hit was clean!" : "Pha last hit hay quá!" }],
  },
  {
    kind: "message",
    id: "preview-8",
    author: { name: "@bao", roles: [], avatar: null, member: null },
    parts: [{ text: lang === "en" ? "One more game?" : "Thêm một ván nữa không?" }],
  },
];

export interface OverlayAppProps {
  settings?: OverlaySettings;
}

export const OverlayApp = ({ settings: providedSettings }: OverlayAppProps) => {
  const { lang, t } = useI18n();
  const settings = useMemo(
    () => providedSettings ?? OverlaySettings.fromSearch(window.location.search),
    [providedSettings],
  );

  const [rows, setRows] = useState<OverlayRow[]>([]);
  const [previewTick, setPreviewTick] = useState(0);
  const [speakingId, setSpeakingId] = useState<string | null>(null);
  const [fitZoom, setFitZoom] = useState(0.5);

  const overlayRef = useRef<HTMLDivElement | null>(null);
  const confettiLayerRef = useRef<HTMLDivElement | null>(null);
  const probeRef = useRef<HTMLDivElement | null>(null);
  const prevTopsRef = useRef<Map<string, number>>(new Map());

  const rowsRef = useRef<OverlayRow[]>([]);
  const heldMapRef = useRef<Map<string, HeldEntry>>(new Map());
  const fadeTimersRef = useRef<Map<string, number>>(new Map());
  const leaveTimersRef = useRef<Map<string, number>>(new Map());
  const pendingCelebrateRef = useRef<Map<string, DisplayableEvent>>(new Map());
  const celebratedIdsRef = useRef<Set<string>>(new Set());

  const sessionRef = useRef<string | null>(null);
  const holdMsRef = useRef<number>(settings.holdMs ?? 0);

  const celebrationRef = useRef<CelebrationEngine | null>(null);
  const ttsPlayerRef = useRef<TtsPlayer | null>(null);

  useEffect(() => {
    document.title = t("overlay.title");
  }, [t]);

  useEffect(() => {
    const root = document.documentElement;
    if (settings.theme !== "default") {
      root.dataset.theme = settings.theme;
    } else {
      delete root.dataset.theme;
    }

    if (settings.preview) {
      document.body.classList.add("preview", `preview-${settings.preview}`);
    }

    return () => {
      delete root.dataset.theme;
      if (settings.preview) {
        document.body.classList.remove("preview", `preview-${settings.preview}`);
      }
    };
  }, [settings.preview, settings.theme]);

  useEffect(() => {
    if (settings.preview !== null) {
      // Preview mode renders static sample rows locally; avoid holding an
      // extra SSE connection (which competes for the browser's 6-connection
      // HTTP/1.1 pool per origin when embedded inside the Control Panel).
      return;
    }

    const celebration = new CelebrationEngine({
      enabled: settings.celebrate,
      getConfettiLayer: () => confettiLayerRef.current,
    });
    celebrationRef.current = celebration;

    const ttsEnabled = settings.tts;
    const ttsPlayer = new TtsPlayer({
      enabled: ttsEnabled,
      volume: 1,
      onSpeaking: (eventId, speaking) => {
        setSpeakingId((prev) => {
          if (speaking) return eventId;
          return prev === eventId ? null : prev;
        });
      },
    });
    ttsPlayerRef.current = ttsPlayer;

    let active = true;

    const loadInitialPrefs = async (): Promise<void> => {
      let mlAvailable = false;
      try {
        const res = await fetch("/api/prefs", {
          headers: { Accept: "application/json" },
        });
        if (res.ok && active) {
          const prefs = (await res.json()) as AppPrefs & {
            overlay_hold_ms?: number;
          };
          if (typeof prefs.tts?.volume === "number") {
            ttsPlayer.setVolume(prefs.tts.volume);
          }
          if (typeof prefs.tts?.rate === "number") {
            ttsPlayer.setRate(prefs.tts.rate);
          }
          mlAvailable = Boolean(prefs.ml_status?.available);
          if (
            settings.holdMs === null &&
            typeof prefs.overlay_hold_ms === "number"
          ) {
            holdMsRef.current = mlAvailable
              ? clampHoldMs(prefs.overlay_hold_ms)
              : 0;
            return;
          }
        }
      } catch {
        // Control server may be unavailable in standalone preview.
      }

      if (!active || settings.holdMs !== null) return;

      try {
        const res = await fetch("/api/moderation/lists", {
          headers: { Accept: "application/json" },
        });
        if (res.ok && active) {
          const payload = (await res.json()) as ModerationListsPayload;
          const mod = payload.settings;
          if (mod && mod.enabled && mod.ml_enabled && mlAvailable) {
            holdMsRef.current = clampHoldMs(mod.overlay_hold_ms);
          } else {
            holdMsRef.current = 0;
          }
        }
      } catch {
        // Moderation endpoint optional or unavailable.
      }
    };

    void loadInitialPrefs();

    const clearTimerMap = (map: Map<string, number>): void => {
      for (const timerId of map.values()) {
        window.clearTimeout(timerId);
      }
      map.clear();
    };

    const clearRowTimers = (id: string): void => {
      const fadeId = fadeTimersRef.current.get(id);
      if (fadeId !== undefined) {
        window.clearTimeout(fadeId);
        fadeTimersRef.current.delete(id);
      }
      const leaveId = leaveTimersRef.current.get(id);
      if (leaveId !== undefined) {
        window.clearTimeout(leaveId);
        leaveTimersRef.current.delete(id);
      }
    };

    let rowsDirty = false;
    const updateRows = (updater: (prev: OverlayRow[]) => OverlayRow[]): void => {
      const next = updater(rowsRef.current);
      if (next === rowsRef.current) return;
      rowsRef.current = next;
      rowsDirty = true;
      pace.requestCommit();
    };

    const removeRowImmediate = (id: string): void => {
      clearRowTimers(id);
      pendingCelebrateRef.current.delete(id);
      updateRows((prev) => {
        if (!prev.some((row) => row.id === id)) return prev;
        return prev.filter((row) => row.id !== id);
      });
    };

    const startLeave = (id: string): void => {
      const fadeId = fadeTimersRef.current.get(id);
      if (fadeId !== undefined) {
        window.clearTimeout(fadeId);
        fadeTimersRef.current.delete(id);
      }

      if (!rowsRef.current.some((row) => row.id === id)) return;
      if (leaveTimersRef.current.has(id)) return;

      if (prefersReducedMotion()) {
        removeRowImmediate(id);
        return;
      }

      updateRows((prev) =>
        prev.map((row) =>
          row.id === id ? { ...row, entering: false, leaving: true } : row,
        ),
      );

      const leaveTimer = window.setTimeout(() => {
        leaveTimersRef.current.delete(id);
        removeRowImmediate(id);
      }, LEAVE_DURATION_MS);
      leaveTimersRef.current.set(id, leaveTimer);
    };

    const scheduleFade = (id: string): void => {
      if (settings.fade <= 0) return;
      const existing = fadeTimersRef.current.get(id);
      if (existing !== undefined) {
        window.clearTimeout(existing);
      }
      const timerId = window.setTimeout(() => {
        fadeTimersRef.current.delete(id);
        startLeave(id);
      }, settings.fade * 1000);
      fadeTimersRef.current.set(id, timerId);
    };

    const showRow = (event: DisplayableEvent, live: boolean): void => {
      if (isHiddenOnOverlay(event)) return;

      if (
        live &&
        settings.celebrate &&
        CelebrationEngine.isCelebrated(event) &&
        !celebratedIdsRef.current.has(event.id)
      ) {
        pendingCelebrateRef.current.set(event.id, event);
      }

      updateRows((prev) => {
        const existingIndex = prev.findIndex((row) => row.id === event.id);
        let next: OverlayRow[];
        if (existingIndex >= 0) {
          next = prev.map((row, idx) =>
            idx === existingIndex ? { ...row, event } : row,
          );
        } else {
          next = [
            ...prev,
            {
              id: event.id,
              event,
              entering: live,
              leaving: false,
            },
          ];
        }

        // One row beyond `max` stays mounted above the top edge, so the oldest
        // visible row can slide out instead of vanishing.
        const keep = settings.max + 1;
        if (next.length > keep) {
          const evicted = next.slice(0, next.length - keep);
          for (const item of evicted) {
            clearRowTimers(item.id);
            pendingCelebrateRef.current.delete(item.id);
          }
          next = next.slice(next.length - keep);
        }

        return next;
      });

      scheduleFade(event.id);
    };

    const pace = new OverlayPacer<DisplayableEvent>({
      show: (event) => showRow(event, true),
      commit: () => {
        if (!rowsDirty) return;
        rowsDirty = false;
        setRows(rowsRef.current);
      },
    });

    const commitVisible = (event: DisplayableEvent, live: boolean): void => {
      // Replays, edits, and rows released from the ML hold window commit on the
      // next frame. Hold already delayed them, so pacing must not add stagger.
      if (!live || holdMsRef.current > 0 || rowsRef.current.some((row) => row.id === event.id)) {
        showRow(event, live);
        return;
      }
      pace.push(event);
    };

    const flushHeldEntry = (id: string): void => {
      const entry = heldMapRef.current.get(id);
      if (!entry) return;
      window.clearTimeout(entry.timerId);
      heldMapRef.current.delete(id);
      commitVisible(entry.event, entry.live);
    };

    const holdEvent = (event: DisplayableEvent, live: boolean): void => {
      const heldMap = heldMapRef.current;

      const existing = heldMap.get(event.id);
      if (existing) {
        window.clearTimeout(existing.timerId);
        heldMap.delete(event.id);
      }

      while (heldMap.size >= MAX_HOLD_ENTRIES) {
        const oldestKey = heldMap.keys().next().value;
        if (oldestKey === undefined) break;
        flushHeldEntry(oldestKey);
      }

      const timerId = window.setTimeout(() => {
        flushHeldEntry(event.id);
      }, holdMsRef.current);

      heldMap.set(event.id, {
        id: event.id,
        event,
        live,
        timerId,
      });
    };

    const resetAll = (nextSession: string | null): void => {
      pace.clear();
      for (const entry of heldMapRef.current.values()) {
        window.clearTimeout(entry.timerId);
      }
      heldMapRef.current.clear();

      clearTimerMap(fadeTimersRef.current);
      clearTimerMap(leaveTimersRef.current);
      pendingCelebrateRef.current.clear();
      celebratedIdsRef.current.clear();

      rowsRef.current = [];
      rowsDirty = true;
      if (active) pace.requestCommit();
      setSpeakingId(null);

      ttsPlayer.reset();
      celebration.clear();

      sessionRef.current = nextSession;
    };

    const handleModerated = (id: string, verdict: ModerationVerdict): void => {
      const held = heldMapRef.current.get(id);
      if (held) {
        window.clearTimeout(held.timerId);
        heldMapRef.current.delete(id);
        const updated = applyModerationVerdict(held.event, verdict);
        if (!isHiddenOnOverlay(updated)) {
          commitVisible(updated, held.live);
        }
        return;
      }

      const queued = pace.take(id);
      if (queued) {
        const updated = applyModerationVerdict(queued, verdict);
        if (!isHiddenOnOverlay(updated)) commitVisible(updated, true);
        return;
      }

      const existingRow = rowsRef.current.find((row) => row.id === id);
      if (!existingRow) return;

      const updated = applyModerationVerdict(existingRow.event, verdict);
      if (isHiddenOnOverlay(updated)) {
        removeRowImmediate(id);
        return;
      }

      updateRows((prev) =>
        prev.map((row) => (row.id === id ? { ...row, event: updated } : row)),
      );
    };

    const handleRemoved = (id: string): void => {
      const held = heldMapRef.current.get(id);
      if (held) {
        window.clearTimeout(held.timerId);
        heldMapRef.current.delete(id);
        return;
      }
      if (pace.take(id)) return;
      startLeave(id);
    };

    const handleChat = (envelope: SequencedEvent, isReplay: boolean): void => {
      if (sessionRef.current !== null && envelope.session !== sessionRef.current) {
        resetAll(envelope.session);
      } else if (sessionRef.current === null) {
        sessionRef.current = envelope.session;
      }

      const ev = envelope.event;
      if (ev.kind === "status") return;
      if (ev.kind === "removed") {
        handleRemoved(ev.id);
        return;
      }
      if (ev.kind === "moderated") {
        handleModerated(ev.id, ev.verdict);
        return;
      }

      if (!settings.matches(ev)) return;
      if (isHiddenOnOverlay(ev)) return;

      if (!isReplay && holdMsRef.current > 0 && ev.kind !== "super_sticker") {
        holdEvent(ev, true);
      } else {
        commitVisible(ev, !isReplay);
      }
    };

    const handleStatus = (snapshot: SessionSnapshot): void => {
      if (sessionRef.current !== null && snapshot.session !== sessionRef.current) {
        resetAll(snapshot.session);
      } else if (sessionRef.current === null) {
        sessionRef.current = snapshot.session;
      }
    };

    const handleResync = (resync: ResyncPayload): void => {
      if (resync.session !== sessionRef.current) resetAll(resync.session);
    };

    const handleTts = (cue: TtsCue): void => {
      if (!ttsEnabled) return;
      if (sessionRef.current !== null && cue.session !== sessionRef.current) {
        return;
      }
      ttsPlayer.enqueue(cue);
    };

    const stream = new EventStream("/api/ws", {
      onStatus: handleStatus,
      onChat: handleChat,
      onTts: handleTts,
      onResync: handleResync,
    }, { topics: ["status", "chat", "tts"], snapshot: true });
    stream.start();

    return () => {
      active = false;
      stream.close();
      resetAll(null);
      ttsPlayer.dispose();
      celebration.dispose();
      ttsPlayerRef.current = null;
      celebrationRef.current = null;
    };
  }, [settings]);

  useLayoutEffect(() => {
    const pending = pendingCelebrateRef.current;
    const container = overlayRef.current;
    const celebration = celebrationRef.current;
    if (!container || !celebration || pending.size === 0) return;

    const children = Array.from(container.children);
    for (const [id, ev] of Array.from(pending.entries())) {
      const node = children.find(
        (child): child is HTMLElement =>
          child instanceof HTMLElement && child.dataset.id === id,
      );
      if (node) {
        pending.delete(id);
        celebratedIdsRef.current.add(id);
        celebration.play(node, ev);
      }
    }
  }, [rows]);

  useEffect(() => {
    if (!settings.preview) return;
    const timer = window.setInterval(() => setPreviewTick((tick) => tick + 1), 1800);
    return () => window.clearInterval(timer);
  }, [settings.preview]);

  const previewSamples = useMemo(
    () => settings.preview ? buildPreviewSamples(lang).filter(settings.matches) : [],
    [lang, settings],
  );

  const previewRows = useMemo<OverlayRow[]>(() => {
    const count = Math.min(settings.max + 1, previewSamples.length);
    const out: OverlayRow[] = [];
    for (let index = 0; index < count; index += 1) {
      const sequence = previewTick + previewSamples.length - count + index;
      const event = previewSamples[sequence % previewSamples.length];
      if (!event) continue;
      const id = `${event.id}-${sequence}`;
      out.push({
        id,
        event: { ...event, id },
        entering: previewTick > 0 && index === count - 1,
        leaving: false,
      });
    }
    return out;
  }, [previewSamples, previewTick, settings.max]);

  const displayedRows = rows.length > 0 ? rows : previewRows;

  useLayoutEffect(() => {
    const container = overlayRef.current;
    if (!container || displayedRows.length === 0) return;

    const children = Array.from(container.children) as HTMLElement[];
    const updateVisibleRows = () => {
      for (const child of children) child.style.removeProperty("zoom");

      const newest = children.at(-1);
      if (newest && newest.offsetTop < 0 && container.clientHeight > 0) {
        // Rewrap tall messages across the full source width at the largest fitting size.
        let fits = 0;
        let tooLarge = 1;
        for (let step = 0; step < 8; step += 1) {
          const zoom = (fits + tooLarge) / 2;
          newest.style.zoom = String(zoom);
          if (newest.offsetTop < 0) {
            tooLarge = zoom;
          } else {
            fits = zoom;
          }
        }
        newest.style.zoom = String(fits || tooLarge);
      }

      const firstShown = children.length - settings.max;
      const overflow = children.map(
        (child, index) => child !== newest && (index < firstShown || child.offsetTop < 0),
      );
      for (const [index, child] of children.entries()) {
        child.toggleAttribute("data-overflow", overflow[index]);
      }
    };

    updateVisibleRows();
    const observer = new ResizeObserver(updateVisibleRows);
    observer.observe(container);
    for (const child of children) observer.observe(child);
    return () => observer.disconnect();
  }, [displayedRows, settings.max]);

  // FLIP: each row starts where it was drawn last frame and glides to its new
  // place, so a new message pushes the stack up like an endless scroll.
  useLayoutEffect(() => {
    const container = overlayRef.current;
    if (!container) return;
    const prevTops = prevTopsRef.current;
    const nextTops = new Map<string, number>();
    const animate = !prefersReducedMotion();
    const gap = Number.parseFloat(getComputedStyle(container).rowGap) || 0;
    const children = Array.from(container.children) as HTMLElement[];

    for (const [index, el] of children.entries()) {
      const row = displayedRows[index];
      if (!row) continue;
      const top = el.offsetTop;
      nextTops.set(row.id, top);
      if (!animate) continue;

      // Offset of a slide still in flight, so retargeting stays continuous.
      const transform = getComputedStyle(el).transform;
      const inFlight = transform && transform !== "none" ? new DOMMatrixReadOnly(transform).m42 : 0;
      const prev = prevTops.get(row.id);

      let from: Keyframe | null = null;
      if (prev !== undefined) {
        const delta = prev + inFlight - top;
        if (Math.abs(delta) > 0.5) from = { transform: `translateY(${delta}px)` };
      } else if (row.entering) {
        from = { transform: `translateY(${el.offsetHeight + gap}px)`, opacity: 0 };
      }
      if (!from) continue;

      for (const running of el.getAnimations()) {
        if (running.id === SLIDE_ID) running.cancel();
      }
      const to: Keyframe = "opacity" in from ? { transform: "none", opacity: 1 } : { transform: "none" };
      const slide = el.animate([from, to], { duration: SLIDE_MS, easing: SLIDE_EASE });
      slide.id = SLIDE_ID;
    }

    prevTopsRef.current = nextTops;
  }, [displayedRows]);

  // Zoom so that exactly `max` one-line messages fill the frame; taller messages
  // then push the oldest rows out through the overflow check above.
  useLayoutEffect(() => {
    const probe = probeRef.current;
    const row = probe?.firstElementChild;
    if (!probe || !(row instanceof HTMLElement)) return;

    const fit = () => {
      const rowHeight = row.getBoundingClientRect().height;
      const gap = Number.parseFloat(getComputedStyle(probe).rowGap) || 0;
      const available = window.innerHeight - FIT_SLACK_PX;
      if (rowHeight <= 0 || available <= 0) return;
      const needed = settings.max * rowHeight + (settings.max - 1) * gap;
      const next = Math.min(FIT_ZOOM.max, Math.max(FIT_ZOOM.min, available / needed));
      setFitZoom((prev) => (Math.abs(prev - next) < 0.001 ? prev : next));
    };

    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(row);
    window.addEventListener("resize", fit);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", fit);
    };
  }, [settings.max, settings.theme, settings.avatar]);

  const overlayClassName = [
    "overlay",
    !settings.avatar ? "no-avatar" : "",
    !settings.badges ? "no-badges" : "",
    settings.align === "right" ? "align-right" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <>
      <div id="confetti-layer" ref={confettiLayerRef} aria-hidden="true" />
      <div ref={probeRef} className={`${overlayClassName} overlay-probe`} aria-hidden="true">
        <ChatBubble event={FIT_PROBE} mode="overlay" />
      </div>
      <div
        id="overlay"
        ref={overlayRef}
        className={overlayClassName}
        style={{ "--scale": fitZoom } as CSSProperties}
        aria-live="polite"
      >
        {displayedRows.map((row) => (
          <ChatBubble
            key={row.id}
            event={row.event}
            mode="overlay"
            speaking={speakingId === row.id}
            leaving={row.leaving}
          />
        ))}
      </div>
    </>
  );
};

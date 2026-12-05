import "@/styles/fonts.css";
import "@/styles/tokens.css";
import "@/styles/app.css";
import "@/styles/scrollbar.css";
import "@/styles/bubble.css";
import "@/styles/reader.css";
import "@/entries/reader/reader-overrides.css";

import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { ChatBubble, COLORS, GlyphToken, PinnedCard } from "@/components/ChatBubble";
import { showToast } from "@/components/ToastHost";
import { useI18n } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import { EventStream, RpcConnectionError } from "@/shared/event-stream";
import type {
  BlockUserResponse,
  HistoryBounds,
  HistoryPage,
  ModerationListsPayload,
  ModerationReason,
  PaidTier,
  RevealResponse,
  SessionSnapshot,
} from "@/types/api";
import {
  DEFAULT_READER_SETTINGS,
  loadReaderSettings,
  readerDisplayPx,
  parseHighlightKeywords,
  READER_SPEEDS,
  saveReaderSettings,
  type ReaderSettingsState,
  type ReaderSpeed,
} from "@/entries/reader/reader-settings";
import { ModeratedColumn } from "@/entries/reader/ModeratedColumn";
import { ScrubBar } from "@/entries/reader/ScrubBar";
import {
  formatClockDelta,
  HiddenFeed,
  HistoryBuffer,
  isHiddenEntry,
  matchesReaderFilter,
  MAX_VISIBLE_BUBBLES,
  Playhead,
  type PaidCardEntry,
  type VisibleItem,
} from "@/entries/reader/timeline";

type NoticeKind = "expired" | "frozen" | "error" | "resyncing";

interface NoticeState {
  kind: NoticeKind;
  dismissed: boolean;
}

interface PlayheadSnapshot {
  time: number | null;
  oldestT: number | null;
  newestT: number | null;
  rate: ReaderSpeed;
  paused: boolean;
  hoverPaused: boolean;
  liveLocked: boolean;
  frozen: boolean;
  behindMs: number;
}

const SPEED_MENU_ORDER: readonly ReaderSpeed[] = [...READER_SPEEDS].reverse();

const PAID_DOT_FALLBACK: Record<PaidTier, { bg: string; fg: string }> = {
  1: { bg: "#1E88E5", fg: "#FFFFFF" },
  2: { bg: "#00E5FF", fg: "#0B1A1F" },
  3: { bg: "#1DE9B6", fg: "#08201B" },
  4: { bg: "#FFCA28", fg: "#231A00" },
  5: { bg: "#F57C00", fg: "#FFFFFF" },
  6: { bg: "#E91E63", fg: "#FFFFFF" },
  7: { bg: "#E62117", fg: "#FFFFFF" },
};

const isSessionCaptureActive = (snap: SessionSnapshot | null): boolean => {
  if (!snap) return true;
  const st = snap.state.state;
  return st === "live" || st === "connecting" || st === "reconnecting";
};

const isEditableElement = (target: EventTarget | null): boolean => {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return target.isContentEditable;
};

const dotStyleForCard = (card: PaidCardEntry): { bg: string; fg: string; label: string } => {
  if (card.event.kind === "membership") {
    return { bg: COLORS.mem, fg: "#FFFFFF", label: "M" };
  }
  const fb = PAID_DOT_FALLBACK[card.event.tier ?? 1];
  return {
    bg: card.event.colors.body ?? fb.bg,
    fg: card.event.colors.text ?? fb.fg,
    label: card.event.amount.slice(0, 3),
  };
};

export const ReaderApp = () => {
  const { lang, setLang, t, tError } = useI18n();

  const [settings, setSettings] = useState<ReaderSettingsState>(() => ({ ...DEFAULT_READER_SETTINGS }));
  const settingsRef = useRef(settings);
  const settingsEdits = useRef<Partial<ReaderSettingsState>>({});
  const settingsReady = useRef(false);
  const streamRef = useRef<EventStream | null>(null);

  const requestRpc = useCallback(async <T,>(
    method: string, params: object, path: string, init?: RequestInit,
  ): Promise<T> => {
    const stream = streamRef.current;
    if (stream?.connected) {
      try {
        return await stream.call<T>(method, params, { signal: init?.signal ?? undefined });
      } catch (error) {
        // Retrying a write after disconnect could replay an already committed change.
        if (!(error instanceof RpcConnectionError) || init?.method) throw error;
      }
    }
    return apiJson<T>(path, init);
  }, []);

  const [sessionSnap, setSessionSnap] = useState<SessionSnapshot | null>(null);
  const sessionSnapRef = useRef<SessionSnapshot | null>(null);
  sessionSnapRef.current = sessionSnap;

  const [notice, setNotice] = useState<NoticeState | null>(null);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [speedOpen, setSpeedOpen] = useState(false);
  const [railCollapsed, setRailCollapsed] = useState(true);
  const [railUnreadNew, setRailUnreadNew] = useState(false);
  const [freshPaidSeq, setFreshPaidSeq] = useState<number | null>(null);
  const [speakingId, setSpeakingId] = useState<string | null>(null);
  const [revealedTexts, setRevealedTexts] = useState<Record<string, string>>({});

  const [visibleItems, setVisibleItems] = useState<VisibleItem[]>([]);
  const [hiddenItems, setHiddenItems] = useState<VisibleItem[]>([]);
  // null until the moderation lists load; the column then falls back to the verdict reason.
  const [blockedUsers, setBlockedUsers] = useState<ReadonlySet<string> | null>(null);
  const [busyChannel, setBusyChannel] = useState<string | null>(null);
  const [paidCards, setPaidCards] = useState<readonly PaidCardEntry[]>([]);
  const [boundsState, setBoundsState] = useState<HistoryBounds | null>(null);
  const [playheadView, setPlayheadView] = useState<PlayheadSnapshot>({
    time: null,
    oldestT: null,
    newestT: null,
    rate: settings.rate,
    paused: false,
    hoverPaused: false,
    liveLocked: true,
    frozen: false,
    behindMs: 0,
  });

  const [scrolledUp, setScrolledUp] = useState(false);
  const [canScrollHistory, setCanScrollHistory] = useState(false);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const hoveringListRef = useRef(false);
  const scrolledUpRef = useRef(false);
  const programmaticScrollRef = useRef(false);
  const speedBoxRef = useRef<HTMLDivElement | null>(null);
  const railAutoTimerRef = useRef<number | null>(null);
  const speakingTimerRef = useRef<number | null>(null);
  const dirtyRef = useRef(true);
  const filterVersionRef = useRef(0);
  const lastRenderedVersionRef = useRef(-1);
  const lastRenderedFilterRef = useRef(-1);
  const lastRenderedTimeRef = useRef<number | null>(null);
  const lastUiSyncMsRef = useRef(0);

  const highlightKeywords = useMemo(
    () => parseHighlightKeywords(settings.highlightKeywords),
    [settings.highlightKeywords],
  );

  const clearRailAutoTimer = useCallback(() => {
    if (railAutoTimerRef.current !== null) {
      window.clearTimeout(railAutoTimerRef.current);
      railAutoTimerRef.current = null;
    }
  }, []);

  const scheduleRailAutoCollapse = useCallback(() => {
    clearRailAutoTimer();
    const sec = settingsRef.current.railAutoCollapseSec;
    if (settingsRef.current.railLocked || sec <= 0) return;
    railAutoTimerRef.current = window.setTimeout(() => {
      railAutoTimerRef.current = null;
      if (!settingsRef.current.railLocked) {
        setRailCollapsed(true);
      }
    }, sec * 1000);
  }, [clearRailAutoTimer]);

  const handlePaidEventRef = useRef<(card: PaidCardEntry) => void>(() => {});
  handlePaidEventRef.current = (card: PaidCardEntry) => {
    setFreshPaidSeq(card.seq);
    setRailUnreadNew(true);
  };

  const handleExpiredRef = useRef<() => void>(() => {});
  handleExpiredRef.current = () => {
    setNotice({ kind: "expired", dismissed: false });
  };

  const hiddenFeedRef = useRef<HiddenFeed>(new HiddenFeed());
  const hiddenRevisionRef = useRef(-1);

  const bufferRef = useRef<HistoryBuffer | null>(null);
  if (bufferRef.current === null) {
    bufferRef.current = new HistoryBuffer({
      // Tee every fetched history page into the hidden-message feed.
      fetcher: async (url, signal) => {
        const query = new URL(url, window.location.href).searchParams;
        const params: Record<string, string | number> = {};
        for (const [key, value] of query) {
          params[key] = ["since", "until", "limit"].includes(key) ? Number(value) : value;
        }
        const page = await requestRpc<HistoryPage>("history.page", params, url, { signal });
        if (!signal?.aborted && (bufferRef.current?.session === null || bufferRef.current?.session === page.session)) {
          hiddenFeedRef.current.ingestPage(page);
        }
        return page;
      },
      callbacks: {
        onPaidEvent: (card) => handlePaidEventRef.current(card),
        onStaleSession: () => {
          setNotice({ kind: "resyncing", dismissed: false });
          void fetchBoundsRef.current();
        },
        onCursorExpired: () => {
          setNotice({ kind: "expired", dismissed: false });
          void fetchBoundsRef.current();
        },
        onChange: () => {
          dirtyRef.current = true;
        },
      },
    });
  }

  const playheadRef = useRef<Playhead | null>(null);
  if (playheadRef.current === null) {
    playheadRef.current = new Playhead({
      rate: settings.rate,
      onExpired: () => handleExpiredRef.current(),
    });
  }

  const persistSettings = useCallback((patch: Partial<ReaderSettingsState>) => {
    void saveReaderSettings(patch).catch((error: unknown) => {
      showToast(error instanceof ApiClientError ? tError(error.payload) : t("error.unknown"), "err");
    });
  }, [t, tError]);
  const persistSettingsRef = useRef(persistSettings);
  persistSettingsRef.current = persistSettings;

  useEffect(() => {
    const abort = new AbortController();
    void loadReaderSettings(abort.signal)
      .then((saved) => {
        if (abort.signal.aborted) return;
        const next = { ...saved, ...settingsEdits.current };
        settingsRef.current = next;
        setSettings(next);
        playheadRef.current?.setRate(next.rate);
        dirtyRef.current = true;
      })
      .catch(() => {})
      .finally(() => {
        if (abort.signal.aborted) return;
        settingsReady.current = true;
        if (Object.keys(settingsEdits.current).length > 0) {
          persistSettingsRef.current(settingsEdits.current);
          settingsEdits.current = {};
        }
      });
    return () => abort.abort();
  }, []);

  const updateSettings = useCallback((patch: Partial<ReaderSettingsState>) => {
    const next = { ...settingsRef.current, ...patch };
    settingsRef.current = next;
    setSettings(next);
    if (settingsReady.current) persistSettingsRef.current(patch);
    else settingsEdits.current = { ...settingsEdits.current, ...patch };
  }, []);

  // Keep document title, theme, and density synchronized with settings and language.
  useEffect(() => {
    document.title = t("reader.page_title");
  }, [t]);

  useEffect(() => {
    document.documentElement.dataset.readerTheme = settings.theme;
    document.documentElement.dataset.theme = settings.theme === "dark" ? "dark" : "default";
    document.body.classList.toggle("density-compact", settings.density === "compact");
  }, [settings.theme, settings.density]);

  // Mark filter version dirty when filter settings change.
  useEffect(() => {
    filterVersionRef.current += 1;
    dirtyRef.current = true;
  }, [
    settings.onlyMembers,
    settings.onlyMentions,
    settings.onlyQuestions,
    settings.mentionHandle,
    settings.hideCommands,
    settings.mergeRepeats,
  ]);

  // A pinned rail stays open; otherwise it only opens when the strip is clicked.
  useEffect(() => {
    if (settings.railLocked) setRailCollapsed(false);
  }, [settings.railLocked]);

  // Manage rail auto-collapse timer when rail state / lock / delay changes.
  useEffect(() => {
    if (railCollapsed || settings.railLocked || settings.railAutoCollapseSec <= 0) {
      clearRailAutoTimer();
      return;
    }
    scheduleRailAutoCollapse();
    return () => clearRailAutoTimer();
  }, [
    railCollapsed,
    settings.railLocked,
    settings.railAutoCollapseSec,
    clearRailAutoTimer,
    scheduleRailAutoCollapse,
  ]);

  // Sync playhead snapshot & visible items into React state (coalesced per frame).
  const flushViewToReact = useCallback((force = false) => {
    const buffer = bufferRef.current;
    const playhead = playheadRef.current;
    if (!buffer || !playhead) return;

    const currentSettings = settingsRef.current;
    const channelHint =
      sessionSnapRef.current?.state.state === "live"
        ? sessionSnapRef.current.state.info.channel
        : null;

    const bufVer = buffer.version;
    const fltVer = filterVersionRef.current;
    const timeChanged =
      lastRenderedTimeRef.current === null ||
      playhead.time === null ||
      Math.abs(playhead.time - lastRenderedTimeRef.current) >= 120;

    if (
      force ||
      dirtyRef.current ||
      bufVer !== lastRenderedVersionRef.current ||
      fltVer !== lastRenderedFilterRef.current ||
      timeChanged
    ) {
      const nextVisible = buffer.visibleWindow(
        playhead.time,
        (entry) => !isHiddenEntry(entry) && matchesReaderFilter(entry, currentSettings, channelHint),
        {
          limit: MAX_VISIBLE_BUBBLES,
          mergeRepeats: currentSettings.mergeRepeats,
        },
      );
      setVisibleItems(nextVisible);
      const hiddenFeed = hiddenFeedRef.current;
      if (hiddenFeed.revision !== hiddenRevisionRef.current) {
        hiddenRevisionRef.current = hiddenFeed.revision;
        setHiddenItems(hiddenFeed.items.map((entry) => ({ entry, repeatCount: 1 })));
      }
      setPaidCards([...buffer.paidCards]);
      setBoundsState(buffer.bounds ? { ...buffer.bounds } : null);
      lastRenderedVersionRef.current = bufVer;
      lastRenderedFilterRef.current = fltVer;
      lastRenderedTimeRef.current = playhead.time;
      dirtyRef.current = false;
    }

    setPlayheadView({
      time: playhead.time,
      oldestT: playhead.oldestTime,
      newestT: playhead.newestTime,
      rate: playhead.rate,
      paused: playhead.paused,
      hoverPaused: playhead.hoverPaused,
      liveLocked: playhead.liveLocked,
      frozen: playhead.frozen,
      behindMs: playhead.behindLiveMs(),
    });
  }, []);

  const resetForSession = useCallback(
    (nextSessionId: string | null) => {
      const buffer = bufferRef.current;
      const playhead = playheadRef.current;
      if (!buffer || !playhead) return;
      buffer.reset(nextSessionId);
      hiddenFeedRef.current.reset(nextSessionId);
      playhead.reset();
      playhead.setRate(settingsRef.current.rate);
      setRevealedTexts({});
      setFreshPaidSeq(null);
      setRailUnreadNew(false);
      setNotice(null);
      dirtyRef.current = true;
      flushViewToReact(true);
    },
    [flushViewToReact],
  );

  const boundsAbortRef = useRef<AbortController | null>(null);
  const fetchBoundsRef = useRef<() => Promise<void>>(async () => {});

  const fetchBounds = useCallback(async () => {
    const buffer = bufferRef.current;
    const playhead = playheadRef.current;
    if (!buffer || !playhead) return;

    if (boundsAbortRef.current) {
      boundsAbortRef.current.abort();
    }
    const ctrl = new AbortController();
    boundsAbortRef.current = ctrl;

    try {
      const bounds = await requestRpc<HistoryBounds>("history.bounds", {}, "/api/history/bounds", { signal: ctrl.signal });
      if (ctrl.signal.aborted) return;

      const sessionChanged = buffer.session !== null && bounds.session !== buffer.session;
      if (sessionChanged) {
        resetForSession(bounds.session);
      }

      buffer.applyBounds(bounds, playhead.time);
      playhead.setBounds({
        oldest_t: bounds.oldest_t,
        newest_t: bounds.newest_t,
        frozen: bounds.frozen,
        captureActive: !bounds.frozen && isSessionCaptureActive(sessionSnapRef.current),
      });

      if (bounds.frozen) {
        setNotice((prev) =>
          prev?.kind === "frozen" && prev.dismissed ? prev : { kind: "frozen", dismissed: false },
        );
      } else {
        setNotice((prev) => (prev?.kind === "frozen" || prev?.kind === "resyncing" ? null : prev));
      }

      if (playhead.time !== null) {
        const range = buffer.needsFetchFor(playhead.time);
        if (range) {
          void buffer
            .fetchWindow({
              since: range.since,
              until: range.until,
              limit: 200,
              anchorTime: playhead.time,
            })
            .then(() => {
              dirtyRef.current = true;
            });
        }
      }

      dirtyRef.current = true;
      flushViewToReact(true);
    } catch (err) {
      if (err instanceof Error && err.name === "AbortError") return;
    }
  }, [resetForSession, flushViewToReact, requestRpc]);

  fetchBoundsRef.current = fetchBounds;

  // Initial state fetch, SSE subscription, 3s bounds polling, and coalesced RAF loop.
  useEffect(() => {
    let active = true;
    bufferRef.current?.activate();
    const stateAbort = new AbortController();

    apiJson<SessionSnapshot>("/api/state", { signal: stateAbort.signal })
      .then((snap) => {
        if (!active) return;
        setSessionSnap(snap);
        sessionSnapRef.current = snap;
        const buffer = bufferRef.current;
        if (buffer && buffer.session === null && snap.session) {
          buffer.reset(snap.session);
        }
        void fetchBounds();
      })
      .catch(() => {
        if (active && !stateAbort.signal.aborted) void fetchBounds();
      });

    const stream = new EventStream("/api/ws", {
      onOpen: () => {
        if (!active) return;
        stateAbort.abort();
        void fetchBounds();
        setNotice((prev) => (prev?.kind === "error" ? null : prev));
      },
      onError: () => {
        if (!active) return;
        setNotice((prev) => (prev?.kind === "frozen" ? prev : { kind: "error", dismissed: false }));
      },
      onStatus: (snap) => {
        if (!active) return;
        const prevSession = bufferRef.current?.session ?? sessionSnapRef.current?.session ?? null;
        setSessionSnap(snap);
        sessionSnapRef.current = snap;

        if (prevSession !== null && snap.session && snap.session !== prevSession) {
          resetForSession(snap.session);
          void fetchBounds();
          return;
        }

        const playhead = playheadRef.current;
        const buffer = bufferRef.current;
        if (playhead && buffer?.bounds) {
          const ended = snap.state.state === "ended" || snap.state.state === "failed";
          playhead.setBounds({
            oldest_t: buffer.bounds.oldest_t,
            newest_t: buffer.bounds.newest_t,
            frozen: buffer.bounds.frozen || ended,
            captureActive: isSessionCaptureActive(snap),
          });
        }
        dirtyRef.current = true;
      },
      onChat: (envelope) => {
        if (!active) return;
        const buffer = bufferRef.current;
        const playhead = playheadRef.current;
        if (!buffer || !playhead) return;

        if (buffer.session !== null && envelope.session !== buffer.session) {
          resetForSession(envelope.session);
          void fetchBounds();
          return;
        }

        hiddenFeedRef.current.ingest(envelope);
        buffer.ingestSse(envelope, {
          behindLive: !playhead.liveLocked,
          paused: playhead.effectivelyPaused,
          playheadTime: playhead.time,
        });

        const bounds = buffer.bounds;
        if (bounds) {
          playhead.setBounds({
            oldest_t: bounds.oldest_t,
            newest_t: bounds.newest_t,
            frozen: bounds.frozen,
            captureActive: !bounds.frozen && isSessionCaptureActive(sessionSnapRef.current),
          });
        }
        dirtyRef.current = true;
      },
      onResync: (resync) => {
        if (!active) return;
        const buffer = bufferRef.current;
        if (buffer && buffer.session !== null && resync.session !== buffer.session) {
          resetForSession(resync.session);
        }
        void fetchBounds();
      },
      onTts: (cue) => {
        if (!active) return;
        setSpeakingId(cue.event_id);
        if (speakingTimerRef.current !== null) {
          window.clearTimeout(speakingTimerRef.current);
        }
        speakingTimerRef.current = window.setTimeout(() => {
          setSpeakingId(null);
          speakingTimerRef.current = null;
        }, 6_000);
      },
    }, { topics: ["status", "chat", "tts"], snapshot: true });
    streamRef.current = stream;
    stream.start();

    const boundsTimer = window.setInterval(() => {
      void fetchBounds();
    }, 15_000);

    let rafId = 0;
    let lastFrameMs = performance.now();

    const frame = (now: number) => {
      if (!active) return;
      const dtMs = Math.min(Math.max(now - lastFrameMs, 0), 250);
      lastFrameMs = now;

      const playhead = playheadRef.current;
      const buffer = bufferRef.current;
      if (playhead && buffer) {
        playhead.tick(dtMs);

        if (playhead.time !== null && !buffer.hasInFlightRequest) {
          const fetchRange = buffer.needsFetchFor(playhead.time, Date.now());
          if (fetchRange) {
            void buffer
              .fetchWindow({
                since: fetchRange.since,
                until: fetchRange.until,
                limit: 200,
                anchorTime: playhead.time,
              })
              .then(() => {
                dirtyRef.current = true;
              });
          }
        }

        const elapsedUi = now - lastUiSyncMsRef.current;
        if (dirtyRef.current || elapsedUi >= 100) {
          lastUiSyncMsRef.current = now;
          flushViewToReact(false);
        }
      }

      rafId = window.requestAnimationFrame(frame);
    };

    rafId = window.requestAnimationFrame(frame);

    return () => {
      active = false;
      stateAbort.abort();
      if (boundsAbortRef.current) {
        boundsAbortRef.current.abort();
        boundsAbortRef.current = null;
      }
      window.clearInterval(boundsTimer);
      window.cancelAnimationFrame(rafId);
      clearRailAutoTimer();
      if (speakingTimerRef.current !== null) {
        window.clearTimeout(speakingTimerRef.current);
        speakingTimerRef.current = null;
      }
      streamRef.current = null;
      stream.close();
      bufferRef.current?.teardown();
    };
  }, [fetchBounds, flushViewToReact, resetForSession, clearRailAutoTimer]);

  // Keep chat list anchored to bottom ONLY when the user has not scrolled up to read older chat.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    setCanScrollHistory(el.scrollHeight > el.clientHeight + 80);
    if (scrolledUpRef.current) return;
    programmaticScrollRef.current = true;
    el.scrollTop = el.scrollHeight;
    window.requestAnimationFrame(() => {
      programmaticScrollRef.current = false;
    });
  }, [visibleItems]);

  // Close speed popover when clicking outside.
  useEffect(() => {
    if (!speedOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (speedBoxRef.current && !speedBoxRef.current.contains(e.target as Node)) {
        setSpeedOpen(false);
      }
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [speedOpen]);

  const triggerFetchNear = useCallback((targetTime: number) => {
    const buffer = bufferRef.current;
    if (!buffer) return;
    const b = buffer.bounds;
    const oldest = b?.oldest_t ?? targetTime - 30_000;
    const newest = b?.newest_t ?? targetTime + 30_000;
    const since = Math.max(oldest, Math.floor(targetTime - 30_000));
    const until = Math.min(newest, Math.ceil(targetTime + 30_000));
    void buffer
      .fetchWindow({
        since,
        until,
        limit: 200,
        anchorTime: targetTime,
      })
      .then(() => {
        dirtyRef.current = true;
      });
  }, []);

  const handleSeek = useCallback(
    (targetTime: number) => {
      const playhead = playheadRef.current;
      const buffer = bufferRef.current;
      if (!playhead || !buffer) return;
      const landed = playhead.seek(targetTime);
      buffer.abortInFlight();
      if (landed !== null) {
        const entries = buffer.getAllEntries();
        const first = entries[0];
        const last = entries[entries.length - 1];
        if (!first || !last || landed < first.t || landed > last.t) {
          triggerFetchNear(landed);
        }
      }
      dirtyRef.current = true;
      flushViewToReact(true);
    },
    [flushViewToReact, triggerFetchNear],
  );

  const handleSkip = useCallback(
    (deltaMs: number) => {
      const playhead = playheadRef.current;
      if (!playhead || playhead.time === null) return;
      handleSeek(playhead.time + deltaMs);
    },
    [handleSeek],
  );

  const handleTogglePause = useCallback(() => {
    const playhead = playheadRef.current;
    if (!playhead) return;
    playhead.togglePause();
    dirtyRef.current = true;
    flushViewToReact(true);
  }, [flushViewToReact]);

  const handleSetRate = useCallback(
    (nextRate: ReaderSpeed) => {
      const playhead = playheadRef.current;
      if (!playhead) return;
      playhead.setRate(nextRate);
      updateSettings({ rate: nextRate });
      setSpeedOpen(false);
      dirtyRef.current = true;
      flushViewToReact(true);
    },
    [updateSettings, flushViewToReact],
  );

  const handleStepRate = useCallback(
    (dir: -1 | 1) => {
      const playhead = playheadRef.current;
      if (!playhead) return;
      const next = playhead.stepRate(dir);
      updateSettings({ rate: next });
      dirtyRef.current = true;
      flushViewToReact(true);
    },
    [updateSettings, flushViewToReact],
  );

  const handleGoLive = useCallback(() => {
    const playhead = playheadRef.current;
    const buffer = bufferRef.current;
    if (!playhead || !buffer) return;
    const landed = playhead.goLive();
    if (playhead.rate !== settingsRef.current.rate) {
      updateSettings({ rate: playhead.rate });
    }
    if (landed !== null) {
      const entries = buffer.getAllEntries();
      const last = entries[entries.length - 1];
      if (!last || landed > last.t + 1_500) {
        triggerFetchNear(landed);
      }
    }
    dirtyRef.current = true;
    flushViewToReact(true);
  }, [updateSettings, triggerFetchNear, flushViewToReact]);

  const handleToggleRail = useCallback(() => {
    setRailCollapsed((prev) => {
      const next = !prev;
      if (!next) {
        setRailUnreadNew(false);
      }
      return next;
    });
  }, []);

  const handleExpandRail = useCallback(() => {
    setRailCollapsed(false);
    setRailUnreadNew(false);
  }, []);

  const handleToggleTimeline = useCallback(() => {
    updateSettings({ showTimeline: !settingsRef.current.showTimeline });
  }, [updateSettings]);

  const handleToggleRailLock = useCallback(() => {
    updateSettings({ railLocked: !settingsRef.current.railLocked });
  }, [updateSettings]);

  const syncPlayheadHold = useCallback(() => {
    const playhead = playheadRef.current;
    if (!playhead) return;
    const shouldHold =
      scrolledUpRef.current || (settingsRef.current.pauseOnHover && hoveringListRef.current);
    playhead.setHoverPaused(shouldHold);
    flushViewToReact(false);
  }, [flushViewToReact]);

  const handleChatScroll = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    setCanScrollHistory(el.scrollHeight > el.clientHeight + 80);
    if (programmaticScrollRef.current) return;

    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    if (distanceFromBottom > 48 && !scrolledUpRef.current) {
      scrolledUpRef.current = true;
      setScrolledUp(true);
      syncPlayheadHold();
    } else if (distanceFromBottom <= 24 && scrolledUpRef.current) {
      scrolledUpRef.current = false;
      setScrolledUp(false);
      syncPlayheadHold();
    }
  }, [syncPlayheadHold]);

  const handleJumpToTop = useCallback(() => {
    const el = scrollRef.current;
    if (!el) return;
    scrolledUpRef.current = true;
    setScrolledUp(true);
    syncPlayheadHold();
    el.scrollTo({ top: 0, behavior: "smooth" });
  }, [syncPlayheadHold]);

  const handleJumpToLatest = useCallback(() => {
    const el = scrollRef.current;
    scrolledUpRef.current = false;
    setScrolledUp(false);
    syncPlayheadHold();
    if (el) {
      programmaticScrollRef.current = true;
      el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
      window.setTimeout(() => {
        programmaticScrollRef.current = false;
      }, 350);
    }
  }, [syncPlayheadHold]);

  const handleListMouseEnter = useCallback(() => {
    hoveringListRef.current = true;
    syncPlayheadHold();
  }, [syncPlayheadHold]);

  const handleListMouseLeave = useCallback(() => {
    hoveringListRef.current = false;
    syncPlayheadHold();
  }, [syncPlayheadHold]);

  const handleReveal = useCallback(
    async (id: string) => {
      if (revealedTexts[id]) {
        setRevealedTexts((prev) => {
          const next = { ...prev };
          delete next[id];
          return next;
        });
        return;
      }
      try {
        const res = await requestRpc<RevealResponse>("history.reveal", { id }, `/api/history/reveal/${encodeURIComponent(id)}`);
        if (bufferRef.current?.session !== res.session) return;
        setRevealedTexts((prev) => ({ ...prev, [id]: res.text }));
      } catch (err) {
        if (err instanceof ApiClientError) {
          showToast(tError(err.payload), "err");
        } else {
          showToast(t("error.unknown"), "err");
        }
      }
    },
    [revealedTexts, requestRpc, t, tError],
  );

  const showApiError = useCallback(
    (err: unknown) => {
      showToast(err instanceof ApiClientError ? tError(err.payload) : t("error.unknown"), "err");
    },
    [t, tError],
  );

  // Blocked-user list, so the hidden column can offer "Unblock" for mistaken blocks.
  useEffect(() => {
    const ctrl = new AbortController();
    apiJson<Partial<ModerationListsPayload>>("/api/moderation/lists", { signal: ctrl.signal })
      .then((res) => setBlockedUsers(new Set([...(res?.blocked_users ?? []), ...(res?.session_blocked_users ?? [])])))
      .catch(() => {
        // Leave null: the column falls back to the verdict reason.
      });
    return () => ctrl.abort();
  }, []);

  const handleBlockUser = useCallback(
    async (channelId: string, name: string, id: string, reason?: ModerationReason, visibleText?: string) => {
      setBusyChannel(channelId);
      try {
        const session = bufferRef.current?.session;
        const original = revealedTexts[id] ?? visibleText ?? (await requestRpc<RevealResponse>(
          "history.reveal", { id }, `/api/history/reveal/${encodeURIComponent(id)}`,
        ).catch((error: unknown) => {
          if (error instanceof ApiClientError && error.status === 404) return null;
          throw error;
        }))?.text;
        if (bufferRef.current?.session !== session) return;
        const params = { channel_id: channelId, name, reason: reason?.kind, message_text: original };
        const res = await requestRpc<BlockUserResponse>("moderation.block", params, "/api/moderation/block", {
          method: "POST",
          body: JSON.stringify(params),
        });
        const canonical = res?.channel_id || channelId;
        setBlockedUsers((prev) => new Set([...(prev ?? []), canonical, channelId]));
        showToast(t("chat.blocked_toast", { name }), "ok");
      } catch (err) {
        showApiError(err);
      } finally {
        setBusyChannel(null);
      }
    },
    [requestRpc, revealedTexts, t, showApiError],
  );
  const handleUnblockUser = useCallback(
    async (channelId: string, name: string) => {
      setBusyChannel(channelId);
      try {
        await requestRpc("moderation.unblock", { channel_id: channelId },
          `/api/moderation/block/${encodeURIComponent(channelId)}`, { method: "DELETE" });
        setBlockedUsers((prev) => new Set([...(prev ?? [])].filter((id) => id !== channelId)));
        showToast(t("reader.modcol_unblocked", { name }), "ok");
      } catch (err) {
        showApiError(err);
      } finally {
        setBusyChannel(null);
      }
    },
    [requestRpc, t, showApiError],
  );

  // Global keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (drawerOpen) {
          setDrawerOpen(false);
          return;
        }
        if (speedOpen) {
          setSpeedOpen(false);
          return;
        }
        return;
      }

      if (e.metaKey || e.ctrlKey || e.altKey || isEditableElement(e.target)) {
        return;
      }

      if (e.code === "Space" || e.key === " ") {
        e.preventDefault();
        handleTogglePause();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        handleSkip(-10_000);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        handleSkip(10_000);
      } else if (e.key === "[") {
        e.preventDefault();
        handleStepRate(-1);
      } else if (e.key === "]") {
        e.preventDefault();
        handleStepRate(1);
      } else if (e.key === "l" || e.key === "L") {
        e.preventDefault();
        handleGoLive();
      } else if (e.key === "s" || e.key === "S") {
        e.preventDefault();
        handleToggleRail();
      } else if (e.key === "t" || e.key === "T") {
        e.preventDefault();
        handleToggleTimeline();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    drawerOpen,
    speedOpen,
    handleTogglePause,
    handleSkip,
    handleStepRate,
    handleGoLive,
    handleToggleRail,
    handleToggleTimeline,
  ]);

  // Derived display values
  const hasRange = playheadView.oldestT !== null && playheadView.newestT !== null;
  const isLiveMode = hasRange && playheadView.liveLocked && !playheadView.frozen && !playheadView.paused;

  let modeClass = "mode idle";
  let modeLabel = t("status.idle");
  if (playheadView.frozen) {
    modeClass = "mode frozen";
    modeLabel =
      playheadView.behindMs >= 1_000
        ? t("reader.behind_live", { time: formatClockDelta(playheadView.behindMs) })
        : t("status.ended");
  } else if (hasRange || sessionSnap?.state.state === "live") {
    if (isLiveMode) {
      modeClass = "mode live";
      modeLabel = t("reader.live");
    } else {
      modeClass = "mode behind";
      const deltaStr = formatClockDelta(playheadView.behindMs);
      modeLabel = playheadView.paused
        ? t("reader.paused_behind", { time: deltaStr })
        : t("reader.behind_live", { time: deltaStr });
    }
  } else if (sessionSnap?.state.state === "connecting") {
    modeLabel = t("status.connecting");
  } else if (sessionSnap?.state.state === "reconnecting") {
    modeLabel = t("status.reconnecting_attempt", { attempt: sessionSnap.state.attempt });
  }

  const noticeText = useMemo(() => {
    if (!notice || notice.dismissed) return null;
    switch (notice.kind) {
      case "expired":
        return t("reader.window_expired");
      case "frozen":
        return t("reader.session_frozen");
      case "error":
        return t("reader.connection_error");
      case "resyncing":
        return t("reader.resyncing");
    }
  }, [notice, t]);

  const speedBtnClass = `speed-btn${playheadView.rate < 1 ? " slow" : playheadView.rate > 1 ? " fast" : ""}`;
  const goLiveDisabled = !hasRange || (isLiveMode && !playheadView.paused) || playheadView.frozen;
  const latestDots = paidCards.slice(0, 4);

  return (
    <>
      <button
        className={`float-chip ${modeClass}`}
        id="mode"
        type="button"
        title={isLiveMode ? modeLabel : t("reader.go_live")}
        onClick={() => {
          if (!isLiveMode && !playheadView.frozen) handleGoLive();
        }}
      >
        {modeLabel}
      </button>
      <button
        className="float-chip settings-chip"
        id="open-settings"
        type="button"
        aria-expanded={drawerOpen}
        aria-controls="drawer"
        aria-label={t("reader.settings")}
        title={t("reader.settings")}
        onClick={() => setDrawerOpen(true)}
      >
        <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path
            d="M19.4 13a7.5 7.5 0 0 0 0-2l2.1-1.6-2-3.5-2.5 1a7.6 7.6 0 0 0-1.7-1L15 3.3h-4l-.4 2.6a7.6 7.6 0 0 0-1.7 1l-2.5-1-2 3.5L6.6 11a7.5 7.5 0 0 0 0 2l-2.1 1.6 2 3.5 2.5-1c.5.4 1.1.7 1.7 1l.4 2.6h4l.4-2.6c.6-.3 1.2-.6 1.7-1l2.5 1 2-3.5zM13 15.5a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z"
            transform="translate(-1 0)"
          />
        </svg>
      </button>

      <div className="notice-banner" id="notice-banner" role="status" aria-live="polite" hidden={!noticeText}>
        <span className="notice-text" id="notice-text">
          {noticeText ?? ""}
        </span>
        <button
          className="notice-close"
          id="notice-close"
          type="button"
          aria-label={t("reader.close")}
          onClick={() => setNotice((prev) => (prev ? { ...prev, dismissed: true } : null))}
        >
          ×
        </button>
      </div>

      <main className="reader-main">
        <section className="chat">
          <div
            className="scroll"
            id="scroll"
            ref={scrollRef}
            onScroll={handleChatScroll}
            onPointerEnter={handleListMouseEnter}
            onPointerLeave={handleListMouseLeave}
          >
            <div
              className="list"
              id="list"
              aria-live="off"
              translate="no"
              style={{ "--reader-size": `${readerDisplayPx(settings.fontSize)}px` } as CSSProperties}
            >
              {visibleItems.map((item) => (
                <ChatBubble
                  key={`${item.entry.session}-${item.entry.seq}`}
                  event={item.entry.event}
                  mode="reader"
                  removed={item.entry.removed}
                  speaking={speakingId === item.entry.id}
                  repeatCount={item.repeatCount}
                  highlightKeywords={highlightKeywords}
                  revealedText={revealedTexts[item.entry.id] ?? null}
                  onReveal={(id) => {
                    void handleReveal(id);
                  }}
                  onBlockUser={(channelId, name) => {
                    const event = item.entry.event;
                    const visibleText = "parts" in event ? event.parts.map((part) =>
                      "text" in part ? part.text : "emoji" in part ? part.emoji : (part.custom.alt ?? ""),
                    ).join("") : undefined;
                    const verdict = "moderation" in event ? event.moderation : undefined;
                    void handleBlockUser(channelId, name, item.entry.id, verdict?.reason,
                      verdict?.action === "hide" || verdict?.action === "mask" ? undefined : visibleText,
                    );
                  }}
                />
              ))}
            </div>
          </div>

          {visibleItems.length === 0 ? (
            <div className="chat-empty" id="chat-empty">
              <p>{t("reader.no_messages")}</p>
            </div>
          ) : null}

          <div className={`hold${playheadView.hoverPaused && !scrolledUp ? " show" : ""}`} id="hold">
            {t("reader.hover_hold")}
          </div>

          <div className="scroll-jumps">
            {canScrollHistory && !scrolledUp ? (
              <button
                type="button"
                className="jump-btn"
                id="jump-top"
                title={t("reader.back_to_top")}
                aria-label={t("reader.back_to_top")}
                onClick={handleJumpToTop}
              >
                <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M12 5l-7 7 1.4 1.4L11 8.8V19h2V8.8l4.6 4.6L19 12z" />
                </svg>
                <span>{t("reader.back_to_top")}</span>
              </button>
            ) : null}
            {scrolledUp ? (
              <button
                type="button"
                className="jump-btn primary"
                id="jump-latest"
                title={t("reader.back_to_latest")}
                aria-label={t("reader.back_to_latest")}
                onClick={handleJumpToLatest}
              >
                <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                  <path d="M12 19l7-7-1.4-1.4L13 15.2V5h-2v10.2l-4.6-4.6L5 12z" />
                </svg>
                <span>{t("reader.back_to_latest")}</span>
              </button>
            ) : null}
          </div>
        </section>

        <ModeratedColumn
          items={hiddenItems}
          blockedUsers={blockedUsers}
          revealedTexts={revealedTexts}
          busyChannel={busyChannel}
          onReveal={(id) => {
            void handleReveal(id);
          }}
          onBlock={(channelId, name, id, reason) => {
            void handleBlockUser(channelId, name, id, reason);
          }}
          onUnblock={(channelId, name) => {
            void handleUnblockUser(channelId, name);
          }}
          onSeek={handleSeek}
        />

        <aside
          className={`rail${railCollapsed ? " collapsed" : ""}`}
          id="rail"
          aria-label={t("reader.rail_aria")}
        >
          <div className="rail-head">
            <b>
              <GlyphToken glyph="star" fill={COLORS.tts} title={t("reader.rail_title")} />
              <span>{t("reader.rail_title")}</span>
            </b>
            <button
              className="rail-btn"
              id="rail-lock"
              type="button"
              aria-pressed={settings.railLocked}
              title={t("reader.rail_lock")}
              aria-label={t("reader.rail_lock")}
              onClick={handleToggleRailLock}
            >
              <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M14.5 2.5 21.5 9.5 19.4 11.6 17.6 10.9 13.9 14.6 14.4 19.1 12.3 21.2 8.5 17.4 4.1 21.8 2.2 19.9 6.6 15.5 2.8 11.7 4.9 9.6 9.4 10.1 13.1 6.4 12.4 4.6z" />
              </svg>
            </button>
            <button
              className="rail-btn"
              id="rail-close"
              type="button"
              title={t("reader.rail_collapse")}
              aria-label={t("reader.rail_collapse")}
              onClick={() => setRailCollapsed(true)}
            >
              <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M8.6 5.4 15.2 12l-6.6 6.6L10 20l8-8-8-8z" />
              </svg>
            </button>
          </div>

          <div className="rail-list" id="pins">
            {paidCards.length === 0 ? (
              <p className="rail-empty" id="rail-empty">
                {t("reader.rail_empty")}
              </p>
            ) : (
              paidCards.map((card) => (
                <div
                  key={`${card.session}-${card.seq}`}
                  className={`pin-wrap${card.seq === freshPaidSeq ? " fresh" : ""}${card.removed ? " removed" : ""}`}
                >
                  <PinnedCard
                    event={card.event}
                    speaking={speakingId === card.id}
                    onClick={() => handleSeek(card.t)}
                  />
                </div>
              ))
            )}
          </div>

          <button
            className="strip"
            id="strip"
            type="button"
            aria-label={t("reader.rail_expand")}
            onClick={handleExpandRail}
          >
            <GlyphToken glyph="star" fill={COLORS.tts} title={t("reader.rail_title")} />
            <span className={`count${railUnreadNew ? " new" : ""}`} id="strip-count">
              {paidCards.length}
            </span>
            {latestDots.map((card) => {
              const dot = dotStyleForCard(card);
              return (
                <span
                  key={`dot-${card.session}-${card.seq}`}
                  className="dot"
                  style={{ "--pin-b": dot.bg, "--pin-t": dot.fg } as CSSProperties}
                >
                  {dot.label}
                </span>
              );
            })}
            <span className="vlabel">{t("reader.rail_title")}</span>
          </button>
        </aside>
      </main>

      <footer className={`player${settings.showTimeline ? "" : " no-timeline"}`}>
        <div className="transport">
          <button
            className="skip"
            id="back10"
            type="button"
            title={t("reader.back_10_tooltip")}
            aria-label={t("reader.back_10")}
            onClick={() => handleSkip(-10_000)}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="m12 6-6 6 6 6m7-12-6 6 6 6" />
            </svg>
          </button>

          <button
            className="play"
            id="play"
            type="button"
            aria-label={playheadView.paused ? t("reader.resume") : t("reader.pause")}
            title={t("reader.pause_tooltip")}
            onClick={handleTogglePause}
          >
            {playheadView.paused ? (
              <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M8 5v14l11-7z" />
              </svg>
            ) : (
              <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <rect x="6" y="4" width="4.5" height="16" rx="1.2" />
                <rect x="13.5" y="4" width="4.5" height="16" rx="1.2" />
              </svg>
            )}
          </button>

          <button
            className="skip"
            id="fwd10"
            type="button"
            title={t("reader.fwd_10_tooltip")}
            aria-label={t("reader.fwd_10")}
            onClick={() => handleSkip(10_000)}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="m5 6 6 6-6 6m7-12 6 6-6 6" />
            </svg>
          </button>
        </div>

        {/* The +/- toggle opens the timeline area, so it stays in the same spot whether it is shown or hidden. */}
        <div className="timeline-slot">
          <button
            className="timeline-toggle"
            id="timeline-toggle"
            type="button"
            aria-pressed={settings.showTimeline}
            aria-label={t(settings.showTimeline ? "reader.timeline_hide" : "reader.timeline_show")}
            title={`${t(settings.showTimeline ? "reader.timeline_hide" : "reader.timeline_show")} (T)`}
            onClick={handleToggleTimeline}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3.2" strokeLinecap="round" aria-hidden="true">
              <path d={settings.showTimeline ? "M6 12h12" : "M6 12h12M12 6v12"} />
            </svg>
          </button>
          {settings.showTimeline ? (
            <ScrubBar
              oldestT={playheadView.oldestT}
              newestT={playheadView.newestT}
              playheadT={playheadView.time}
              isLive={isLiveMode}
              frozen={playheadView.frozen}
              buckets={boundsState?.buckets ?? []}
              markers={boundsState?.markers ?? []}
              onSeek={handleSeek}
              onGoLive={handleGoLive}
            />
          ) : null}
        </div>

        <div className="right">
          <div className="speedbox" ref={speedBoxRef}>
            <button
              className={speedBtnClass}
              id="speed-btn"
              type="button"
              aria-controls="speed"
              aria-expanded={speedOpen}
              aria-label={`${t("reader.speed")} ${playheadView.rate}`}
              title={t("reader.speed_tooltip")}
              onClick={() => setSpeedOpen((prev) => !prev)}
            >
              <span id="speed-val">{playheadView.rate}</span>
            </button>
            <div className="speed" id="speed" role="group" aria-label={t("reader.speed")} hidden={!speedOpen}>
              {SPEED_MENU_ORDER.map((r) => (
                <button
                  key={r}
                  type="button"
                  data-r={r}
                  aria-pressed={playheadView.rate === r}
                  onClick={() => handleSetRate(r)}
                >
                  {r}
                </button>
              ))}
            </div>
          </div>

          <button
            className="golive"
            id="golive"
            type="button"
            disabled={goLiveDisabled}
            title={t("reader.go_live_tooltip")}
            onClick={handleGoLive}
          >
            <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
              <path d="M3 5.5v13l8.5-6.5zm8.5 0v13l8.5-6.5z" />
              <rect x="19" y="5.5" width="2.5" height="13" rx="1" />
            </svg>
            <span className="t">{t("reader.go_live")}</span>
          </button>
        </div>
      </footer>

      <div
        className={`scrim${drawerOpen ? " show" : ""}`}
        id="scrim"
        onClick={() => setDrawerOpen(false)}
      />

      <aside
        className={`drawer${drawerOpen ? " open" : ""}`}
        id="drawer"
        aria-label={t("reader.settings_title")}
      >
        <header>
          <b>{t("reader.settings")}</b>
          <button
            className="close"
            id="close-settings"
            type="button"
            aria-label={t("reader.close")}
            onClick={() => setDrawerOpen(false)}
          >
            ×
          </button>
        </header>

        <div className="body">
          <fieldset className="field filters">
            <legend>
              <span>{t("reader.filters_legend")}</span>
              <em>{t("reader.filters_hint")}</em>
            </legend>

            <label className="cbx">
              <input
                type="checkbox"
                id="filter-members"
                checked={settings.onlyMembers}
                onChange={(e) => updateSettings({ onlyMembers: e.target.checked })}
              />
              <span className="box" aria-hidden="true" />
              <span className="lbl">{t("reader.filter_members")}</span>
            </label>

            <label className="cbx">
              <input
                type="checkbox"
                id="filter-mentions"
                checked={settings.onlyMentions}
                onChange={(e) => updateSettings({ onlyMentions: e.target.checked })}
              />
              <span className="box" aria-hidden="true" />
              <span className="lbl">{t("reader.filter_mentions")}</span>
            </label>

            <div className="mention-row" id="mention-row" hidden={!settings.onlyMentions}>
              <input
                className="text"
                id="mention-handle"
                type="text"
                autoComplete="off"
                placeholder="@handle"
                value={settings.mentionHandle}
                onChange={(e) => updateSettings({ mentionHandle: e.target.value })}
              />
            </div>

            <label className="cbx">
              <input
                type="checkbox"
                id="filter-questions"
                checked={settings.onlyQuestions}
                onChange={(e) => updateSettings({ onlyQuestions: e.target.checked })}
              />
              <span className="box" aria-hidden="true" />
              <span className="lbl">{t("reader.filter_questions")}</span>
            </label>

            <small>{t("reader.filters_tip")}</small>
          </fieldset>

          <label className="field">
            <span>
              <span>{t("reader.rail_auto")}</span>
              <em id="rail-auto-v">
                {settings.railAutoCollapseSec === 0
                  ? t("reader.rail_auto_off")
                  : t("reader.seconds", { n: settings.railAutoCollapseSec })}
              </em>
            </span>
            <input
              type="range"
              id="rail-auto"
              min={0}
              max={120}
              step={5}
              value={settings.railAutoCollapseSec}
              onChange={(e) => updateSettings({ railAutoCollapseSec: Number(e.target.value) })}
            />
            <small>{t("reader.rail_auto_hint")}</small>
          </label>

          <label className="cbx">
            <input
              type="checkbox"
              id="merge-repeats"
              checked={settings.mergeRepeats}
              onChange={(e) => updateSettings({ mergeRepeats: e.target.checked })}
            />
            <span className="box" aria-hidden="true" />
            <span className="lbl">{t("reader.collapse_dups")}</span>
          </label>

          <label className="cbx">
            <input
              type="checkbox"
              id="hide-commands"
              checked={settings.hideCommands}
              onChange={(e) => updateSettings({ hideCommands: e.target.checked })}
            />
            <span className="box" aria-hidden="true" />
            <span className="lbl">{t("reader.hide_commands")}</span>
          </label>

          <label className="cbx">
            <input
              type="checkbox"
              id="pause-on-hover"
              checked={settings.pauseOnHover}
              onChange={(e) => {
                const next = e.target.checked;
                updateSettings({ pauseOnHover: next });
                if (!next) {
                  playheadRef.current?.setHoverPaused(false);
                }
              }}
            />
            <span className="box" aria-hidden="true" />
            <span className="lbl">{t("reader.hover_hold_opt")}</span>
          </label>

          <label className="field">
            <span>
              <span>{t("reader.text_size")}</span>
              <em id="size-v">{readerDisplayPx(settings.fontSize)} px</em>
            </span>
            <input
              type="range"
              id="font-size"
              min={16}
              max={38}
              step={1}
              value={settings.fontSize}
              onChange={(e) => updateSettings({ fontSize: Number(e.target.value) })}
            />
          </label>

          <div className="field">
            <span>{t("reader.density")}</span>
            <div className="seg" role="group" aria-label={t("reader.density")}>
              <button
                type="button"
                aria-pressed={settings.density === "comfortable"}
                onClick={() => updateSettings({ density: "comfortable" })}
              >
                {t("reader.density_comfy")}
              </button>
              <button
                type="button"
                aria-pressed={settings.density === "compact"}
                onClick={() => updateSettings({ density: "compact" })}
              >
                {t("reader.density_dense")}
              </button>
            </div>
          </div>

          <label className="field">
            <span>{t("reader.keywords")}</span>
            <input
              className="text"
              id="keywords"
              type="text"
              autoComplete="off"
              placeholder={t("reader.keywords_placeholder")}
              value={settings.highlightKeywords}
              onChange={(e) => updateSettings({ highlightKeywords: e.target.value })}
            />
            <small>{t("reader.keywords_hint")}</small>
          </label>

          <div className="field">
            <span>{t("reader.language")}</span>
            <div className="seg lang-seg" id="lang-switch" role="group" translate="no">
              <button
                type="button"
                aria-pressed={lang === "vi"}
                onClick={() => {
                  void setLang("vi");
                }}
              >
                VI
              </button>
              <button
                type="button"
                aria-pressed={lang === "en"}
                onClick={() => {
                  void setLang("en");
                }}
              >
                EN
              </button>
            </div>
          </div>

          <div className="field">
            <span>{t("reader.theme")}</span>
            <div className="seg" role="group" aria-label={t("reader.theme")}>
              <button
                type="button"
                aria-pressed={settings.theme === "light"}
                onClick={() => updateSettings({ theme: "light" })}
              >
                {t("reader.theme_light")}
              </button>
              <button
                type="button"
                aria-pressed={settings.theme === "dark"}
                onClick={() => updateSettings({ theme: "dark" })}
              >
                {t("reader.theme_dark")}
              </button>
            </div>
          </div>

          <div className="keys">
            <kbd>Space</kbd> <span>{t("reader.shortcuts_space")}</span> · <kbd>←</kbd>
            <kbd>→</kbd> <span>{t("reader.shortcuts_skip")}</span> · <kbd>[</kbd>
            <kbd>]</kbd> <span>{t("reader.shortcuts_speed")}</span> · <kbd>L</kbd>{" "}
            <span>{t("reader.shortcuts_live")}</span> · <kbd>S</kbd>{" "}
            <span>{t("reader.shortcuts_rail")}</span> · <kbd>T</kbd>{" "}
            <span>{t("reader.shortcuts_timeline")}</span>
          </div>
        </div>
      </aside>
    </>
  );
};

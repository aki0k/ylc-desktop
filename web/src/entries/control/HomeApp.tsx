import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { CustomSelect, type SelectOption } from "@/components/CustomSelect";
import { NavBar } from "@/components/NavBar";
import { ToastHost, showToast } from "@/components/ToastHost";
import { useI18n } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import { EventStream } from "@/shared/event-stream";
import { OVERLAY_FRAMES, OVERLAY_SIZE, OverlaySettings } from "@/shared/overlay-settings";
import type {
  AppPrefs,
  OverlayAlign,
  OverlayLayout,
  OverlayOnly,
  OverlayPrefs,
  OverlayTheme,
  PrefsUpdatePayload,
  SessionSnapshot,
} from "@/types/api";
import {
  DEFAULT_PREFS,
  buildSampleSentence,
  copyToClipboard,
  formatVnd,
  normalizePrefs,
  parseYouTubeTarget,
} from "@/entries/control/shared-helpers";

/** On-page width of the scaled preview for each frame (the big frame is shown smaller). */
const PREVIEW_DISPLAY_WIDTH: Record<OverlayLayout, number> = { small: 600, big: 340 };

const isActiveSession = (snapshot: SessionSnapshot | null): boolean => {
  if (!snapshot) return false;
  const st = snapshot.state.state;
  return st === "live" || st === "connecting" || st === "reconnecting";
};

export const HomeApp = () => {
  const { lang, t, tError } = useI18n();
  const [snapshot, setSnapshot] = useState<SessionSnapshot | null>(null);
  const [prefs, setPrefs] = useState<AppPrefs>(DEFAULT_PREFS);
  const [urlInput, setUrlInput] = useState("");
  const [connectBusy, setConnectBusy] = useState(false);
  const [ttsBusy, setTtsBusy] = useState(false);
  const [ttsTestError, setTtsTestError] = useState<string | null>(null);
  const [previewScale, setPreviewScale] = useState(1);
  const [switchTarget, setSwitchTarget] = useState<string | null>(null);

  const previewRef = useRef<HTMLDivElement>(null);
  const overlaySaveTimerRef = useRef<number | null>(null);
  const prefsLoadedRef = useRef(false);

  useEffect(() => {
    document.title = t("home.page_title");
  }, [t]);

  useEffect(() => {
    let active = true;

    apiJson<SessionSnapshot>("/api/state")
      .then((snap) => {
        if (active && snap) setSnapshot(snap);
      })
      .catch(() => {
        // Standalone preview or server offline.
      });

    apiJson<Partial<AppPrefs>>("/api/prefs")
      .then((raw) => {
        if (!active) return;
        const next = normalizePrefs(raw);
        setPrefs(next);
        setUrlInput((prev) => (prev ? prev : next.last_url));
        prefsLoadedRef.current = true;
      })
      .catch(() => {
        prefsLoadedRef.current = true;
      });

    const stream = new EventStream("/api/ws", {
      onStatus: (nextSnap) => {
        if (active) setSnapshot(nextSnap);
      },
    }, { topics: ["status"], snapshot: false });
    stream.start();

    return () => {
      active = false;
      stream.close();
    };
  }, []);

  const frame = OVERLAY_FRAMES[prefs.overlay.layout] ?? OVERLAY_FRAMES.small;

  useEffect(() => {
    const el = previewRef.current;
    if (!el) return;

    const updateScale = () => {
      const width = el.clientWidth;
      if (width > 0) {
        setPreviewScale(width / frame.width);
      }
    };
    updateScale();

    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(updateScale);
      observer.observe(el);
      return () => observer.disconnect();
    }
    window.addEventListener("resize", updateScale);
    return () => window.removeEventListener("resize", updateScale);
  }, [frame.width]);

  useEffect(() => {
    return () => {
      if (overlaySaveTimerRef.current !== null) {
        window.clearTimeout(overlaySaveTimerRef.current);
      }
    };
  }, []);

  const persistPrefs = useCallback(async (patch: PrefsUpdatePayload): Promise<void> => {
    const updated = await apiJson<Partial<AppPrefs>>("/api/prefs", {
      method: "PUT",
      body: JSON.stringify(patch),
    });
    if (updated) {
      setPrefs(normalizePrefs(updated));
    }
  }, []);

  const scheduleOverlaySave = useCallback(
    (nextOverlay: OverlayPrefs) => {
      if (!prefsLoadedRef.current) return;
      if (overlaySaveTimerRef.current !== null) {
        window.clearTimeout(overlaySaveTimerRef.current);
      }
      overlaySaveTimerRef.current = window.setTimeout(() => {
        overlaySaveTimerRef.current = null;
        void persistPrefs({ overlay: nextOverlay }).catch(() => {
          // Non-fatal in offline preview.
        });
      }, 300);
    },
    [persistPrefs],
  );

  const updateOverlay = useCallback(
    <K extends keyof OverlayPrefs>(key: K, value: OverlayPrefs[K]) => {
      setPrefs((prev) => {
        const nextOverlay: OverlayPrefs = { ...prev.overlay, [key]: value };
        scheduleOverlaySave(nextOverlay);
        return { ...prev, overlay: nextOverlay };
      });
    },
    [scheduleOverlaySave],
  );

  const parsedTarget = useMemo(() => parseYouTubeTarget(urlInput), [urlInput]);
  const hasInput = urlInput.trim().length > 0;
  const activeSession = isActiveSession(snapshot);

  const currentVideoId =
    snapshot?.state.state === "live" ? snapshot.state.info.video_id : null;

  const handleStart = async (): Promise<void> => {
    const trimmed = urlInput.trim();
    const target = parseYouTubeTarget(trimmed);
    if (!trimmed || !target) {
      showToast(`${t("home.connect.err_title")} ${t("home.connect.err_desc")}`, "err");
      return;
    }

    const sameVideo = target.kind === "video" && currentVideoId === target.id;
    if (isActiveSession(snapshot) && !sameVideo) {
      setSwitchTarget(trimmed);
      return;
    }

    await startSession(trimmed, false);
  };

  const startSession = async (trimmed: string, replaceRunning: boolean): Promise<void> => {
    setConnectBusy(true);
    try {
      if (replaceRunning) {
        const stopped = await apiJson<SessionSnapshot | undefined>("/api/session", {
          method: "DELETE",
        });
        if (stopped) setSnapshot(stopped);
      }
      const snap = await apiJson<SessionSnapshot>("/api/session", {
        method: "POST",
        body: JSON.stringify({ input: trimmed }),
      });
      if (snap) setSnapshot(snap);
      void persistPrefs({ last_url: trimmed }).catch(() => {
        // Server may already persist last_url.
      });
    } catch (err) {
      if (err instanceof ApiClientError) {
        showToast(tError(err.payload), "err");
        if (err.payload.code === "session.already_running" || err.payload.code === "session.stopping") {
          apiJson<SessionSnapshot>("/api/state")
            .then((current) => {
              if (current) setSnapshot(current);
            })
            .catch(() => {
              // Ignore secondary sync error.
            });
        }
      } else {
        showToast(t("error.unknown"), "err");
      }
    } finally {
      setConnectBusy(false);
    }
  };

  const handleStop = async (): Promise<void> => {
    setConnectBusy(true);
    try {
      const snap = await apiJson<SessionSnapshot | undefined>("/api/session", {
        method: "DELETE",
      });
      if (snap) setSnapshot(snap);
    } catch (err) {
      if (err instanceof ApiClientError) {
        showToast(tError(err.payload), "err");
        if (err.payload.code === "session.already_running" || err.payload.code === "session.stopping") {
          apiJson<SessionSnapshot>("/api/state")
            .then((current) => {
              if (current) setSnapshot(current);
            })
            .catch(() => {
              // Ignore secondary sync error.
            });
        }
      } else {
        showToast(t("error.unknown"), "err");
      }
    } finally {
      setConnectBusy(false);
    }
  };

  const handleToggleTts = async (enabled: boolean): Promise<void> => {
    setPrefs((prev) => ({
      ...prev,
      tts: { ...prev.tts, enabled },
    }));
    try {
      await persistPrefs({ tts: { enabled } });
      showToast(t(enabled ? "home.tts.enabled_toast" : "home.tts.disabled_toast"), "ok");
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setTtsTestError(msg);
      showToast(msg, "err");
    }
  };

  const handleTestTts = async (): Promise<void> => {
    setTtsBusy(true);
    setTtsTestError(null);
    try {
      const res = await apiJson<{ ok: boolean; text?: string; url?: string }>("/api/tts/test", {
        method: "POST",
        body: JSON.stringify({ text: buildSampleSentence(prefs.tts), local_preview: false }),
      });
      if (!res?.ok) {
        showToast(t("error.unknown"), "err");
        return;
      }
      showToast(t("home.tts.test_toast"), "ok");
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setTtsTestError(msg);
      showToast(msg, "err");
    } finally {
      setTtsBusy(false);
    }
  };

  const port = prefs.port || 7878;
  const readerUrl = `http://127.0.0.1:${port}/reader/`;

  const previewQuery = useMemo(
    () =>
      OverlaySettings.fromPrefs(prefs.overlay, { preview: "day", lang }).toQueryString({
        includePreview: true,
      }),
    [prefs.overlay, lang],
  );

  const obsQuery = useMemo(
    () => OverlaySettings.fromPrefs(prefs.overlay).toQueryString(),
    [prefs.overlay],
  );

  const obsUrl = `http://127.0.0.1:${port}/overlay${obsQuery}`;

  const themeOptions = useMemo<SelectOption<OverlayTheme>[]>(
    () => [
      { value: "default", label: t("home.obs.theme_default") },
      { value: "dark", label: t("home.obs.theme_dark") },
      { value: "high-contrast", label: t("home.obs.theme_high_contrast") },
    ],
    [t],
  );

  const providerLabel =
    prefs.tts.provider === "google_cloud"
      ? t("home.tts.provider_cloud")
      : t("home.tts.provider_translate");
  const ttsSummary = t("home.tts.provider_line", {
    provider: providerLabel,
    min: formatVnd(prefs.tts.min_amount_vnd, lang),
  });

  const streamMeta = useMemo(() => {
    const state = snapshot?.state;
    if (!state || state.state === "idle") {
      return null;
    }
    switch (state.state) {
      case "live":
        return {
          stateName: "live",
          badge: "LIVE",
          title: state.info.title || state.info.video_id,
          sub: state.info.channel || state.info.video_id,
          thumbUrl: `https://i.ytimg.com/vi/${encodeURIComponent(state.info.video_id)}/mqdefault.jpg`,
        };
      case "connecting":
        return {
          stateName: "connecting",
          badge: "…",
          title: t("status.connecting"),
          sub: parsedTarget?.id ?? urlInput.trim(),
          thumbUrl: null,
        };
      case "reconnecting":
        return {
          stateName: "reconnecting",
          badge: "…",
          title: t("status.reconnecting_attempt", { attempt: state.attempt }),
          sub: parsedTarget?.id ?? urlInput.trim(),
          thumbUrl: null,
        };
      case "ended":
        return {
          stateName: "ended",
          badge: "END",
          title: t("status.ended"),
          sub: "",
          thumbUrl: null,
        };
      case "failed":
        return {
          stateName: "failed",
          badge: "ERR",
          title: t("status.failed"),
          sub: tError({ code: state.reason }),
          thumbUrl: null,
        };
    }
  }, [snapshot, t, tError, parsedTarget, urlInput]);

  const formattedLastTtsError = prefs.tts_last_error
    ? /^[a-z0-9_]+\.[a-z0-9_]+$/.test(prefs.tts_last_error)
      ? tError({ code: prefs.tts_last_error })
      : prefs.tts_last_error
    : null;
  const effectiveTtsError = ttsTestError || formattedLastTtsError;

  const handleCopyReader = async (): Promise<void> => {
    const ok = await copyToClipboard(readerUrl);
    if (ok) showToast(t("home.reader.copied"), "ok");
  };

  const handleCopyObs = async (): Promise<void> => {
    const ok = await copyToClipboard(obsUrl);
    if (ok) showToast(t("home.obs.copied"), "ok");
  };

  const alignOptions: readonly { value: OverlayAlign; label: string }[] = [
    { value: "left", label: t("home.obs.left") },
    { value: "right", label: t("home.obs.right") },
  ];

  const layoutOptions: readonly { value: OverlayLayout; label: string }[] = [
    { value: "small", label: t("home.obs.layout_small") },
    { value: "big", label: t("home.obs.layout_big") },
  ];

  const onlyOptions: readonly { value: OverlayOnly; label: string }[] = [
    { value: "all", label: t("home.obs.show_all") },
    { value: "members", label: t("home.obs.show_members") },
    { value: "paid", label: t("home.obs.show_paid") },
  ];

  return (
    <>
      <NavBar page="home" snapshot={snapshot} />
      <main className="page">
        <div className="page-head">
          <h1>{t("home.title")}</h1>
          <p>{t("home.subtitle")}</p>
        </div>

        <div className="grid">
          <div className="stack">
            {/* Connect Card */}
            <section className="card" aria-labelledby="c-connect">
              <h2 id="c-connect">{t("home.connect.title")}</h2>
              <p className="hint">{t("home.connect.hint")}</p>

              <div className="field">
                <label htmlFor="url">{t("home.connect.label")}</label>
                <input
                  id="url"
                  className={`input${hasInput ? (parsedTarget ? " ok" : " bad") : ""}`}
                  autoComplete="off"
                  spellCheck={false}
                  placeholder={t("home.connect.placeholder")}
                  value={urlInput}
                  onChange={(e) => setUrlInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !connectBusy) {
                      void handleStart();
                    }
                  }}
                />
                <small
                  className={`url-hint${hasInput ? (parsedTarget ? " ok" : " bad") : ""}`}
                  aria-live="polite"
                >
                  {hasInput
                    ? parsedTarget
                      ? t("home.connect.valid", {
                          kind: t(
                            parsedTarget.kind === "video"
                              ? "home.connect.kind_video"
                              : "home.connect.kind_channel",
                          ),
                          id: parsedTarget.id,
                        })
                      : t("home.connect.invalid")
                    : ""}
                </small>
                <div className="formats">
                  <span>{t("home.connect.accepts")}</span>{" "}
                  <code>youtube.com/watch?v=…</code>{" "}
                  <code>youtu.be/…</code>{" "}
                  <code>/live/…</code>{" "}
                  <code>@tenkenh</code>{" "}
                  <code>UC…</code>{" "}
                  <span>{t("home.connect.or_id")}</span>
                </div>
              </div>

              <div className="row">
                <button
                  type="button"
                  className="btn go"
                  disabled={connectBusy || Boolean(snapshot?.stopping)}
                  onClick={() => void handleStart()}
                >
                  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <path d="M7 4.5v15l12.5-7.5z" />
                  </svg>
                  <span>{t("home.connect.start")}</span>
                </button>
                {activeSession ? (
                  <button
                    type="button"
                    className="btn stop"
                    disabled={connectBusy || Boolean(snapshot?.stopping)}
                    onClick={() => void handleStop()}
                  >
                    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                      <rect x="6" y="6" width="12" height="12" rx="2" />
                    </svg>
                    <span>{t("home.connect.stop")}</span>
                  </button>
                ) : null}
              </div>

              {streamMeta ? (
                <div className="stream show" data-state={streamMeta.stateName}>
                  <div className="thumb">
                    {streamMeta.thumbUrl ? (
                      <img className="thumb-img" src={streamMeta.thumbUrl} alt="" />
                    ) : null}
                    <span className="thumb-badge">{streamMeta.badge}</span>
                  </div>
                  <div className="stream-meta">
                    <b translate="no">{streamMeta.title}</b>
                    {streamMeta.sub ? <span>{streamMeta.sub}</span> : null}
                  </div>
                </div>
              ) : null}
            </section>

            {/* Reader Quick Card */}
            <section className="card" aria-labelledby="c-reader">
              <h2 id="c-reader">{t("home.reader.title")}</h2>
              <p className="hint">{t("home.reader.hint")}</p>
              <div className="row">
                <a className="btn primary" href="/reader/" target="_blank" rel="noopener noreferrer">
                  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <path d="M14 3h7v7h-2V6.4l-9.3 9.3-1.4-1.4L17.6 5H14zM5 5h6v2H5v12h12v-6h2v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z" />
                  </svg>
                  <span>{t("home.reader.open")}</span>
                </a>
                <button type="button" className="btn" onClick={() => void handleCopyReader()}>
                  {t("home.reader.copy")}
                </button>
              </div>
            </section>

            {/* Voice (TTS) Quick Card */}
            <section className="card" aria-labelledby="c-tts">
              <h2 id="c-tts">
                <span className="ytok" aria-hidden="true">
                  <svg viewBox="0 0 36 36">
                    <circle cx="18" cy="18" r="16.5" fill="#FF7A1A" stroke="#fff" strokeWidth="3" />
                    <path
                      transform="translate(7.5 7.5) scale(.875)"
                      d="M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 8v8a4.5 4.5 0 0 0 2.5-4zM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6z"
                      fill="#fff"
                    />
                  </svg>
                </span>
                <span>{t("home.tts.title")}</span>
              </h2>
              <label className="switch">
                <span>{t("home.tts.enable")}</span>
                <input
                  type="checkbox"
                  checked={prefs.tts.enabled}
                  onChange={(e) => void handleToggleTts(e.target.checked)}
                />
              </label>
              <div className="tts-line">
                <span className="who">{ttsSummary}</span>
              </div>
              {effectiveTtsError ? (
                <div className="note err" role="status" style={{ marginTop: 12 }}>
                  {effectiveTtsError}
                </div>
              ) : null}
              <div className="row" style={{ marginTop: 14 }}>
                <button
                  type="button"
                  className="btn"
                  disabled={ttsBusy}
                  onClick={() => void handleTestTts()}
                >
                  {t("home.tts.test")}
                </button>
                <a className="btn" href="/control/settings.html#voice">
                  {t("home.tts.configure")}
                </a>
              </div>
            </section>
          </div>

          {/* OBS Overlay Builder Card */}
          <section className="card" aria-labelledby="c-obs">
            <h2 id="c-obs">{t("home.obs.title")}</h2>
            <p className="hint">{t("home.obs.hint")}</p>

            <div
              className="obs-stage"
              style={{ "--frame-w": `${PREVIEW_DISPLAY_WIDTH[prefs.overlay.layout] ?? 600}px` } as CSSProperties}
            >
              <div className="obs-frame">
                <div className="field">
                  <span>{t("home.obs.layout")}</span>
                  <div className="seg" role="group" aria-label={t("home.obs.layout")}>
                    {layoutOptions.map((opt) => (
                      <button
                        key={opt.value}
                        type="button"
                        aria-pressed={prefs.overlay.layout === opt.value}
                        onClick={() => updateOverlay("layout", opt.value)}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                  <small>
                    {prefs.overlay.layout === "big"
                      ? t("home.obs.layout_big_hint")
                      : t("home.obs.layout_small_hint")}
                  </small>
                </div>

                <p className="preview-caption">
                  {t("home.obs.preview_tag", { width: frame.width, height: frame.height })}
                </p>
                <div
                  className="preview"
                  ref={previewRef}
                  style={{ aspectRatio: `${frame.width} / ${frame.height}` }}
                >
                  <iframe
                    title={t("home.obs.preview_title")}
                    src={`/overlay${previewQuery}`}
                    width={frame.width}
                    height={frame.height}
                    style={{ transform: `scale(${previewScale})` }}
                  />
                </div>
              </div>

            <div className="opts">
              <div className="field">
                <label htmlFor="max">
                  <span>{t("home.obs.max")}</span>
                  <em>{t("home.obs.max_value", { n: prefs.overlay.max })}</em>
                </label>
                <input
                  id="max"
                  type="range"
                  min={OVERLAY_SIZE.max.min}
                  max={OVERLAY_SIZE.max.max}
                  step={OVERLAY_SIZE.max.step}
                  value={prefs.overlay.max}
                  onChange={(e) => updateOverlay("max", Number(e.target.value))}
                />
                <small>{t("home.obs.max_hint")}</small>
              </div>

              <div className="field">
                <span>{t("home.obs.align")}</span>
                <div className="seg" role="group" aria-label={t("home.obs.align")}>
                  {alignOptions.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      aria-pressed={prefs.overlay.align === opt.value}
                      onClick={() => updateOverlay("align", opt.value)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="field">
                <label htmlFor="fade">
                  <span>{t("home.obs.fade")}</span>
                  <em>
                    {prefs.overlay.fade === 0
                      ? t("home.obs.fade_never")
                      : t("home.obs.fade_value", { n: prefs.overlay.fade })}
                  </em>
                </label>
                <input
                  id="fade"
                  type="range"
                  min={0}
                  max={120}
                  step={5}
                  value={prefs.overlay.fade}
                  onChange={(e) => updateOverlay("fade", Number(e.target.value))}
                />
              </div>

              <div className="field">
                <span>{t("home.obs.show")}</span>
                <div className="seg" role="group" aria-label={t("home.obs.show")}>
                  {onlyOptions.map((opt) => (
                    <button
                      key={opt.value}
                      type="button"
                      aria-pressed={prefs.overlay.only === opt.value}
                      onClick={() => updateOverlay("only", opt.value)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>

              <div className="field" style={{ gridColumn: "1 / -1" }}>
                <label htmlFor="theme">{t("home.obs.theme")}</label>
                <CustomSelect
                  id="theme"
                  value={prefs.overlay.theme}
                  options={themeOptions}
                  ariaLabel={t("home.obs.theme")}
                  onChange={(next) => updateOverlay("theme", next)}
                />
              </div>

              <div className="opts-switches">
                <label className="switch">
                  <span>{t("home.obs.avatar")}</span>
                  <input
                    type="checkbox"
                    checked={prefs.overlay.avatar}
                    onChange={(e) => updateOverlay("avatar", e.target.checked)}
                  />
                </label>
                <label className="switch">
                  <span>{t("home.obs.badges")}</span>
                  <input
                    type="checkbox"
                    checked={prefs.overlay.badges}
                    onChange={(e) => updateOverlay("badges", e.target.checked)}
                  />
                </label>
                <label className="switch">
                  <span>{t("home.obs.hide_commands")}</span>
                  <input
                    type="checkbox"
                    checked={prefs.overlay.hide_commands}
                    onChange={(e) => updateOverlay("hide_commands", e.target.checked)}
                  />
                </label>
                <label className="switch">
                  <span>{t("home.obs.celebrate")}</span>
                  <input
                    type="checkbox"
                    checked={prefs.overlay.celebrate}
                    onChange={(e) => updateOverlay("celebrate", e.target.checked)}
                  />
                </label>
              </div>
            </div>
            </div>

            <div className="field" style={{ marginTop: 12 }}>
              <label htmlFor="obs-url">{t("home.obs.url_label")}</label>
              <div className="url">
                <input
                  id="obs-url"
                  className="input"
                  readOnly
                  value={obsUrl}
                  aria-label={t("home.obs.url_aria")}
                  onFocus={(e) => e.currentTarget.select()}
                />
                <button type="button" className="btn primary" onClick={() => void handleCopyObs()}>
                  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <path d="M8 3h11a2 2 0 0 1 2 2v11h-2V5H8zM5 7h10a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z" />
                  </svg>
                  <span>{t("home.obs.copy")}</span>
                </button>
              </div>
            </div>

            <ol className="steps">
              <li>
                <span>
                  {t("home.obs.step1_pre")} <b>Sources → + → Browser</b>
                  {t("home.obs.step1_post")}
                </span>
              </li>
              <li>
                <span>
                  {t("home.obs.step2", { width: frame.width, height: frame.height })}
                </span>
              </li>
              <li>
                <span>
                  {t("home.obs.step3_pre")} <b>Control audio via OBS</b> {t("home.obs.step3_post")}
                </span>
              </li>
            </ol>
          </section>
        </div>
      </main>
      {switchTarget ? (
        <div
          className="confirm-scrim"
          onClick={() => {
            if (!connectBusy) setSwitchTarget(null);
          }}
        >
          <div
            className="confirm-pop"
            role="dialog"
            aria-modal="true"
            aria-labelledby="switch-title"
            onClick={(event) => event.stopPropagation()}
          >
            <h2 id="switch-title">{t("home.connect.switch_title")}</h2>
            <p>{t("home.connect.switch_body")}</p>
            <div className="row">
              <button
                type="button"
                className="btn"
                disabled={connectBusy}
                onClick={() => setSwitchTarget(null)}
              >
                {t("home.connect.switch_cancel")}
              </button>
              <button
                type="button"
                className="btn go"
                disabled={connectBusy}
                onClick={() => {
                  const next = switchTarget;
                  setSwitchTarget(null);
                  void startSession(next, true);
                }}
              >
                {t("home.connect.switch_confirm")}
              </button>
            </div>
          </div>
        </div>
      ) : null}
      <ToastHost />
    </>
  );
};

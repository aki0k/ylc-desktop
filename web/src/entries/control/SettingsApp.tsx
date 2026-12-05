import { useCallback, useEffect, useRef, useState } from "react";
import { NavBar } from "@/components/NavBar";
import { ToastHost, showToast } from "@/components/ToastHost";
import { useI18n } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import type {
  AppPrefs,
  ModerationListsPayload,
  PrefsUpdatePayload,
  SessionSnapshot,
  TtsRules,
} from "@/types/api";
import { ModerationSection } from "@/entries/control/ModerationSection";
import { VoiceSection } from "@/entries/control/VoiceSection";
import {
  DEFAULT_MODERATION_PAYLOAD,
  DEFAULT_PREFS,
  normalizeModerationPayload,
  normalizePrefs,
} from "@/entries/control/shared-helpers";

type SectionId = "voice" | "moderation" | "server" | "data";
type SaveState = "saved" | "saving" | "error";

const SECTION_IDS: readonly SectionId[] = ["voice", "moderation", "server", "data"];

const readHashSection = (): SectionId => {
  const raw = window.location.hash.replace(/^#/, "");
  if (raw === "voice" || raw === "moderation" || raw === "server" || raw === "data") {
    return raw;
  }
  return "voice";
};

export const SettingsApp = () => {
  const { t, tError } = useI18n();
  const [snapshot, setSnapshot] = useState<SessionSnapshot | null>(null);
  const [prefs, setPrefs] = useState<AppPrefs>(DEFAULT_PREFS);
  const [moderation, setModeration] = useState<ModerationListsPayload>(DEFAULT_MODERATION_PAYLOAD);
  const [activeSection, setActiveSection] = useState<SectionId>(() => readHashSection());
  const [saveState, setSaveState] = useState<SaveState>("saved");
  const [resetBusy, setResetBusy] = useState(false);

  const prefsTimerRef = useRef<number | null>(null);
  const modTimerRef = useRef<number | null>(null);
  const pendingPrefsPatchRef = useRef<PrefsUpdatePayload>({});
  const latestModRef = useRef<ModerationListsPayload>(DEFAULT_MODERATION_PAYLOAD);
  const modSaveSeqRef = useRef(0);

  useEffect(() => {
    document.title = t("settings.page_title");
  }, [t]);

  const loadAll = useCallback(async () => {
    const [stateRes, prefsRes, modRes] = await Promise.allSettled([
      apiJson<SessionSnapshot>("/api/state"),
      apiJson<Partial<AppPrefs>>("/api/prefs"),
      apiJson<Partial<ModerationListsPayload>>("/api/moderation/lists"),
    ]);

    if (stateRes.status === "fulfilled" && stateRes.value) {
      setSnapshot(stateRes.value);
    }
    if (prefsRes.status === "fulfilled" && prefsRes.value) {
      setPrefs(normalizePrefs(prefsRes.value));
    }
    if (modRes.status === "fulfilled" && modRes.value) {
      const normalized = normalizeModerationPayload(modRes.value);
      latestModRef.current = normalized;
      setModeration(normalized);
    }
  }, []);

  useEffect(() => {
    let active = true;
    void loadAll();

    // Avoid holding a persistent SSE connection on Settings so the browser's
    // per-origin HTTP/1.1 connection pool stays free for Control, Reader, and OBS.
    const refreshState = () => {
      if (document.visibilityState === "hidden") return;
      apiJson<SessionSnapshot>("/api/state")
        .then((nextSnap) => {
          if (active && nextSnap) setSnapshot(nextSnap);
        })
        .catch(() => {
          // Server temporarily unavailable.
        });
    };

    window.addEventListener("focus", refreshState);
    document.addEventListener("visibilitychange", refreshState);

    return () => {
      active = false;
      window.removeEventListener("focus", refreshState);
      document.removeEventListener("visibilitychange", refreshState);
    };
  }, [loadAll]);

  useEffect(() => {
    const onHashChange = () => {
      setActiveSection(readHashSection());
    };
    window.addEventListener("hashchange", onHashChange);

    if (typeof IntersectionObserver === "undefined") {
      return () => window.removeEventListener("hashchange", onHashChange);
    }

    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries
          .filter((e) => e.isIntersecting)
          .sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
        const top = visible[0];
        if (!top) return;
        const id = top.target.id;
        if (id === "voice" || id === "moderation" || id === "server" || id === "data") {
          setActiveSection(id);
        }
      },
      { rootMargin: "-15% 0px -65% 0px", threshold: 0.01 },
    );

    for (const id of SECTION_IDS) {
      const el = document.getElementById(id);
      if (el) observer.observe(el);
    }

    return () => {
      observer.disconnect();
      window.removeEventListener("hashchange", onHashChange);
    };
  }, []);

  useEffect(() => {
    return () => {
      if (prefsTimerRef.current !== null) window.clearTimeout(prefsTimerRef.current);
      if (modTimerRef.current !== null) window.clearTimeout(modTimerRef.current);
    };
  }, []);

  const flushPrefsPatch = useCallback(async () => {
    const patch = pendingPrefsPatchRef.current;
    pendingPrefsPatchRef.current = {};
    if (Object.keys(patch).length === 0) return;

    setSaveState("saving");
    try {
      const updated = await apiJson<Partial<AppPrefs>>("/api/prefs", {
        method: "PUT",
        body: JSON.stringify(patch),
      });
      if (updated) {
        setPrefs(normalizePrefs(updated));
      }
      setSaveState("saved");
    } catch (err) {
      setSaveState("error");
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      showToast(msg, "err");
    }
  }, [t, tError]);

  const queuePrefsPatch = useCallback(
    (patch: PrefsUpdatePayload, immediate = false) => {
      const prev = pendingPrefsPatchRef.current;
      pendingPrefsPatchRef.current = {
        ...prev,
        ...patch,
        tts: patch.tts ? { ...prev.tts, ...patch.tts } : prev.tts,
        overlay: patch.overlay ? { ...prev.overlay, ...patch.overlay } : prev.overlay,
      };
      setSaveState("saving");

      if (prefsTimerRef.current !== null) {
        window.clearTimeout(prefsTimerRef.current);
        prefsTimerRef.current = null;
      }

      if (immediate) {
        void flushPrefsPatch();
      } else {
        prefsTimerRef.current = window.setTimeout(() => {
          prefsTimerRef.current = null;
          void flushPrefsPatch();
        }, 350);
      }
    },
    [flushPrefsPatch],
  );

  const handleUpdateTts = useCallback(
    (patch: Partial<TtsRules>, immediate = false) => {
      setPrefs((prev) => ({
        ...prev,
        tts: { ...prev.tts, ...patch },
      }));
      queuePrefsPatch({ tts: patch }, immediate);
    },
    [queuePrefsPatch],
  );

  const handleSaveCloudKey = useCallback(async (apiKey: string): Promise<void> => {
    setSaveState("saving");
    const updated = await apiJson<Partial<AppPrefs>>("/api/prefs", {
      method: "PUT",
      body: JSON.stringify({ cloud_api_key: apiKey }),
    });
    if (updated) {
      setPrefs(normalizePrefs(updated));
    }
    setSaveState("saved");
  }, []);

  const handleClearCloudKey = useCallback(async (): Promise<void> => {
    setSaveState("saving");
    const updated = await apiJson<Partial<AppPrefs>>("/api/prefs", {
      method: "PUT",
      body: JSON.stringify({ cloud_api_key: "" }),
    });
    if (updated) {
      setPrefs(normalizePrefs(updated));
    } else {
      setPrefs((prev) => ({
        ...prev,
        has_cloud_api_key: false,
        cloud_api_key_masked: null,
      }));
    }
    setSaveState("saved");
  }, []);

  const flushModerationSave = useCallback(async () => {
    const seq = ++modSaveSeqRef.current;
    const payload = latestModRef.current;
    setSaveState("saving");
    try {
      const updated = await apiJson<Partial<ModerationListsPayload>>("/api/moderation/lists", {
        method: "PUT",
        body: JSON.stringify({ lists: payload.lists, settings: payload.settings }),
      });
      if (seq === modSaveSeqRef.current) {
        if (updated) {
          const normalized = normalizeModerationPayload(updated);
          latestModRef.current = normalized;
          setModeration(normalized);
        }
        setSaveState("saved");
      }
    } catch (err) {
      if (seq === modSaveSeqRef.current) {
        setSaveState("error");
      }
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      showToast(msg, "err");
    }
  }, [t, tError]);

  const handleChangeModeration = useCallback(
    (
      updater: (prev: ModerationListsPayload) => ModerationListsPayload,
      immediate = false,
    ) => {
      const next = updater(latestModRef.current);
      latestModRef.current = next;
      setModeration(next);
      setSaveState("saving");

      if (modTimerRef.current !== null) {
        window.clearTimeout(modTimerRef.current);
        modTimerRef.current = null;
      }

      if (immediate) {
        void flushModerationSave();
      } else {
        modTimerRef.current = window.setTimeout(() => {
          modTimerRef.current = null;
          void flushModerationSave();
        }, 350);
      }
    },
    [flushModerationSave],
  );

  const handlePortChange = (raw: string) => {
    const num = Math.round(Number(raw) || 0);
    setPrefs((prev) => ({ ...prev, port: num }));
    if (num >= 1024 && num <= 65535) {
      queuePrefsPatch({ port: num });
    }
  };

  const handleResetAll = async (): Promise<void> => {
    if (!window.confirm(t("settings.data.reset_confirm"))) return;
    setResetBusy(true);
    setSaveState("saving");
    try {
      const updated = await apiJson<Partial<AppPrefs>>("/api/prefs/reset", {
        method: "POST",
      });
      if (updated) {
        setPrefs(normalizePrefs(updated));
      } else {
        setPrefs(DEFAULT_PREFS);
      }
      await loadAll();
      setSaveState("saved");
      showToast(t("settings.data.reset_toast"), "ok");
    } catch (err) {
      setSaveState("error");
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      showToast(msg, "err");
    } finally {
      setResetBusy(false);
    }
  };

  const validPort = prefs.port >= 1024 && prefs.port <= 65535;
  const currentAddress = `http://127.0.0.1:${validPort ? prefs.port : 7878}`;

  return (
    <>
      <NavBar page="settings" snapshot={snapshot} />
      <main className="page">
        <div className="page-head">
          <h1>{t("settings.title")}</h1>
          <p>{t("settings.subtitle")}</p>
        </div>

        <div className="layout">
          <nav className="side" aria-label={t("settings.sections_aria")}>
            <a
              href="#voice"
              className={activeSection === "voice" ? "on" : undefined}
              onClick={() => setActiveSection("voice")}
            >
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
              <span>{t("settings.nav_tts")}</span>
            </a>

            <a
              href="#moderation"
              className={activeSection === "moderation" ? "on" : undefined}
              onClick={() => setActiveSection("moderation")}
            >
              <span className="ytok" aria-hidden="true">
                <svg viewBox="0 0 36 36">
                  <circle cx="18" cy="18" r="16.5" fill="#3D5AFE" stroke="#fff" strokeWidth="3" />
                  <path
                    transform="translate(7.5 7.5) scale(.875)"
                    d="M12 2 4 5.5v6.2c0 5.1 3.4 9.8 8 11.3 4.6-1.5 8-6.2 8-11.3V5.5L12 2zm-1 14-3.5-3.5 1.4-1.4L11 13.2l4.6-4.6 1.4 1.4L11 16z"
                    fill="#fff"
                  />
                </svg>
              </span>
              <span>{t("settings.nav_moderation")}</span>
            </a>

            <a
              href="#server"
              className={activeSection === "server" ? "on" : undefined}
              onClick={() => setActiveSection("server")}
            >
              <span className="ytok" aria-hidden="true">
                <svg viewBox="0 0 36 36">
                  <circle cx="18" cy="18" r="16.5" fill="#1B1530" stroke="#fff" strokeWidth="3" />
                  <path
                    transform="translate(7.5 7.5) scale(.875)"
                    d="M4 5h16a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zm0 9h16a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2zm2-6v1.5h2V8H6zm0 9v1.5h2V17H6z"
                    fill="#fff"
                  />
                </svg>
              </span>
              <span>{t("settings.nav_server")}</span>
            </a>

            <a
              href="#data"
              className={activeSection === "data" ? "on" : undefined}
              onClick={() => setActiveSection("data")}
            >
              <span className="ytok" aria-hidden="true">
                <svg viewBox="0 0 36 36">
                  <circle cx="18" cy="18" r="16.5" fill="#7C4DFF" stroke="#fff" strokeWidth="3" />
                  <path
                    transform="translate(7.5 7.5) scale(.875)"
                    d="M6 2h9l5 5v13a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm8 1.5V8h4.5L14 3.5zM8 12v2h8v-2H8zm0 4v2h6v-2H8z"
                    fill="#fff"
                  />
                </svg>
              </span>
              <span>{t("settings.nav_data")}</span>
            </a>
          </nav>

          <div className="sections">
            <VoiceSection
              prefs={prefs}
              onUpdateTts={handleUpdateTts}
              onSaveCloudKey={handleSaveCloudKey}
              onClearCloudKey={handleClearCloudKey}
            />

            <ModerationSection
              moderation={moderation}
              mlStatus={prefs.ml_status}
              onChangeModeration={handleChangeModeration}
            />

            {/* 3. CONNECTION & SERVER */}
            <section className="card" id="server" aria-labelledby="h-server">
              <h2 id="h-server">
                <span className="ytok" aria-hidden="true">
                  <svg viewBox="0 0 36 36">
                    <circle cx="18" cy="18" r="16.5" fill="#1B1530" stroke="#fff" strokeWidth="3" />
                    <path
                      transform="translate(7.5 7.5) scale(.875)"
                      d="M4 5h16a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zm0 9h16a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2zm2-6v1.5h2V8H6zm0 9v1.5h2V17H6z"
                      fill="#fff"
                    />
                  </svg>
                </span>
                <span>{t("settings.server.title")}</span>
              </h2>
              <p className="hint">{t("settings.server.hint")}</p>

              <div className="two">
                <div className="field">
                  <label htmlFor="server-port">{t("settings.server.port")}</label>
                  <input
                    id="server-port"
                    className={`input${validPort ? "" : " bad"}`}
                    type="number"
                    min={1024}
                    max={65535}
                    inputMode="numeric"
                    value={prefs.port}
                    onChange={(e) => handlePortChange(e.target.value)}
                  />
                  <small>{t("settings.server.port_hint")}</small>
                </div>
                <div className="field">
                  <span>{t("settings.server.addr")}</span>
                  <div className="path" translate="no">
                    {currentAddress}
                  </div>
                </div>
              </div>

              <label className="switch">
                <span>{t("settings.server.open_browser")}</span>
                <input
                  type="checkbox"
                  checked={prefs.open_browser_on_start}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setPrefs((prev) => ({ ...prev, open_browser_on_start: checked }));
                    queuePrefsPatch({ open_browser_on_start: checked }, true);
                  }}
                />
              </label>

              <label className="switch">
                <span>{t("settings.server.auto_reconnect")}</span>
                <input
                  type="checkbox"
                  checked={prefs.auto_reconnect}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setPrefs((prev) => ({ ...prev, auto_reconnect: checked }));
                    queuePrefsPatch({ auto_reconnect: checked }, true);
                  }}
                />
              </label>
            </section>

            {/* 4. DATA & THIRD-PARTY NOTICES */}
            <section className="card" id="data" aria-labelledby="h-data">
              <h2 id="h-data">
                <span className="ytok" aria-hidden="true">
                  <svg viewBox="0 0 36 36">
                    <circle cx="18" cy="18" r="16.5" fill="#7C4DFF" stroke="#fff" strokeWidth="3" />
                    <path
                      transform="translate(7.5 7.5) scale(.875)"
                      d="M6 2h9l5 5v13a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm8 1.5V8h4.5L14 3.5zM8 12v2h8v-2H8zm0 4v2h6v-2H8z"
                      fill="#fff"
                    />
                  </svg>
                </span>
                <span>{t("settings.data.title")}</span>
              </h2>
              <p className="hint">{t("settings.data.hint")}</p>

              <div className="field">
                <span>{t("settings.data.config_file")}</span>
                <div className="path" translate="no">
                  {prefs.config_path || "~/Library/Application Support/YLC/prefs.json"}
                </div>
              </div>

              <div className="field" style={{ marginBottom: 8 }}>
                <span>{t("settings.data.notices_title")}</span>
              </div>
              <div className="notices">
                <div className="notice-item">
                  <div className="notice-head">
                    <b translate="no">Horizon-Labs/multilingual-toxicity-small</b>
                    <span className="badge">Apache-2.0</span>
                  </div>
                  <p>{t("settings.data.notice_toxicity")}</p>
                </div>

                <div className="notice-item">
                  <div className="notice-head">
                    <b translate="no">jhu-clsp/mmBERT-small · Civil Comments</b>
                    <span className="badge neutral">Apache-2.0 · CC0</span>
                  </div>
                  <p>{t("settings.data.notice_backbone")}</p>
                </div>

                <div className="notice-item">
                  <div className="notice-head">
                    <b translate="no">youtube_chat_rs</b>
                    <span className="badge">MIT</span>
                  </div>
                  <p>{t("settings.data.notice_ytchat")}</p>
                </div>

                <div className="notice-item">
                  <div className="notice-head">
                    <b translate="no">Lexend Deca</b>
                    <span className="badge neutral">SIL OFL 1.1</span>
                  </div>
                  <p>{t("settings.data.notice_font")}</p>
                </div>
              </div>

              <button
                type="button"
                className="btn stop"
                disabled={resetBusy}
                onClick={() => void handleResetAll()}
              >
                {t("settings.data.reset")}
              </button>
            </section>
          </div>
        </div>
      </main>

      <span className="saved" data-state={saveState} aria-live="polite">
        {saveState === "saving"
          ? t("settings.saving")
          : saveState === "error"
            ? t("error.unknown")
            : t("settings.saved")}
      </span>
      <ToastHost />
    </>
  );
};

import { useMemo, useState } from "react";
import { CustomSelect, type SelectOption } from "@/components/CustomSelect";
import { showToast } from "@/components/ToastHost";
import { useI18n } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import type { AppPrefs, Lang, TtsProviderChoice, TtsRules } from "@/types/api";
import {
  buildSampleSentence,
  defaultVoiceForLang,
  getCloudVoicePresets,
  validateCloudApiKeyFormat,
} from "@/entries/control/shared-helpers";

export interface VoiceSectionProps {
  prefs: AppPrefs;
  onUpdateTts: (patch: Partial<TtsRules>, immediate?: boolean) => void;
  onSaveCloudKey: (apiKey: string) => Promise<void>;
  onClearCloudKey: () => Promise<void>;
}

interface CheckKeyResponse {
  ok?: boolean;
  voices?: string[];
}

export const VoiceSection = ({
  prefs,
  onUpdateTts,
  onSaveCloudKey,
  onClearCloudKey,
}: VoiceSectionProps) => {
  const { lang: uiLang, t, tError } = useI18n();
  const { tts } = prefs;

  const [cloudKeyInput, setCloudKeyInput] = useState("");
  const [cloudKeyDirty, setCloudKeyDirty] = useState(false);
  const [showKey, setShowKey] = useState(false);
  const [keyChecking, setKeyChecking] = useState(false);
  const [keyStatus, setKeyStatus] = useState<{ kind: "ok" | "err"; text: string } | null>(null);
  const [dynamicVoices, setDynamicVoices] = useState<string[]>([]);
  const [speakState, setSpeakState] = useState<{ kind: "info" | "ok" | "err"; text: string } | null>(
    null,
  );
  const [speakBusy, setSpeakBusy] = useState(false);

  const langOptions = useMemo<SelectOption<Lang>[]>(
    () => [
      { value: "vi", label: t("settings.tts.lang_vi"), sub: t("settings.tts.lang_vi_sub") },
      { value: "en", label: t("settings.tts.lang_en"), sub: t("settings.tts.lang_en_sub") },
    ],
    [t],
  );

  const voiceOptions = useMemo<SelectOption<string>[]>(() => {
    const presets = getCloudVoicePresets(tts.lang, uiLang);
    const seen = new Set(presets.map((p) => p.value));
    const extras: SelectOption<string>[] = [];

    for (const v of dynamicVoices) {
      if (!v || seen.has(v)) continue;
      const prefix = tts.lang === "en" ? "en-" : "vi-";
      if (!v.toLowerCase().startsWith(prefix)) continue;
      seen.add(v);
      extras.push({ value: v, label: v });
    }

    if (tts.voice && !seen.has(tts.voice)) {
      extras.unshift({ value: tts.voice, label: tts.voice });
    }

    return [...presets, ...extras];
  }, [tts.lang, tts.voice, uiLang, dynamicVoices]);

  const sampleSentence = useMemo(() => buildSampleSentence(tts), [tts]);

  const handleLangChange = (nextLang: Lang) => {
    const patch: Partial<TtsRules> = { lang: nextLang };
    const currentPrefix = nextLang === "en" ? "en-" : "vi-";
    if (!tts.voice.toLowerCase().startsWith(currentPrefix)) {
      patch.voice = defaultVoiceForLang(nextLang);
    }
    const prevDefaultSc =
      tts.lang === "en"
        ? "{name} donated {amount}. {message}"
        : "{name} donate {amount}. {message}";
    if (tts.super_chat_template.trim() === prevDefaultSc) {
      patch.super_chat_template =
        nextLang === "en"
          ? "{name} donated {amount}. {message}"
          : "{name} donate {amount}. {message}";
    }
    const prevDefaultGift =
      tts.lang === "en"
        ? "{name} gifted {count} memberships"
        : "{name} tặng {count} gói hội viên";
    if (tts.gift_template.trim() === prevDefaultGift) {
      patch.gift_template =
        nextLang === "en"
          ? "{name} gifted {count} memberships"
          : "{name} tặng {count} gói hội viên";
    }
    onUpdateTts(patch, true);
  };

  const handleProviderChange = (provider: TtsProviderChoice) => {
    onUpdateTts({ provider }, true);
  };

  const handleKeyBlur = async (): Promise<void> => {
    if (!cloudKeyDirty) return;
    const trimmed = cloudKeyInput.trim();
    if (!trimmed) {
      setCloudKeyDirty(false);
      return;
    }
    if (!validateCloudApiKeyFormat(trimmed)) {
      setKeyStatus({ kind: "err", text: t("settings.tts.key_invalid") });
      return;
    }
    try {
      await onSaveCloudKey(trimmed);
      setCloudKeyInput("");
      setCloudKeyDirty(false);
      setKeyStatus(null);
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setKeyStatus({ kind: "err", text: msg });
    }
  };

  const handleCheckKey = async (): Promise<void> => {
    const trimmed = cloudKeyInput.trim();
    if (trimmed && !validateCloudApiKeyFormat(trimmed)) {
      setKeyStatus({ kind: "err", text: t("settings.tts.key_invalid") });
      return;
    }
    if (!trimmed && !prefs.has_cloud_api_key) {
      setKeyStatus({ kind: "err", text: t("settings.tts.key_invalid") });
      return;
    }

    setKeyChecking(true);
    setKeyStatus(null);
    try {
      const res = await apiJson<CheckKeyResponse>("/api/tts/check-key", {
        method: "POST",
        body: JSON.stringify(trimmed ? { api_key: trimmed } : {}),
      });
      if (Array.isArray(res?.voices) && res.voices.length > 0) {
        setDynamicVoices(res.voices);
      }
      if (trimmed) {
        await onSaveCloudKey(trimmed);
        setCloudKeyInput("");
        setCloudKeyDirty(false);
      }
      setKeyStatus({ kind: "ok", text: t("settings.tts.key_valid") });
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setKeyStatus({ kind: "err", text: msg });
    } finally {
      setKeyChecking(false);
    }
  };

  const handleClearKey = async (): Promise<void> => {
    setCloudKeyInput("");
    setCloudKeyDirty(false);
    setKeyStatus(null);
    setDynamicVoices([]);
    try {
      await onClearCloudKey();
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setKeyStatus({ kind: "err", text: msg });
    }
  };

  const handleSpeakTest = async (): Promise<void> => {
    setSpeakBusy(true);
    setSpeakState({ kind: "info", text: t("settings.tts.testing") });
    try {
      const res = await apiJson<{ ok: boolean; text?: string; url?: string }>("/api/tts/test", {
        method: "POST",
        body: JSON.stringify({ text: sampleSentence, local_preview: false }),
      });
      if (!res?.ok) {
        setSpeakState({ kind: "err", text: t("settings.tts.test_err") });
        return;
      }
      setSpeakState({ kind: "ok", text: t("settings.tts.test_ok") });
      showToast(t("home.tts.test_toast"), "ok");
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("settings.tts.test_err");
      setSpeakState({ kind: "err", text: msg });
    } finally {
      setSpeakBusy(false);
    }
  };

  const volumePercent = Math.round(Math.min(1, Math.max(0, tts.volume)) * 100);
  const formattedRate =
    uiLang === "vi" ? `×${tts.rate.toFixed(2).replace(".", ",")}` : `×${tts.rate.toFixed(2)}`;
  const blockedWordsText = tts.blocked_words.join("\n");

  return (
    <section className="card" id="voice" aria-labelledby="h-voice">
      <h2 id="h-voice">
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
        <span>{t("settings.tts.title")}</span>
      </h2>
      <p className="hint">{t("settings.tts.hint")}</p>

      <label className="switch">
        <span>{t("settings.tts.enable")}</span>
        <input
          type="checkbox"
          checked={tts.enabled}
          onChange={(e) => onUpdateTts({ enabled: e.target.checked }, true)}
        />
      </label>

      <div className="field" style={{ marginTop: 12 }}>
        <label htmlFor="tts-lang">{t("settings.tts.lang")}</label>
        <CustomSelect
          id="tts-lang"
          value={tts.lang}
          options={langOptions}
          ariaLabel={t("settings.tts.lang")}
          onChange={handleLangChange}
        />
      </div>

      <div className="field">
        <span>{t("settings.tts.provider")}</span>
      </div>
      <div className="provider" role="radiogroup" aria-label={t("settings.tts.provider")}>
        <label className="prov">
          <input
            type="radio"
            name="tts-provider"
            value="google_translate"
            checked={tts.provider === "google_translate"}
            onChange={() => handleProviderChange("google_translate")}
          />
          <b>
            <span>{t("settings.tts.translate_name")}</span>
            <span className="badge">{t("settings.tts.translate_badge")}</span>
          </b>
          <span>{t("settings.tts.translate_desc")}</span>
        </label>
        <label className="prov">
          <input
            type="radio"
            name="tts-provider"
            value="google_cloud"
            checked={tts.provider === "google_cloud"}
            onChange={() => handleProviderChange("google_cloud")}
          />
          <b>{t("settings.tts.cloud_name")}</b>
          <span>{t("settings.tts.cloud_desc")}</span>
        </label>
      </div>

      <div className={`cloud${tts.provider === "google_cloud" ? " show" : ""}`}>
        <div className="field">
          <label htmlFor="cloud-key">
            <span>{t("settings.tts.api_key")}</span>
            <em>
              {keyStatus ? keyStatus.text : prefs.has_cloud_api_key ? t("settings.tts.api_key_configured") : ""}
            </em>
          </label>
          <div className="key">
            <input
              id="cloud-key"
              className={`input${keyStatus ? (keyStatus.kind === "ok" ? " ok" : " bad") : ""}`}
              type={showKey ? "text" : "password"}
              autoComplete="off"
              spellCheck={false}
              placeholder={
                prefs.has_cloud_api_key
                  ? t("settings.tts.api_key_configured")
                  : t("settings.tts.api_key_placeholder")
              }
              value={cloudKeyInput}
              onChange={(e) => {
                setCloudKeyInput(e.target.value);
                setCloudKeyDirty(true);
                if (keyStatus) setKeyStatus(null);
              }}
              onBlur={() => void handleKeyBlur()}
            />
            <button
              type="button"
              className="btn eye"
              aria-label={showKey ? t("settings.tts.hide_key") : t("settings.tts.show_key")}
              title={t("settings.tts.toggle_key")}
              onClick={() => setShowKey((prev) => !prev)}
            >
              <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M12 5c5 0 9 4.5 10 7-1 2.5-5 7-10 7S3 14.5 2 12c1-2.5 5-7 10-7zm0 3a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm0 2a2 2 0 1 1 0 4 2 2 0 0 1 0-4z" />
              </svg>
            </button>
            <button
              type="button"
              className="btn"
              disabled={keyChecking}
              onClick={() => void handleCheckKey()}
            >
              {t("settings.tts.check_key")}
            </button>
          </div>
          {prefs.has_cloud_api_key ? (
            <div className="key-saved-row">
              <span className="badge" translate="no">
                {prefs.cloud_api_key_masked || "AIza••••"}
              </span>
              <button
                type="button"
                className="btn sm"
                onClick={() => void handleClearKey()}
              >
                {t("settings.tts.clear_key")}
              </button>
            </div>
          ) : null}
          <small>{t("settings.tts.api_key_hint")}</small>
        </div>

        <div className="field">
          <label htmlFor="tts-voice">{t("settings.tts.voice")}</label>
          <CustomSelect
            id="tts-voice"
            value={tts.voice}
            options={voiceOptions}
            ariaLabel={t("settings.tts.voice")}
            onChange={(nextVoice) => onUpdateTts({ voice: nextVoice }, true)}
          />
          <small>{t("settings.tts.voice_hint")}</small>
        </div>

        <label className="switch">
          <span>{t("settings.tts.fallback")}</span>
          <input
            type="checkbox"
            checked={tts.fallback_to_translate}
            onChange={(e) => onUpdateTts({ fallback_to_translate: e.target.checked }, true)}
          />
        </label>
      </div>

      <div className="field">
        <span>{t("settings.tts.what_to_read")}</span>
      </div>
      <div className="checks">
        <label className="switch">
          <span>{t("settings.tts.read_super_chat")}</span>
          <input
            type="checkbox"
            checked={tts.read_super_chat}
            onChange={(e) => onUpdateTts({ read_super_chat: e.target.checked }, true)}
          />
        </label>
        <label className="switch">
          <span>{t("settings.tts.read_gift")}</span>
          <input
            type="checkbox"
            checked={tts.read_gift_purchase}
            onChange={(e) => onUpdateTts({ read_gift_purchase: e.target.checked }, true)}
          />
        </label>
      </div>

      <div className="two">
        <div className="field">
          <label htmlFor="tts-min-amount">
            <span>{t("settings.tts.min_amount")}</span>
            <em>₫</em>
          </label>
          <input
            id="tts-min-amount"
            className="input"
            type="number"
            min={0}
            step={1000}
            inputMode="numeric"
            value={tts.min_amount_vnd}
            onChange={(e) => {
              const parsed = Math.max(0, Math.round(Number(e.target.value) || 0));
              onUpdateTts({ min_amount_vnd: parsed });
            }}
          />
          <small>{t("settings.tts.min_amount_hint")}</small>
        </div>

        <div className="field">
          <label htmlFor="tts-max-chars">
            <span>{t("settings.tts.max_len")}</span>
            <em>{t("settings.tts.chars")}</em>
          </label>
          <input
            id="tts-max-chars"
            className="input"
            type="number"
            min={10}
            max={500}
            inputMode="numeric"
            value={tts.max_message_chars}
            onChange={(e) => {
              const parsed = Math.max(0, Math.round(Number(e.target.value) || 0));
              onUpdateTts({ max_message_chars: parsed });
            }}
          />
        </div>

        <div className="field">
          <label htmlFor="tts-volume">
            <span>{t("settings.tts.volume")}</span>
            <em>{volumePercent}%</em>
          </label>
          <input
            id="tts-volume"
            type="range"
            min={0}
            max={100}
            step={5}
            value={volumePercent}
            onChange={(e) => {
              const nextVol = Math.min(1, Math.max(0, Number(e.target.value) / 100));
              onUpdateTts({ volume: nextVol });
            }}
          />
        </div>

        <div className="field">
          <label htmlFor="tts-rate">
            <span>{t("settings.tts.rate")}</span>
            <em>{formattedRate}</em>
          </label>
          <input
            id="tts-rate"
            type="range"
            min={0.7}
            max={1.5}
            step={0.05}
            value={tts.rate}
            onChange={(e) => {
              const nextRate = Math.min(1.5, Math.max(0.7, Number(e.target.value)));
              onUpdateTts({ rate: nextRate });
            }}
          />
        </div>
      </div>

      <div className="field">
        <label htmlFor="tts-tpl-sc">{t("settings.tts.tpl_sc")}</label>
        <input
          id="tts-tpl-sc"
          className="input"
          value={tts.super_chat_template}
          onChange={(e) => onUpdateTts({ super_chat_template: e.target.value })}
        />
      </div>

      <div className="field">
        <label htmlFor="tts-tpl-gift">{t("settings.tts.tpl_gift")}</label>
        <input
          id="tts-tpl-gift"
          className="input"
          value={tts.gift_template}
          onChange={(e) => onUpdateTts({ gift_template: e.target.value })}
        />
        <div className="vars">
          <span>{t("settings.tts.vars")}</span>{" "}
          <code>{"{name}"}</code> <code>{"{amount}"}</code> <code>{"{message}"}</code>{" "}
          <code>{"{count}"}</code>
        </div>
      </div>

      <div className="field">
        <label htmlFor="tts-blocked-words">{t("settings.tts.blocklist")}</label>
        <textarea
          id="tts-blocked-words"
          className="input"
          placeholder={t("settings.tts.blocklist_placeholder")}
          value={blockedWordsText}
          onChange={(e) => {
            const words = e.target.value
              .split(/\r?\n/)
              .map((line) => line.trim())
              .filter(Boolean);
            onUpdateTts({ blocked_words: words });
          }}
        />
      </div>

      <div className="sample">
        <b>{t("settings.tts.sample")}</b>
        <span>{sampleSentence}</span>
      </div>

      <div className="row">
        <button
          type="button"
          className="btn primary"
          disabled={speakBusy}
          onClick={() => void handleSpeakTest()}
        >
          <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
            <path d="M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 8v8a4.5 4.5 0 0 0 2.5-4zM14 3.2v2.1a7 7 0 0 1 0 13.4v2.1a9 9 0 0 0 0-17.6z" />
          </svg>
          <span>{t("settings.tts.test")}</span>
        </button>
        <span className="vars">{t("settings.tts.test_hint")}</span>
      </div>

      {speakState ? (
        <div
          className={`note${speakState.kind === "ok" ? " ok" : speakState.kind === "err" ? " err" : ""}`}
          role="status"
          style={{ marginTop: 14 }}
        >
          {speakState.text}
        </div>
      ) : null}

      {prefs.tts_last_error ? (
        <div className="note err" role="status" style={{ marginTop: 12 }}>
          {/^[a-z0-9_]+\.[a-z0-9_]+$/.test(prefs.tts_last_error)
            ? tError({ code: prefs.tts_last_error })
            : prefs.tts_last_error}
        </div>
      ) : null}
    </section>
  );
};

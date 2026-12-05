import { ModerationReview } from "@/entries/control/ModerationReview";
import { useMemo, useRef, useState, type ReactNode } from "react";
import { CustomSelect, type SelectOption } from "@/components/CustomSelect";
import { showToast } from "@/components/ToastHost";
import { useI18n, type I18nKey } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import type {
  MlStatus,
  ModerationAction,
  ModerationListsPayload,
  ModerationSettingsPayload,
  ModerationTestResult,
  ModerationVerdict,
  SensitiveTopicMode,
  TextSpan,
} from "@/types/api";
import {
  buildYouTubeStudioBlockedWords,
  copyToClipboard,
  countActiveRules,
  describeModerationAction,
  describeModerationReason,
  maskTextWithSpans,
} from "@/entries/control/shared-helpers";

type RuleListKey = "vi_profanity" | "en_profanity" | "vi_sensitive" | "allowlist_vi" | "custom";

interface RuleTabMeta {
  key: RuleListKey;
  labelKey: I18nKey;
}

const RULE_TABS: readonly RuleTabMeta[] = [
  { key: "vi_profanity", labelKey: "moderation.list_vi" },
  { key: "en_profanity", labelKey: "moderation.list_en" },
  { key: "vi_sensitive", labelKey: "moderation.list_sensitive" },
  { key: "allowlist_vi", labelKey: "moderation.list_allowlist" },
  { key: "custom", labelKey: "moderation.list_custom" },
];

export interface ModerationSectionProps {
  moderation: ModerationListsPayload;
  mlStatus: MlStatus;
  onChangeModeration: (
    updater: (prev: ModerationListsPayload) => ModerationListsPayload,
    immediate?: boolean,
  ) => void;
}

const renderHighlightedSpans = (text: string, spans?: TextSpan[]): ReactNode => {
  if (!spans || spans.length === 0) return null;
  const sorted = [...spans]
    .filter((s) => s.start >= 0 && s.end > s.start && s.start < text.length)
    .sort((a, b) => a.start - b.start);
  if (sorted.length === 0) return null;

  const nodes: ReactNode[] = [];
  let cursor = 0;
  sorted.forEach((span, idx) => {
    const start = Math.max(cursor, span.start);
    const end = Math.min(text.length, span.end);
    if (start > cursor) {
      nodes.push(<span key={`t-${idx}`}>{text.slice(cursor, start)}</span>);
    }
    if (end > start) {
      nodes.push(<mark key={`m-${idx}`}>{text.slice(start, end)}</mark>);
      cursor = end;
    }
  });
  if (cursor < text.length) {
    nodes.push(<span key="t-end">{text.slice(cursor)}</span>);
  }
  return nodes;
};

export const ModerationSection = ({
  moderation,
  mlStatus,
  onChangeModeration,
}: ModerationSectionProps) => {
  const { lang, t, tError } = useI18n();
  const { settings, lists } = moderation;

  const [activeTab, setActiveTab] = useState<RuleListKey>("vi_profanity");
  const [allowInput, setAllowInput] = useState("");
  const [denyInput, setDenyInput] = useState("");
  const [testInput, setTestInput] = useState("");
  const [testBusy, setTestBusy] = useState(false);
  const [testResult, setTestResult] = useState<{
    text: string;
    verdict: ModerationVerdict | null;
  } | null>(null);
  const [testError, setTestError] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement>(null);

  const updateSettings = (patch: Partial<ModerationSettingsPayload>, immediate = false) => {
    onChangeModeration(
      (prev) => ({
        ...prev,
        settings: {
          ...prev.settings,
          ...patch,
          topic_groups: {
            ...prev.settings.topic_groups,
            ...patch.topic_groups,
          },
        },
      }),
      immediate,
    );
  };

  const profanityActionOptions = useMemo<SelectOption<ModerationAction>[]>(
    () => [
      { value: "hide", label: t("moderation.action_hide") },
      { value: "mask", label: t("moderation.action_mask") },
      { value: "flag", label: t("moderation.action_flag") },
    ],
    [t],
  );

  const sensitiveModeOptions = useMemo<SelectOption<SensitiveTopicMode>[]>(
    () => [
      { value: "strict", label: t("moderation.sensitive_strict") },
      { value: "block_insults", label: t("moderation.sensitive_block_insults") },
      { value: "off", label: t("moderation.sensitive_off") },
    ],
    [t],
  );

  const activeLines = lists[activeTab] ?? [];
  const activeText = activeLines.join("\n");

  const allowItems = useMemo(
    () =>
      (lists.allowlist_vi ?? [])
        .map((line) => line.trim())
        .filter((line) => line.length > 0 && !line.startsWith("#")),
    [lists.allowlist_vi],
  );

  const denyItems = useMemo(
    () =>
      (lists.custom ?? [])
        .map((line) => line.trim())
        .filter((line) => line.length > 0 && !line.startsWith("#")),
    [lists.custom],
  );

  const handleAddListTerm = (key: "allowlist_vi" | "custom", raw: string, clear: () => void) => {
    const terms = raw
      .split(/[\r\n,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (terms.length === 0) return;
    onChangeModeration((prev) => {
      const existing = prev.lists[key] ?? [];
      const seen = new Set(existing.map((l) => l.trim().toLowerCase()));
      const merged = [...existing];
      for (const term of terms) {
        if (!seen.has(term.toLowerCase())) {
          seen.add(term.toLowerCase());
          merged.push(term);
        }
      }
      return {
        ...prev,
        lists: {
          ...prev.lists,
          [key]: merged,
        },
      };
    }, true);
    clear();
  };

  const handleRemoveListTerm = (key: "allowlist_vi" | "custom", target: string) => {
    const lower = target.trim().toLowerCase();
    onChangeModeration((prev) => ({
      ...prev,
      lists: {
        ...prev.lists,
        [key]: (prev.lists[key] ?? []).filter((line) => line.trim().toLowerCase() !== lower),
      },
    }), true);
  };

  const handleListTextChange = (raw: string) => {
    const nextLines = raw.length === 0 ? [] : raw.split(/\r?\n/);
    onChangeModeration((prev) => ({
      ...prev,
      lists: {
        ...prev.lists,
        [activeTab]: nextLines,
      },
    }));
  };

  const handleImportFile = (file: File | null | undefined) => {
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const content = typeof reader.result === "string" ? reader.result : "";
      const incoming = content
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      if (incoming.length === 0) {
        showToast(t("moderation.import_failed"), "err");
        return;
      }
      onChangeModeration((prev) => {
        const existing = prev.lists[activeTab] ?? [];
        const existingSet = new Set(existing.map((l) => l.trim().toLowerCase()));
        const merged = [...existing];
        for (const item of incoming) {
          if (!existingSet.has(item.toLowerCase())) {
            existingSet.add(item.toLowerCase());
            merged.push(item);
          }
        }
        return {
          ...prev,
          lists: {
            ...prev.lists,
            [activeTab]: merged,
          },
        };
      }, true);
      showToast(t("moderation.import_ok", { count: incoming.length }), "ok");
    };
    reader.onerror = () => {
      showToast(t("moderation.import_failed"), "err");
    };
    reader.readAsText(file, "utf-8");
  };

  const handleExportFile = () => {
    const content = `${activeLines.join("\n")}\n`;
    const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${activeTab}.txt`;
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
    URL.revokeObjectURL(url);
  };

  const handleCopyYouTubeStudio = async (): Promise<void> => {
    const csv = buildYouTubeStudioBlockedWords(lists);
    if (!csv) {
      showToast(t("moderation.copy_yt_studio_empty"), "err");
      return;
    }
    const ok = await copyToClipboard(csv);
    if (ok) {
      showToast(t("moderation.copy_yt_studio_ok"), "ok");
    }
  };

  const handleTestSentence = async (): Promise<void> => {
    const text = testInput.trim();
    if (!text) {
      setTestError(t("moderation.test_empty"));
      setTestResult(null);
      return;
    }
    setTestBusy(true);
    setTestError(null);
    try {
      const res = await apiJson<ModerationTestResult>("/api/moderation/test", {
        method: "POST",
        body: JSON.stringify({ text }),
      });
      setTestResult({ text, verdict: res?.verdict ?? null });
    } catch (err) {
      const msg = err instanceof ApiClientError ? tError(err.payload) : t("error.unknown");
      setTestError(msg);
      setTestResult(null);
    } finally {
      setTestBusy(false);
    }
  };

  const verdictAction: ModerationAction = testResult?.verdict?.action ?? "allow";
  const verdictSpans = testResult?.verdict?.spans;
  const verdictMasked =
    testResult && verdictSpans && verdictSpans.length > 0
      ? maskTextWithSpans(testResult.text, verdictSpans)
      : null;

  return (
    <section className="card" id="moderation" aria-labelledby="h-mod">
      <h2 id="h-mod">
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
        <span>{t("moderation.title")}</span>
      </h2>
      <p className="hint">{t("moderation.hint")}</p>

      <label className="switch">
        <span>{t("moderation.enable")}</span>
        <input
          type="checkbox"
          checked={settings.enabled}
          onChange={(e) => updateSettings({ enabled: e.target.checked }, true)}
        />
      </label>

      <div className="two" style={{ marginTop: 14 }}>
        <div className="field">
          <label htmlFor="mod-profanity-action">{t("moderation.profanity_action")}</label>
          <CustomSelect
            id="mod-profanity-action"
            value={settings.profanity_action}
            options={profanityActionOptions}
            ariaLabel={t("moderation.profanity_action")}
            onChange={(next) => updateSettings({ profanity_action: next }, true)}
          />
        </div>

        <div className="field">
          <label htmlFor="mod-sensitive-mode">{t("moderation.sensitive_mode")}</label>
          <CustomSelect
            id="mod-sensitive-mode"
            value={settings.sensitive_mode}
            options={sensitiveModeOptions}
            ariaLabel={t("moderation.sensitive_mode")}
            onChange={(next) => updateSettings({ sensitive_mode: next }, true)}
          />
          <small>{t("moderation.sensitive_hint")}</small>
        </div>
      </div>

      {/* Spam Protection */}
      <div className="subpanel">
        <h3>{t("moderation.spam_title")}</h3>
        <div className="field" style={{ marginBottom: 12 }}>
          <label className="switch">
            <span>{t("moderation.hide_links")}</span>
            <input
              type="checkbox"
              checked={settings.hide_links}
              onChange={(e) => updateSettings({ hide_links: e.target.checked }, true)}
            />
          </label>
          <small>{t("moderation.hide_links_hint")}</small>
        </div>
        <div className="field" style={{ marginBottom: 0, maxWidth: 380 }}>
          <label htmlFor="mod-max-chars">
            <span>{t("moderation.max_message_chars")}</span>
            <em>{t("settings.tts.chars")}</em>
          </label>
          <input
            id="mod-max-chars"
            className="input"
            type="number"
            min={0}
            max={2000}
            inputMode="numeric"
            value={settings.max_message_chars}
            onChange={(e) => {
              const parsed = Math.max(0, Math.round(Number(e.target.value) || 0));
              updateSettings({ max_message_chars: parsed });
            }}
          />
          <small>{t("moderation.max_message_chars_hint")}</small>
        </div>
      </div>

      {/* Sensitive Topic Groups (ONLY leaders and party_state) */}
      <div className="subpanel">
        <h3>{t("moderation.topics_title")}</h3>
        <p className="subhint">{t("moderation.topics_hint")}</p>
        <div className="checks" style={{ marginBottom: 12 }}>
          <div className="field" style={{ marginBottom: 6 }}>
            <label className="switch">
              <span>{t("moderation.topic_leaders")}</span>
              <input
                type="checkbox"
                checked={settings.topic_groups.leaders}
                onChange={(e) =>
                  updateSettings(
                    {
                      topic_groups: {
                        leaders: e.target.checked,
                        party_state: settings.topic_groups.party_state,
                      },
                    },
                    true,
                  )
                }
              />
            </label>
            <small>{t("moderation.topic_leaders_desc")}</small>
          </div>
          <div className="field" style={{ marginBottom: 6 }}>
            <label className="switch">
              <span>{t("moderation.topic_party_state")}</span>
              <input
                type="checkbox"
                checked={settings.topic_groups.party_state}
                onChange={(e) =>
                  updateSettings(
                    {
                      topic_groups: {
                        leaders: settings.topic_groups.leaders,
                        party_state: e.target.checked,
                      },
                    },
                    true,
                  )
                }
              />
            </label>
            <small>{t("moderation.topic_party_state_desc")}</small>
          </div>
        </div>
        <div className="field" style={{ marginBottom: 0, maxWidth: 380 }}>
          <label htmlFor="mod-auto-block">
            <span>{t("moderation.auto_block_label")}</span>
            <em>
              {settings.auto_block_sensitive_threshold === 0
                ? t("moderation.auto_block_off")
                : String(settings.auto_block_sensitive_threshold)}
            </em>
          </label>
          <input
            id="mod-auto-block"
            className="input"
            type="number"
            min={0}
            max={20}
            inputMode="numeric"
            value={settings.auto_block_sensitive_threshold}
            onChange={(e) => {
              const parsed = Math.max(0, Math.round(Number(e.target.value) || 0));
              updateSettings({ auto_block_sensitive_threshold: parsed });
            }}
          />
          <small>{t("moderation.auto_block_hint")}</small>
        </div>
      </div>

      {/* Quick Allowlist & Denylist Config */}
      <div className="subpanel">
        <h3>{t("moderation.allow_deny_title")}</h3>
        <p className="subhint">{t("moderation.allow_deny_hint")}</p>

        <div className="field" style={{ marginBottom: 16 }}>
          <label className="switch">
            <span>{t("moderation.enable_allowlist")}</span>
            <input
              type="checkbox"
              checked={settings.enable_allowlist}
              onChange={(e) => updateSettings({ enable_allowlist: e.target.checked }, true)}
            />
          </label>
          <div className="mod-test-row">
            <input
              className="input"
              autoComplete="off"
              placeholder={t("moderation.allowlist_add_placeholder")}
              value={allowInput}
              onChange={(e) => setAllowInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  handleAddListTerm("allowlist_vi", allowInput, () => setAllowInput(""));
                }
              }}
            />
            <button
              type="button"
              className="btn"
              disabled={!allowInput.trim()}
              onClick={() => handleAddListTerm("allowlist_vi", allowInput, () => setAllowInput(""))}
            >
              {t("moderation.add_btn")}
            </button>
          </div>
          {allowItems.length > 0 ? (
            <div className="chip-list">
              {allowItems.map((term) => (
                <span key={term} className="chip" translate="no">
                  <span>{term}</span>
                  <button
                    type="button"
                    className="chip-rm"
                    aria-label={`${t("moderation.remove_term")} ${term}`}
                    onClick={() => handleRemoveListTerm("allowlist_vi", term)}
                  >
                    ×
                  </button>
                </span>
              ))}
            </div>
          ) : null}
        </div>

        <div className="field" style={{ marginBottom: 0 }}>
          <label className="switch">
            <span>{t("moderation.enable_denylist")}</span>
            <input
              type="checkbox"
              checked={settings.enable_denylist}
              onChange={(e) => updateSettings({ enable_denylist: e.target.checked }, true)}
            />
          </label>
          <div className="mod-test-row">
            <input
              className="input"
              autoComplete="off"
              placeholder={t("moderation.denylist_add_placeholder")}
              value={denyInput}
              onChange={(e) => setDenyInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  handleAddListTerm("custom", denyInput, () => setDenyInput(""));
                }
              }}
            />
            <button
              type="button"
              className="btn"
              disabled={!denyInput.trim()}
              onClick={() => handleAddListTerm("custom", denyInput, () => setDenyInput(""))}
            >
              {t("moderation.add_btn")}
            </button>
          </div>
          {denyItems.length > 0 ? (
            <div className="chip-list">
              {denyItems.map((term) => (
                <span key={term} className="chip" translate="no">
                  <span>{term}</span>
                  <button
                    type="button"
                    className="chip-rm"
                    aria-label={`${t("moderation.remove_term")} ${term}`}
                    onClick={() => handleRemoveListTerm("custom", term)}
                  >
                    ×
                  </button>
                </span>
              ))}
            </div>
          ) : (
            <small>{t("moderation.denylist_empty")}</small>
          )}
        </div>
      </div>

      {/* 5-Tab Editable Rule Lists */}
      <div className="subpanel">
        <h3>{t("moderation.lists_title")}</h3>
        <p className="subhint">{t("moderation.notice_local_only")}</p>

        <div className="checks" style={{ marginBottom: 14 }}>
          <label className="switch">
            <span>{t("moderation.list_vi")}</span>
            <input
              type="checkbox"
              checked={settings.enable_vi_profanity}
              onChange={(e) => updateSettings({ enable_vi_profanity: e.target.checked }, true)}
            />
          </label>
          <label className="switch">
            <span>{t("moderation.list_en")}</span>
            <input
              type="checkbox"
              checked={settings.enable_en_profanity}
              onChange={(e) => updateSettings({ enable_en_profanity: e.target.checked }, true)}
            />
          </label>
        </div>

        <div className="mod-tabs" role="tablist" aria-label={t("moderation.lists_title")}>
          {RULE_TABS.map((tab) => {
            const isSelected = activeTab === tab.key;
            return (
              <button
                key={tab.key}
                type="button"
                className="mod-tab"
                role="tab"
                aria-selected={isSelected}
                onClick={() => setActiveTab(tab.key)}
              >
                <span>{t(tab.labelKey)}</span>
                <span className="count">{countActiveRules(lists[tab.key])}</span>
              </button>
            );
          })}
        </div>

        <div className="mod-syntax">
          {lang === "vi" ? (
            <>
              Cú pháp: mỗi dòng một từ/cụm từ · <code>~từ</code> khớp kể cả không dấu ·{" "}
              <code>!từ</code> loại trừ · <code>/regex/</code> biểu thức chính quy ·{" "}
              <code># ghi chú</code>
            </>
          ) : (
            <>
              Syntax: one term per line · <code>~term</code> matches without diacritics ·{" "}
              <code>!term</code> exclude · <code>/regex/</code> regular expression ·{" "}
              <code># comment</code>
            </>
          )}
        </div>

        <div className="field" style={{ marginBottom: 12 }}>
          <textarea
            className="input mod-editor"
            spellCheck={false}
            placeholder={t("moderation.list_placeholder")}
            aria-label={t("moderation.lists_title")}
            value={activeText}
            onChange={(e) => handleListTextChange(e.target.value)}
          />
        </div>

        <div className="row">
          <button
            type="button"
            className="btn sm"
            onClick={() => fileInputRef.current?.click()}
          >
            {t("moderation.import_btn")}
          </button>
          <input
            ref={fileInputRef}
            type="file"
            accept=".txt,text/plain"
            hidden
            onChange={(e) => {
              handleImportFile(e.target.files?.[0]);
              e.target.value = "";
            }}
          />
          <button type="button" className="btn sm" onClick={handleExportFile}>
            {t("moderation.export_btn")}
          </button>
          <button
            type="button"
            className="btn sm primary"
            onClick={() => void handleCopyYouTubeStudio()}
          >
            {t("moderation.copy_yt_studio")}
          </button>
        </div>
      </div>

      <ModerationReview blocked={moderation} />

      {/* Test Sentence Box ("Thử câu") */}
      <div className="subpanel">
        <h3>{t("moderation.test_title")}</h3>
        {!settings.enabled ? (
          <div className="note warn" role="status" style={{ marginBottom: 12 }}>
            {t("moderation.test_disabled_notice")}
          </div>
        ) : null}
        <div className="mod-test-row">
          <input
            className="input"
            autoComplete="off"
            placeholder={t("moderation.test_placeholder")}
            value={testInput}
            onChange={(e) => {
              setTestInput(e.target.value);
              if (testError) setTestError(null);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !testBusy) {
                void handleTestSentence();
              }
            }}
          />
          <button
            type="button"
            className="btn primary"
            disabled={testBusy}
            onClick={() => void handleTestSentence()}
          >
            {t("moderation.test_btn")}
          </button>
        </div>

        {testError ? (
          <div className="note err" role="alert" style={{ marginTop: 12 }}>
            {testError}
          </div>
        ) : null}

        {testResult ? (
          <div className="verdict-box" data-action={verdictAction} aria-live="polite">
            <div className="verdict-head">
              <span className="verdict-action">
                {t("moderation.verdict_action", {
                  action: describeModerationAction(verdictAction, t),
                })}
              </span>
              <span className="verdict-reason">
                {t("moderation.verdict_reason", {
                  reason: describeModerationReason(testResult.verdict?.reason, t),
                })}
              </span>
              {typeof testResult.verdict?.score === "number" ? (
                <span className="verdict-score">
                  {t("moderation.verdict_score", {
                    score: testResult.verdict.score.toFixed(2),
                  })}
                </span>
              ) : null}
            </div>
            {verdictSpans && verdictSpans.length > 0 ? (
              <div className="verdict-spans">
                {renderHighlightedSpans(testResult.text, verdictSpans)}
              </div>
            ) : null}
            {verdictMasked && verdictAction === "mask" ? (
              <div className="verdict-spans">
                {t("moderation.verdict_masked", { text: verdictMasked })}
              </div>
            ) : null}
          </div>
        ) : null}
      </div>

      {/* ML Toxicity Model (ONNX) */}
      <div className="subpanel" style={{ marginBottom: 0 }}>
        <h3>
          <span>{t("moderation.ml_title")}</span>
          <span
            className={`badge ${mlStatus.available ? "" : "warn"}`}
            title={t("moderation.ml_status_label")}
          >
            {mlStatus.available
              ? t("moderation.ml_status_available")
              : t("moderation.ml_status_unavailable")}
          </span>
        </h3>
        <p className="subhint">{t("moderation.ml_hint")}</p>

        <div className="ml-meta">
          <div className="ml-meta-name">
            <code translate="no">
              {mlStatus.model_name || "Horizon-Labs/multilingual-toxicity-small"}
            </code>
            <small translate="no">
              {mlStatus.model_version || "ModernBERT · int8 ONNX"}
            </small>
          </div>
          <a className="ml-link" href="#data">
            {t("moderation.ml_notices_link")}
          </a>
        </div>

        {!mlStatus.available ? (
          <div className="note warn" role="status" style={{ marginBottom: 14 }}>
            <span>
              <b>{t("moderation.ml_status_unavailable")}</b>
              {mlStatus.reason ? ` — ${mlStatus.reason}` : ""}
            </span>
          </div>
        ) : null}

        <label className="switch" style={{ marginBottom: 10 }}>
          <span>{t("moderation.ml_enable")}</span>
          <input
            type="checkbox"
            checked={settings.ml_enabled}
            onChange={(e) => updateSettings({ ml_enabled: e.target.checked }, true)}
          />
        </label>

        <div className="two">
          <div className="field">
            <label htmlFor="mod-ml-flag">
              <span>{t("moderation.ml_flag_threshold")}</span>
              <em>{settings.toxicity_flag_threshold.toFixed(2)}</em>
            </label>
            <input
              id="mod-ml-flag"
              type="range"
              min={0.5}
              max={0.99}
              step={0.01}
              value={settings.toxicity_flag_threshold}
              onChange={(e) =>
                updateSettings({ toxicity_flag_threshold: Number(e.target.value) })
              }
            />
          </div>

          <div className="field">
            <label htmlFor="mod-ml-hide">
              <span>{t("moderation.ml_hide_threshold")}</span>
              <em>{settings.toxicity_hide_threshold.toFixed(2)}</em>
            </label>
            <input
              id="mod-ml-hide"
              type="range"
              min={0.5}
              max={0.99}
              step={0.01}
              value={settings.toxicity_hide_threshold}
              onChange={(e) =>
                updateSettings({ toxicity_hide_threshold: Number(e.target.value) })
              }
            />
          </div>

          <div className="field">
            <label htmlFor="mod-ml-insult">
              <span>{t("moderation.ml_insult_threshold")}</span>
              <em>{settings.sensitive_insult_toxicity_threshold.toFixed(2)}</em>
            </label>
            <input
              id="mod-ml-insult"
              type="range"
              min={0.1}
              max={0.99}
              step={0.05}
              value={settings.sensitive_insult_toxicity_threshold}
              onChange={(e) =>
                updateSettings({
                  sensitive_insult_toxicity_threshold: Number(e.target.value),
                })
              }
            />
          </div>

          <div className="field">
            <label htmlFor="mod-hold-ms">
              <span>{t("moderation.ml_hold_ms")}</span>
              <em>{settings.overlay_hold_ms} ms</em>
            </label>
            <input
              id="mod-hold-ms"
              type="range"
              min={0}
              max={1500}
              step={50}
              value={settings.overlay_hold_ms}
              onChange={(e) => updateSettings({ overlay_hold_ms: Number(e.target.value) })}
            />
            <small>{t("moderation.ml_hold_ms_hint")}</small>
          </div>
        </div>

        <div className="note" style={{ marginTop: 6 }}>
          <span>{t("moderation.notice_paid_preserved")}</span>
        </div>
      </div>
    </section>
  );
};

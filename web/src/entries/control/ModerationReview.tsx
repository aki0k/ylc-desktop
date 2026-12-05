import { useEffect, useState } from "react";
import { showToast } from "@/components/ToastHost";
import { useI18n, type I18nKey } from "@/i18n";
import { ApiClientError, apiJson } from "@/shared/api-client";
import type { BlockedUserRecord, ModerationListsPayload, ModerationLogEntry } from "@/types/api";

const REASONS: Record<string, I18nKey> = {
  manual: "moderation.review_manual",
  auto_block: "moderation.review_auto_block",
  blocked_user: "moderation.reason_blocked",
  profanity: "moderation.reason_profanity",
  sensitive: "moderation.review_sensitive",
  spam: "moderation.review_spam",
  toxicity: "moderation.reason_toxicity",
  custom: "moderation.review_custom",
};

const FILTERS = ["blocked_user", "profanity", "sensitive", "spam", "toxicity", "custom"] as const;

type BlockList = Pick<ModerationListsPayload, "blocked_users" | "blocked_user_records" | "session_blocked_users">;

function RevealChat({ text }: { text: string }) {
  const { t } = useI18n();
  const [revealed, setRevealed] = useState(false);
  return (
    <>
      <button type="button" className="btn sm" aria-expanded={revealed} onClick={() => setRevealed(!revealed)}>
        {t(revealed ? "chat.hide_again" : "chat.reveal")}
      </button>
      {revealed && <p className="mod-review-message" translate="no">{text}</p>}
    </>
  );
}

export function ModerationReview({ blocked }: { blocked: BlockList }) {
  const { lang, t, tError } = useI18n();
  const [users, setUsers] = useState(blocked);
  const [channelInput, setChannelInput] = useState("");
  const [userSearch, setUserSearch] = useState("");
  const [logSearch, setLogSearch] = useState("");
  const [reason, setReason] = useState("");
  const [log, setLog] = useState<ModerationLogEntry[]>([]);
  const [refresh, setRefresh] = useState(0);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);

  useEffect(() => setUsers(blocked), [
    blocked.blocked_users, blocked.blocked_user_records, blocked.session_blocked_users,
  ]);

  useEffect(() => {
    const abort = new AbortController();
    const params = new URLSearchParams({ limit: "100", q: logSearch.trim(), reason });
    if (!reason) params.delete("reason");
    setLoading(true);
    const timer = window.setTimeout(() => {
      void apiJson<ModerationLogEntry[]>(`/api/moderation/log?${params}`, { signal: abort.signal })
        .then((entries) => {
          if (!abort.signal.aborted) setLog(entries);
        })
        .catch((err: unknown) => {
          if (!abort.signal.aborted) showToast(err instanceof ApiClientError ? tError(err.payload) : t("error.unknown"), "err");
        })
        .finally(() => {
          if (!abort.signal.aborted) setLoading(false);
        });
    }, logSearch ? 200 : 0);
    return () => {
      window.clearTimeout(timer);
      abort.abort();
    };
  }, [logSearch, reason, refresh, t, tError]);

  const mutate = async (task: () => Promise<void>) => {
    setBusy(true);
    try {
      await task();
    } catch (err) {
      showToast(err instanceof ApiClientError ? tError(err.payload) : t("error.unknown"), "err");
    } finally {
      setBusy(false);
    }
  };

  const refreshUsers = async () => {
    setUsers(await apiJson<ModerationListsPayload>("/api/moderation/lists"));
  };

  const block = (channelId: string, entry?: ModerationLogEntry) => mutate(async () => {
    await apiJson("/api/moderation/block", {
      method: "POST",
      body: JSON.stringify({
        channel_id: channelId,
        name: entry?.author_name,
        reason: entry?.reason_kind,
        message_text: entry?.message_text,
      }),
    });
    await refreshUsers();
    if (!entry) setChannelInput("");
    showToast(t("chat.blocked_toast", { name: entry?.author_name || channelId }), "ok");
  });

  const unblock = (channelId: string, name: string) => mutate(async () => {
    await apiJson(`/api/moderation/block/${encodeURIComponent(channelId)}`, { method: "DELETE" });
    await refreshUsers();
    showToast(t("moderation.unblocked_toast", { name }), "ok");
  });

  const clearLog = () => mutate(async () => {
    await apiJson("/api/moderation/log", { method: "DELETE" });
    setLog([]);
    setRefresh((value) => value + 1);
  });

  const records = new Map<string, Partial<BlockedUserRecord>>();
  for (const channelId of users.blocked_users) records.set(channelId, {});
  for (const record of users.blocked_user_records ?? []) records.set(record.channel_id, record);
  for (const channelId of users.session_blocked_users ?? []) {
    if (!records.has(channelId)) records.set(channelId, { reason: "auto_block" });
  }

  const needle = userSearch.trim().toLocaleLowerCase();
  const visibleUsers = [...records].filter(([id, record]) =>
    [id, record.author_name, record.last_message].some((text) => text?.toLocaleLowerCase().includes(needle)),
  );
  const time = new Intl.DateTimeFormat(lang === "vi" ? "vi-VN" : "en-GB", { dateStyle: "medium", timeStyle: "short" });
  const label = (reason: string) => REASONS[reason] ? t(REASONS[reason]) : reason;

  return (
    <>
      <div className="subpanel">
        <h3>{t("moderation.blocked_users_title")}</h3>
        <form className="mod-test-row" onSubmit={(event) => {
          event.preventDefault();
          if (!busy && channelInput.trim()) void block(channelInput.trim());
        }}>
          <input className="input" autoComplete="off" spellCheck={false} placeholder="UC…"
            aria-label={t("moderation.review_channel")} value={channelInput}
            onChange={(event) => setChannelInput(event.target.value)} />
          <button type="submit" className="btn" disabled={busy || !channelInput.trim()}>{t("chat.block_user")}</button>
        </form>
        <input className="input mod-review-search" type="search" value={userSearch}
          aria-label={t("moderation.review_search_users")} placeholder={t("moderation.review_search_users")}
          onChange={(event) => setUserSearch(event.target.value)} />
        <div className="mod-review-list">
          {visibleUsers.map(([id, record]) => (
            <article className="mod-review-item" key={id}>
              <div className="mod-review-meta">
                {record.author_name && <strong translate="no">{record.author_name}</strong>}
                <code translate="no">{id}</code>
                {record.blocked_at && <time dateTime={new Date(record.blocked_at).toISOString()}>{time.format(record.blocked_at)}</time>}
                <span className="badge neutral">{label(record.reason || "manual")}</span>
              </div>
              <div className="mod-review-actions">
                <button type="button" className="btn sm" disabled={busy} onClick={() => void unblock(id, record.author_name || id)}>
                  {t("moderation.unblock_btn")}
                </button>
                {record.last_message && <RevealChat key={record.last_message} text={record.last_message} />}
              </div>
            </article>
          ))}
          {!visibleUsers.length && <p className="blocked-empty">{t(needle ? "moderation.review_no_matches" : "moderation.blocked_users_empty")}</p>}
        </div>
      </div>

      <div className="subpanel">
        <h3>{t("moderation.review_log_title")}</h3>
        <div className="mod-test-row mod-review-filters">
          <input type="search" className="input" value={logSearch}
            aria-label={t("moderation.review_search_log")} placeholder={t("moderation.review_search_log")}
            onChange={(event) => setLogSearch(event.target.value)} />
          <select className="input" value={reason} aria-label={t("moderation.review_reason")}
            onChange={(event) => setReason(event.target.value)}>
            <option value="">{t("moderation.review_all_reasons")}</option>
            {FILTERS.map((filter) => <option key={filter} value={filter}>{label(filter)}</option>)}
          </select>
        </div>
        <div className="mod-review-actions">
          <button type="button" className="btn sm" disabled={busy || loading} onClick={() => void mutate(async () => {
            await refreshUsers();
            setRefresh((value) => value + 1);
          })}>{t("moderation.review_refresh")}</button>
          <button type="button" className="btn sm" disabled={busy || loading}
            onClick={() => void clearLog()}>{t("moderation.review_clear")}</button>
        </div>
        <div className="mod-review-list" aria-busy={loading}>
          {log.map((entry) => {
            const channelId = entry.channel_id;
            const blocked = channelId !== null && records.has(channelId);
            const action = entry.action === "auto_block" ? "moderation.review_auto_block" :
              entry.action === "mask" ? "moderation.action_mask" : "moderation.action_hide";
            return (
              <article className="mod-review-item" key={entry.id}>
                <div className="mod-review-meta">
                  <strong translate="no">{entry.author_name}</strong>
                  {channelId && <code translate="no">{channelId}</code>}
                  <time dateTime={new Date(entry.created_at).toISOString()}>{time.format(entry.created_at)}</time>
                  <span className="badge neutral">{t(action)} · {label(entry.reason_kind)}</span>
                </div>
                <div className="mod-review-actions">
                  {channelId && <button type="button" className="btn sm" disabled={busy} onClick={() => void (blocked
                    ? unblock(channelId, entry.author_name || channelId) : block(channelId, entry))}>
                    {t(blocked ? "moderation.unblock_btn" : "chat.block_user")}
                  </button>}
                  <RevealChat key={entry.message_text} text={entry.message_text} />
                </div>
              </article>
            );
          })}
          {!log.length && !loading && <p className="blocked-empty">{t("moderation.review_no_matches")}</p>}
        </div>
      </div>
    </>
  );
}

import { moderationReasonKey } from "@/components/ChatBubble";
import { useI18n } from "@/i18n";
import type { ModerationReason } from "@/types/api";
import type { VisibleItem } from "@/entries/reader/timeline";

export interface ModeratedColumnProps {
  items: readonly VisibleItem[];
  blockedUsers: ReadonlySet<string> | null;
  revealedTexts: Readonly<Record<string, string>>;
  busyChannel: string | null;
  onReveal: (id: string) => void;
  onBlock: (channelId: string, name: string, id: string, reason: ModerationReason) => void;
  onUnblock: (channelId: string, name: string) => void;
  onSeek: (t: number) => void;
}

/**
 * Side column for messages the moderation pipeline hid, so a streamer can review them
 * and undo a mistaken block without leaving the reader. Newest first.
 */
export const ModeratedColumn = ({
  items,
  blockedUsers,
  revealedTexts,
  busyChannel,
  onReveal,
  onBlock,
  onUnblock,
  onSeek,
}: ModeratedColumnProps) => {
  const { lang, t } = useI18n();
  const timeFmt = new Intl.DateTimeFormat(lang === "vi" ? "vi-VN" : "en-GB", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  const newestFirst = [...items].reverse();

  return (
    <aside className="modcol" aria-label={t("reader.modcol_title")}>
      <div className="modcol-head">
        <b>{t("reader.modcol_title")}</b>
        <span className="modcol-count">{items.length}</span>
      </div>

      <div className="modcol-list">
        {newestFirst.length === 0 ? (
          <p className="modcol-empty">{t("reader.modcol_empty")}</p>
        ) : (
          newestFirst.map(({ entry }) => {
            const { event } = entry;
            if (event.kind === "super_chat" || event.kind === "super_sticker") return null;
            const verdict = "moderation" in event ? event.moderation : null;
            if (!verdict) return null;
            const channelId = event.author.channel_id ?? null;
            const blocked = channelId
              ? blockedUsers
                ? blockedUsers.has(channelId)
                : verdict.reason.kind === "blocked_user"
              : false;
            const revealed = revealedTexts[entry.id];

            return (
              <article className={`modcard${blocked ? " is-blocked" : ""}`} key={`${entry.session}-${entry.seq}`}>
                <div className="modcard-head">
                  <span className="modcard-name" translate="no">
                    {event.author.name}
                  </span>
                  <button
                    type="button"
                    className="modcard-time"
                    title={t("reader.modcol_jump")}
                    onClick={() => onSeek(entry.t)}
                  >
                    {timeFmt.format(entry.t)}
                  </button>
                </div>
                <span className="modcard-reason">{t(moderationReasonKey(verdict.reason))}</span>
                {revealed ? (
                  <p className="modcard-text" translate="no">
                    {revealed}
                  </p>
                ) : null}
                <div className="modcard-actions">
                  <button type="button" className="b-mod-btn" onClick={() => onReveal(entry.id)}>
                    {revealed ? t("chat.hide_again") : t("chat.reveal")}
                  </button>
                  {channelId && blocked ? (
                    <button
                      type="button"
                      className="b-mod-btn unblock"
                      disabled={busyChannel === channelId}
                      onClick={() => onUnblock(channelId, event.author.name)}
                    >
                      {t("moderation.unblock_btn")}
                    </button>
                  ) : null}
                  {channelId && !blocked ? (
                    <button
                      type="button"
                      className="b-mod-btn danger"
                      disabled={busyChannel === channelId}
                      onClick={() => onBlock(channelId, event.author.name, entry.id, verdict.reason)}
                    >
                      {t("chat.block_user")}
                    </button>
                  ) : null}
                </div>
              </article>
            );
          })
        )}
      </div>
    </aside>
  );
};

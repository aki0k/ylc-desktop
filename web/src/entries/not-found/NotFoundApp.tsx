import { useEffect, useMemo } from "react";
import "@/styles/fonts.css";
import "@/styles/tokens.css";
import "@/styles/app.css";
import "@/styles/scrollbar.css";
import "@/styles/bubble.css";
import "@/entries/not-found/not-found.css";
import { ChatBubble } from "@/components/ChatBubble";
import { NavBar } from "@/components/NavBar";
import { useI18n } from "@/i18n";
import type { Author, ChatMessageEvent } from "@/types/api";

const BOT_AUTHOR: Author = {
  name: "@YLC",
  channel_id: null,
  avatar: null,
  roles: ["owner"],
  member: null,
};

export const NotFoundApp = () => {
  const { t } = useI18n();

  const missingPath = useMemo(() => {
    const raw = window.location.pathname;
    return raw && raw.length > 0 ? raw : "/";
  }, []);

  useEffect(() => {
    document.title = t("not_found.page_title");
  }, [t]);

  const firstBubble = useMemo<ChatMessageEvent>(
    () => ({
      kind: "message",
      id: "not-found-1",
      author: BOT_AUTHOR,
      parts: [{ text: `${t("not_found.line1")} ` }, { emoji: "🙈" }],
    }),
    [t],
  );

  const secondBubble = useMemo<ChatMessageEvent>(
    () => ({
      kind: "message",
      id: "not-found-2",
      author: BOT_AUTHOR,
      parts: [{ text: t("not_found.line2", { path: missingPath }) }],
    }),
    [missingPath, t],
  );

  return (
    <>
      <NavBar page="404" />
      <main className="nf-wrap">
        <div className="nf-scene">
          <h1 className="nf-sr-only">{t("not_found.title")}</h1>
          <p className="nf-big" aria-hidden="true">
            404
          </p>
          <div className="nf-chat">
            <ChatBubble event={firstBubble} mode="reader" />
            <ChatBubble event={secondBubble} mode="reader" />
          </div>
          <div className="nf-actions">
            <a className="btn primary" href="/control/">
              {t("not_found.back_control")}
            </a>
            <a className="btn" href="/reader/">
              {t("not_found.open_reader")}
            </a>
            <a className="btn" href="/control/settings.html">
              {t("not_found.open_settings")}
            </a>
          </div>
        </div>
      </main>
    </>
  );
};

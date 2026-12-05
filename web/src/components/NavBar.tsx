import type { SessionSnapshot } from "@/types/api";
import { useI18n, type I18nKey } from "@/i18n";

export interface NavBarProps {
  page: "home" | "settings" | "reader" | "404";
  snapshot?: SessionSnapshot | null;
}

const statusMeta = (snapshot?: SessionSnapshot | null): { state: string; key: I18nKey } => {
  if (!snapshot) return { state: "idle", key: "status.idle" };
  if (snapshot.stopping) return { state: "stopping", key: "status.stopping" };
  switch (snapshot.state.state) {
    case "live":
      return { state: "live", key: "status.live" };
    case "connecting":
      return { state: "connecting", key: "status.connecting" };
    case "reconnecting":
      return { state: "reconnecting", key: "status.reconnecting" };
    case "ended":
      return { state: "ended", key: "status.ended" };
    case "failed":
      return { state: "failed", key: "status.failed" };
    default:
      return { state: "idle", key: "status.idle" };
  }
};

export const NavBar = ({ page, snapshot }: NavBarProps) => {
  const { lang, setLang, t } = useI18n();
  const status = statusMeta(snapshot);

  return (
    <nav className="nav" aria-label="Main navigation">
      <a className="logo" href="/control/">
        <i aria-hidden="true">Y</i>
        <span>YLC</span>
      </a>

      <a className="tab" href="/control/" aria-current={page === "home" ? "page" : undefined}>
        <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M12 2.8 1.8 11.6h3V21h5.4v-5.8h3.6V21h5.4v-9.4h3z" />
        </svg>
        <span className="lbl">{t("nav.control")}</span>
      </a>

      <a
        className="tab"
        href="/control/settings.html"
        aria-current={page === "settings" ? "page" : undefined}
      >
        <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path
            d="M19.4 13a7.5 7.5 0 0 0 0-2l2.1-1.6-2-3.5-2.5 1a7.6 7.6 0 0 0-1.7-1L15 3.3h-4l-.4 2.6a7.6 7.6 0 0 0-1.7 1l-2.5-1-2 3.5L6.6 11a7.5 7.5 0 0 0 0 2l-2.1 1.6 2 3.5 2.5-1c.5.4 1.1.7 1.7 1l.4 2.6h4l.4-2.6c.6-.3 1.2-.6 1.7-1l2.5 1 2-3.5zM13 15.5a3.5 3.5 0 1 1 0-7 3.5 3.5 0 0 1 0 7z"
            transform="translate(-1 0)"
          />
        </svg>
        <span className="lbl">{t("nav.settings")}</span>
      </a>

      <a
        className="tab"
        href="/reader/"
        aria-current={page === "reader" ? "page" : undefined}
        target={page === "reader" ? undefined : "_blank"}
        rel={page === "reader" ? undefined : "noopener"}
      >
        <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M4 4h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-5 4v-4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zm3 5v2h10V9zm0 4v2h7v-2z" />
        </svg>
        <span className="lbl">{t("nav.reader")}</span>
      </a>

      <a className="tab" href="/overlay?preview=day" target="_blank" rel="noopener">
        <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <path d="M3 4h18a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zm1 2v12h16V6zm2 7h6v3H6z" />
        </svg>
        <span className="lbl">{t("nav.overlay")}</span>
      </a>

      <span className="spacer" />

      <div className="lang" role="group" aria-label={t("nav.language")}>
        <button
          type="button"
          aria-pressed={lang === "vi"}
          onClick={() => void setLang("vi")}
        >
          VI
        </button>
        <button
          type="button"
          aria-pressed={lang === "en"}
          onClick={() => void setLang("en")}
        >
          EN
        </button>
      </div>

      <span className="status" data-state={status.state} role="status">
        {t(status.key)}
      </span>
    </nav>
  );
};

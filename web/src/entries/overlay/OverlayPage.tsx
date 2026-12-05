import { useMemo } from "react";
import { I18nProvider } from "@/i18n";
import { OverlaySettings } from "@/shared/overlay-settings";
import { OverlayApp } from "@/entries/overlay/OverlayApp";

export const OverlayPage = () => {
  const settings = useMemo(() => OverlaySettings.fromSearch(window.location.search), []);

  return (
    <I18nProvider defaultLang={settings.lang ?? undefined} syncPrefs={settings.lang === null}>
      <OverlayApp settings={settings} />
    </I18nProvider>
  );
};

export default OverlayPage;

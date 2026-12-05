import "@/styles/fonts.css";
import "@/styles/tokens.css";
import "@/styles/app.css";
import "@/styles/scrollbar.css";
import "@/styles/control.css";

import { I18nProvider } from "@/i18n";
import { SettingsApp } from "@/entries/control/SettingsApp";

export const SettingsPage = () => (
  <I18nProvider>
    <SettingsApp />
  </I18nProvider>
);

export default SettingsPage;

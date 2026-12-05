import "@/styles/fonts.css";
import "@/styles/tokens.css";
import "@/styles/app.css";
import "@/styles/scrollbar.css";
import "@/styles/control.css";

import { I18nProvider } from "@/i18n";
import { HomeApp } from "@/entries/control/HomeApp";

export const HomePage = () => (
  <I18nProvider>
    <HomeApp />
  </I18nProvider>
);

export default HomePage;

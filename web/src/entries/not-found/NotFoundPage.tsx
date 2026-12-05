import { I18nProvider } from "@/i18n";
import { NotFoundApp } from "@/entries/not-found/NotFoundApp";

export const NotFoundPage = () => (
  <I18nProvider>
    <NotFoundApp />
  </I18nProvider>
);

export default NotFoundPage;

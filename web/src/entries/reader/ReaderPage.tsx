import { ToastHost } from "@/components/ToastHost";
import { I18nProvider } from "@/i18n";
import { ReaderApp } from "@/entries/reader/ReaderApp";

export const ReaderPage = () => (
  <I18nProvider>
    <div className="reader-shell">
      <ReaderApp />
      <ToastHost />
    </div>
  </I18nProvider>
);

export default ReaderPage;

import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import viDict from "@/i18n/vi.json";
import enDict from "@/i18n/en.json";
import type { ApiErrorPayload, Lang } from "@/types/api";

export type I18nKey = keyof typeof viDict;
export type I18nParams = Record<string, string | number | boolean | null | undefined>;

const DICTS: Record<Lang, Record<I18nKey, string>> = {
  vi: viDict,
  en: enDict,
};

export const detectInitialLang = (defaultLang?: Lang): Lang => {
  const qp = new URLSearchParams(window.location.search).get("lang");
  if (qp === "vi" || qp === "en") return qp;
  if (defaultLang) return defaultLang;
  const nav = (navigator.language || "vi").toLowerCase();
  return nav.startsWith("en") ? "en" : "vi";
};

export const translate = (lang: Lang, key: I18nKey, params?: I18nParams): string => {
  const template = DICTS[lang][key] ?? DICTS.vi[key] ?? key;
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (_, name: string) => {
    const value = params[name];
    return value === undefined || value === null ? "" : String(value);
  });
};

export const translateError = (lang: Lang, err: ApiErrorPayload | null | undefined): string => {
  if (!err?.code) return translate(lang, "error.unknown");
  const candidate = `error.${err.code}` as I18nKey;
  if (candidate in DICTS[lang]) {
    return translate(lang, candidate, err.params);
  }
  return translate(lang, "error.unknown_with_code", { code: err.code });
};

export interface I18nContextValue {
  lang: Lang;
  setLang: (next: Lang, options?: { persistPrefs?: boolean }) => Promise<void>;
  t: (key: I18nKey, params?: I18nParams) => string;
  tError: (err: ApiErrorPayload | null | undefined) => string;
}

const I18nContext = createContext<I18nContextValue | null>(null);

export interface I18nProviderProps {
  children: ReactNode;
  defaultLang?: Lang;
  syncPrefs?: boolean;
}

export const I18nProvider = ({ children, defaultLang, syncPrefs = true }: I18nProviderProps) => {
  const [lang, setLangState] = useState<Lang>(() => detectInitialLang(defaultLang));

  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);

  useEffect(() => {
    try {
      window.localStorage.removeItem("ylc.lang");
    } catch {
      // Storage can be unavailable in sandboxed browser sources.
    }
  }, []);

  useEffect(() => {
    if (!syncPrefs) return;
    const qp = new URLSearchParams(window.location.search).get("lang");
    if (qp === "vi" || qp === "en") return;
    let active = true;
    fetch("/api/prefs", { headers: { Accept: "application/json" } })
      .then((res) => (res.ok ? res.json() : null))
      .then((prefs: { lang?: string } | null) => {
        if (!active || !prefs) return;
        if (prefs.lang === "vi" || prefs.lang === "en") {
          setLangState(prefs.lang);
        }
      })
      .catch(() => {
        // Standalone preview or server offline.
      });
    return () => {
      active = false;
    };
  }, [syncPrefs]);

  const setLang = useCallback(async (next: Lang, options?: { persistPrefs?: boolean }) => {
    setLangState(next);
    document.documentElement.lang = next;
    window.dispatchEvent(new CustomEvent("ylc:lang", { detail: { lang: next } }));
    if (options?.persistPrefs !== false) {
      try {
        await fetch("/api/prefs", {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ lang: next }),
        });
      } catch {
        // Ignore if control API is unavailable in static preview.
      }
    }
  }, []);

  const t = useCallback((key: I18nKey, params?: I18nParams) => translate(lang, key, params), [lang]);
  const tError = useCallback(
    (err: ApiErrorPayload | null | undefined) => translateError(lang, err),
    [lang],
  );

  const value = useMemo<I18nContextValue>(
    () => ({ lang, setLang, t, tError }),
    [lang, setLang, t, tError],
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
};

export const useI18n = (): I18nContextValue => {
  const ctx = useContext(I18nContext);
  if (!ctx) {
    throw new Error("useI18n must be used within I18nProvider");
  }
  return ctx;
};

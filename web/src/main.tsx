import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "@/App";

const boot = async (): Promise<void> => {
  // Dev-only sample data (`bun run dev`, then open a page with `?fixture`). Tree-shaken from builds.
  if (import.meta.env.DEV && new URLSearchParams(window.location.search).has("fixture")) {
    const { installReaderFixture } = await import("@/dev/reader-fixture");
    installReaderFixture();
  }

  const rootEl = document.getElementById("root");
  if (rootEl) {
    createRoot(rootEl).render(
      <StrictMode>
        <App />
      </StrictMode>,
    );
  }
};

void boot();

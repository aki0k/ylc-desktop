import { Suspense, lazy } from "react";

const HomePage = lazy(() => import("@/entries/control/HomePage"));
const SettingsPage = lazy(() => import("@/entries/control/SettingsPage"));
const OverlayPage = lazy(() => import("@/entries/overlay/OverlayPage"));
const ReaderPage = lazy(() => import("@/entries/reader/ReaderPage"));
const NotFoundPage = lazy(() => import("@/entries/not-found/NotFoundPage"));

type RouteKind = "control" | "settings" | "overlay" | "reader" | "not-found";

export const resolveRoute = (pathname: string): RouteKind => {
  const normalized = pathname.replace(/\/+$/, "") || "/";
  switch (normalized) {
    case "/":
    case "/control":
    case "/control/index.html":
      return "control";
    case "/control/settings":
    case "/control/settings.html":
      return "settings";
    case "/overlay":
    case "/overlay/index.html":
      return "overlay";
    case "/reader":
    case "/reader/index.html":
      return "reader";
    default:
      return "not-found";
  }
};

export const App = () => {
  const route = resolveRoute(window.location.pathname);

  return (
    <Suspense fallback={null}>
      {route === "control" ? (
        <HomePage />
      ) : route === "settings" ? (
        <SettingsPage />
      ) : route === "overlay" ? (
        <OverlayPage />
      ) : route === "reader" ? (
        <ReaderPage />
      ) : (
        <NotFoundPage />
      )}
    </Suspense>
  );
};

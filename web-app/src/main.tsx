import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";
import "../../design-tokens/dist/vahikosha.css";
import "./styles.css";
import { App } from "./App";
import { PublicCatalogue } from "./screens/PublicCatalogue";

// A shared catalogue link opens on its own, with no sign-in and none of the app around it.
const shared = /^\/catalogue\/([A-Za-z0-9_-]{43})\/?$/.exec(location.pathname);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {shared ? <PublicCatalogue token={shared[1]!} /> : <App />}
  </StrictMode>,
);

// Keep the app on the phone for offline work (web build only; never in development).
if (import.meta.env.PROD && "serviceWorker" in navigator && location.protocol.startsWith("http") && !("__TAURI_INTERNALS__" in window)) {
  window.addEventListener("load", () => void navigator.serviceWorker.register("/sw.js").catch(() => undefined));
}

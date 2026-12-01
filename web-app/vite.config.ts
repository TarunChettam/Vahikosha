import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// `npm run dev` serves the web app on this PC and passes API calls to a Vahikosha server
// started with `vahikosha-server online --dev` (127.0.0.1:8480). In production the server
// itself serves the built files from dist/.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    proxy: { "/api": "http://127.0.0.1:8480" },
  },
  build: { target: "es2022", sourcemap: false },
  test: { environment: "node" },
} as import("vite").UserConfig);

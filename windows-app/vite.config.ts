import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// In the desktop app all server calls go through Rust. The proxy below exists only for
// `npm run dev` in a plain browser, where the dev bridge talks to a server on this PC.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    proxy: { "/api": "http://127.0.0.1:8470" },
  },
  build: { target: "es2022", sourcemap: false },
  test: { environment: "node" },
} as import("vite").UserConfig);

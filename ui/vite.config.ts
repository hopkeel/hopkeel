import { defineConfig, type Plugin } from "vitest/config";
import react from "@vitejs/plugin-react";
// Settings › About shows the app version from the Tauri config (the one source of truth for releases).
import tauriConf from "../src-tauri/tauri.conf.json";

/** Fails the build if the dev-only visual harness (visual.html, src/visual/) reaches the bundle. */
const noVisualHarness = (): Plugin => ({
  name: "no-visual-harness",
  apply: "build",
  generateBundle(_, bundle) {
    for (const out of Object.values(bundle)) {
      const ids = out.type === "chunk" ? Object.keys(out.modules) : [];
      if (out.fileName.includes("visual") || ids.some((id) => id.includes("/src/visual/")))
        this.error(`visual harness leaked into the build: ${out.fileName}`);
    }
  },
});

export default defineConfig({
  plugins: [react(), noVisualHarness()],
  define: { APP_VERSION: JSON.stringify(tauriConf.version) },
  clearScreen: false,
  build: {
    assetsInlineLimit: 0, // CSP default-src 'self' blocks data: fonts
    rollupOptions: { input: "index.html" }, // only the app; visual.html is the dev-only harness
  },
  server: { port: 1420, strictPort: true },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    // The motion tests read these two as text (?raw); every other stylesheet stays unprocessed in tests.
    css: { include: [/src\/theme\/(motion|tokens)\.css/] },
  },
});

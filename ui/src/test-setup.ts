import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach, vi } from "vitest";

// jsdom has no Tauri window; the title bar's window buttons talk to this. WindowButtons.test overrides it.
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    minimize: async () => {},
    toggleMaximize: async () => {},
    close: async () => {},
    isMaximized: async () => false,
    onResized: async () => () => {},
  }),
}));

// Nor Tauri events: app-wide listeners (tunnel runs) mounted by the shell subscribe to nothing. PromptHost.test
// overrides it to emit.
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

afterEach(cleanup);

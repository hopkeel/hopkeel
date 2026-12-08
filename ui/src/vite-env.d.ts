/// <reference types="vite/client" />

/** The app version from src-tauri/tauri.conf.json, injected by vite.config.ts. */
declare const APP_VERSION: string;

/** CHANGELOG.md's text (vite.config.ts, changelogText). */
declare module "*/CHANGELOG.md" {
  const text: string;
  export default text;
}

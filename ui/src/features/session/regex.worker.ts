// The regex worker (Task 21 review I-1): /pattern/ rules run here, where the page can stop one that runs too long.
// It gets terminal rows already in the webview and answers with offsets only.
import { regexHits } from "./regexHits";

type Job = { id: number; source: string; flags: string; rows: string[] };
const isJob = (v: unknown): v is Job =>
  typeof v === "object" &&
  v !== null &&
  "id" in v &&
  "source" in v &&
  "flags" in v &&
  "rows" in v &&
  typeof v.id === "number" &&
  typeof v.source === "string" &&
  typeof v.flags === "string" &&
  Array.isArray(v.rows);

self.onmessage = (e: MessageEvent<unknown>) => {
  if (!isJob(e.data)) return;
  const { id, source, flags, rows } = e.data;
  try {
    self.postMessage({ id, hits: regexHits(source, flags, rows.map(String)) });
  } catch {
    self.postMessage({ id, hits: rows.map(() => []) });
  }
};

// Loaded: the runner starts timing batches from here, not from the worker's fetch and start.
self.postMessage({ ready: true });

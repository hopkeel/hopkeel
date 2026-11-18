import type { HostSummary } from "../../bindings";

export type Term = { k: "tag" | "vault" | "folder" | "connected" | "word" | "never"; v: string };
export type ViewQuery = Term[];
/** `vault` is the personal vault's name (M1 has one vault; `HostSummary` carries none). */
export type ViewCtx = { connected: Set<string>; vault?: string };

/** Space-separated terms, ANDed: `#tag`, `vault:<name>`, `folder:<path prefix>`, `is:connected`, bare words. */
export function parseViewQuery(q: string): ViewQuery {
  return q
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .map((t): Term => {
      if (t.startsWith("#")) return { k: "tag", v: t.slice(1) };
      const i = t.indexOf(":");
      if (i < 0) return { k: "word", v: t };
      const [key, v] = [t.slice(0, i), t.slice(i + 1)];
      if (key === "vault") return { k: "vault", v };
      if (key === "folder") return { k: "folder", v: v.replace(/^\/+|\/+$/g, "") };
      if (key === "is" && v === "connected") return { k: "connected", v };
      return { k: "never", v: t }; // unknown keys match nothing
    });
}

/** Case-insensitive subsequence. shortcut: no ranking; Task 14 adds the ranked fuzzy matcher. */
export const subsequence = (needle: string, hay: string) => {
  let i = 0;
  for (const c of hay.toLowerCase()) if (c === needle[i]) i++;
  return i === needle.length;
};

export function matchesView(host: HostSummary, q: ViewQuery, ctx: ViewCtx): boolean {
  return q.every(({ k, v }) => {
    switch (k) {
      case "tag":
        return host.tags.some((t) => t.toLowerCase() === v);
      case "vault":
        return (ctx.vault ?? "").toLowerCase() === v;
      case "folder":
        return (host.folder.join("/").toLowerCase() + "/").startsWith(v ? v + "/" : "");
      case "connected":
        return ctx.connected.has(host.id);
      case "word":
        return subsequence(v, host.label) || subsequence(v, host.hostname);
      case "never":
        return false;
    }
  });
}

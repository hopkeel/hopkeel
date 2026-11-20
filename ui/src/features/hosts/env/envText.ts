// .env text: pasted into a cell or the Paste .env… dialog, and Copy as .env (Task E, e1; P101).
export const NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;
export const NAME_RULE = "Letters, digits and _, not starting with a digit";

export type EnvEntry =
  | { readonly kind: "var"; readonly name: string; readonly value: string }
  | { readonly kind: "bad"; readonly line: number; readonly text: string; readonly reason: string };

const ESCAPES: Record<string, string> = { n: "\n", r: "\r", t: "\t", '"': '"', "\\": "\\" };

/** The value part of one line, or the reason it can't be read. */
function readValue(raw: string): { value: string } | { reason: string } {
  const v = raw.trim();
  const q = v[0];
  if (q !== '"' && q !== "'") return { value: v.replace(/\s+#.*$/, "") };
  let out = "";
  let i = 1;
  for (; i < v.length && v[i] !== q; i++) {
    const c = v[i] ?? "";
    if (q === '"' && c === "\\" && i + 1 < v.length) {
      const next = v[++i] ?? "";
      out += ESCAPES[next] ?? `\\${next}`;
    } else out += c;
  }
  if (i >= v.length) return { reason: "The closing quote is missing" };
  const rest = v.slice(i + 1).trim();
  return rest === "" || rest.startsWith("#") ? { value: out } : { reason: "Text after the closing quote" };
}

/** One entry per variable (a repeated name keeps its first place and its last value), and each unreadable line with
 * its 1-based line number. */
export function parseEnvText(text: string): EnvEntry[] {
  const out: EnvEntry[] = [];
  for (const [i, line] of text
    .replace(/^\uFEFF/, "")
    .split(/\r?\n/)
    .entries()) {
    const t = line.trim();
    if (t === "" || t.startsWith("#")) continue;
    const body = t.replace(/^export\s+/, "");
    const eq = body.indexOf("=");
    if (eq < 0) {
      out.push({ kind: "bad", line: i + 1, text: line, reason: "Not NAME=value" });
      continue;
    }
    const name = body.slice(0, eq).trim();
    if (!NAME_RE.test(name)) {
      out.push({ kind: "bad", line: i + 1, text: line, reason: NAME_RULE });
      continue;
    }
    const v = readValue(body.slice(eq + 1));
    if ("reason" in v) {
      out.push({ kind: "bad", line: i + 1, text: line, reason: v.reason });
      continue;
    }
    const at = out.findIndex((e) => e.kind === "var" && e.name === name);
    const e = { kind: "var", name, value: v.value } as const;
    if (at >= 0) out[at] = e;
    else out.push(e);
  }
  return out;
}

const quote = (v: string) =>
  /^\s|\s$|[\n\r"'\\]|\s#|^#/.test(v)
    ? `"${v.replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\n").replace(/\r/g, "\\r")}"`
    : v;

/** Rows as .env text for Copy as .env: plain values only; a sealed one is a comment naming it, never its value. */
export function envFileText(rows: readonly { name: string; value: string | null; sealed: boolean }[]): string {
  return rows
    .map((r) => (r.sealed ? `# ${r.name} (sealed, not copied)` : `${r.name}=${quote(r.value ?? "")}`))
    .join("\n");
}

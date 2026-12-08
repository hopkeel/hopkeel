/** One released version's notes from CHANGELOG.md. */
export type Release = { readonly version: string; readonly date: string | null; readonly notes: string };

const VERSION = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/;
const HEAD = /^## \[([^\]]+)\](?:\s+-\s+(\d{4}-\d{2}-\d{2}))?/;
/** A link reference line (`[0.1.0]: https://…`): not notes. */
const LINK_REF = /^\[[^\]]+\]:\s/;

export const isVersion = (v: string) => VERSION.test(v);

/** Semantic version order: a beta comes before its release. Unparsable versions sort first. */
export function compareVersions(a: string, b: string): number {
  const pa = VERSION.exec(a);
  const pb = VERSION.exec(b);
  if (!pa || !pb) return pa ? 1 : pb ? -1 : 0;
  for (const i of [1, 2, 3]) {
    const d = Number(pa[i]) - Number(pb[i]);
    if (d) return Math.sign(d);
  }
  const [ra, rb] = [pa[4], pb[4]];
  if (ra === rb) return 0;
  if (ra === undefined) return 1;
  if (rb === undefined) return -1;
  const xa = ra.split(".");
  const xb = rb.split(".");
  for (let i = 0; i < Math.max(xa.length, xb.length); i++) {
    const [x, y] = [xa[i], xb[i]];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    const d = /^\d+$/.test(x) && /^\d+$/.test(y) ? Number(x) - Number(y) : x.localeCompare(y);
    if (d) return Math.sign(d);
  }
  return 0;
}

/** Every released version in the changelog, newest first. The Unreleased notes are never included. */
export function parseChangelog(md: string): Release[] {
  const out: { version: string; date: string | null; lines: string[] }[] = [];
  let cur: (typeof out)[number] | null = null;
  for (const line of md.split(/\r?\n/)) {
    const m = HEAD.exec(line);
    if (m || line.startsWith("## ")) {
      cur = m?.[1] && isVersion(m[1]) ? { version: m[1], date: m[2] ?? null, lines: [] } : null;
      if (cur) out.push(cur);
    } else if (!LINK_REF.test(line)) cur?.lines.push(line);
  }
  return out
    .map((r) => ({ version: r.version, date: r.date, notes: r.lines.join("\n").trim() }))
    .sort((a, b) => compareVersions(b.version, a.version));
}

/** This version and every earlier one, newest first (Settings › About › What's new). */
export const upTo = (all: readonly Release[], current: string) =>
  all.filter((r) => compareVersions(r.version, current) <= 0);

/**
 * What the first launch after an update shows: every version after `last` up to `current`, newest first. Nothing
 * when `last` is null (a fresh install), the same version, or newer (a downgrade).
 */
export function since(all: readonly Release[], last: string | null, current: string): Release[] {
  if (last === null || compareVersions(current, last) <= 0) return [];
  return upTo(all, current).filter((r) => compareVersions(r.version, last) > 0);
}

const MONTHS = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

/** "2026-12-11" as "11 December 2026", the same everywhere. */
export function longDate(iso: string | null): string {
  const m = iso ? /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso) : null;
  const month = m ? MONTHS[Number(m[2]) - 1] : undefined;
  return m && month ? `${Number(m[3])} ${month} ${m[1]}` : "";
}

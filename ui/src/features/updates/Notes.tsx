import { Fragment } from "react";

/** One piece of release notes: a heading, a bullet or a paragraph. */
export type Block = { readonly kind: "h" | "li" | "p"; readonly text: string };

/**
 * Reads release notes (a CHANGELOG section, or the notes in the update feed, which isn't signed) as headings, bullets
 * and paragraphs. A bullet's wrapped lines join it; nested bullets become plain bullets. Nothing else is recognised.
 */
export function parseNotes(md: string): Block[] {
  const out: { kind: Block["kind"]; text: string }[] = [];
  let cur: { kind: Block["kind"]; text: string } | null = null;
  for (const raw of md.split(/\r?\n/)) {
    const line = raw.trim();
    const h = /^#{1,6}\s+(.*)$/.exec(line);
    const li = /^[-*]\s+(.*)$/.exec(line);
    if (!line) cur = null;
    else if (h) {
      out.push({ kind: "h", text: h[1] ?? "" });
      cur = null;
    } else if (li) out.push((cur = { kind: "li", text: li[1] ?? "" }));
    else if (cur) cur.text += ` ${line}`;
    else out.push((cur = { kind: "p", text: line }));
  }
  return out;
}

/** `**bold**` only; an unpaired `**` stays as typed. */
function Inline({ text }: { readonly text: string }) {
  const parts = text.split("**");
  if (parts.length % 2 === 0) parts.splice(-2, 2, parts.slice(-2).join("**"));
  // oxlint-disable-next-line react/no-array-index-key -- the parts of one fixed string, never reordered
  return <>{parts.map((p, i) => (i % 2 ? <b key={i}>{p}</b> : <Fragment key={i}>{p}</Fragment>))}</>;
}

/**
 * Release notes drawn as headings, bullets and bold. Every word is a React text node: HTML, scripts and links show as
 * the plain text they are, and nothing is ever opened.
 */
export function Notes({ md }: { readonly md: string }) {
  // Bullets in a row share one list.
  const groups: (Block | Block[])[] = [];
  for (const b of parseNotes(md)) {
    const last = groups[groups.length - 1];
    if (b.kind === "li" && Array.isArray(last)) last.push(b);
    else groups.push(b.kind === "li" ? [b] : b);
  }
  return (
    <>
      {groups.map((g, i) =>
        Array.isArray(g) ? (
          // oxlint-disable-next-line react/no-array-index-key -- blocks of fixed notes, never reordered
          <ul key={i}>
            {g.map((it, j) => (
              // oxlint-disable-next-line react/no-array-index-key -- bullets of fixed notes, never reordered
              <li key={j}>
                <Inline text={it.text} />
              </li>
            ))}
          </ul>
        ) : g.kind === "h" ? (
          // oxlint-disable-next-line react/no-array-index-key -- blocks of fixed notes, never reordered
          <h4 key={i}>{g.text}</h4>
        ) : (
          // oxlint-disable-next-line react/no-array-index-key -- blocks of fixed notes, never reordered
          <p key={i}>
            <Inline text={g.text} />
          </p>
        ),
      )}
    </>
  );
}

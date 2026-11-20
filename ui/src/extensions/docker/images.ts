/** The `images` row's output (untrusted remote text, P104): parsed fail-safe like parse.ts, junk lines skipped. */
import { remoteText } from "../../app/remoteText";
import { CID, hex, isObj, jsonLines, sizeOf, str, withTag, type Container } from "./parse";

export type Image = {
  /** The short id as the row prints it: what Copy ID copies and `image_rm` takes (it passes the CID rule). */
  readonly id: string;
  /** `repository:tag`, or null for a dangling image. */
  readonly ref: string | null;
  /** As shown: the ref, or "<none>". */
  readonly name: string;
  /** "412 MB". */
  readonly size: string;
  readonly bytes: number;
  /** "4 days ago". */
  readonly created: string;
  /** The daemon's own count of containers using it, when it prints one (newer Docker); else null. */
  readonly containers: number | null;
};

const NONE = "<none>";
/** "412MB" → "412 MB", as the board; anything else as printed. */
const spaced = (s: string) => s.replace(/^([\d.]+)\s*([kKMGT]?i?B)$/, "$1 $2");

/** `image ls --format '{{json .}}'`: one image per line (podman's `Id` with `sha256:` too). */
export function parseImages(out: string): Image[] {
  return jsonLines(out).flatMap((v) => {
    if (!isObj(v)) return [];
    const id = hex(str(v.ID ?? v.Id));
    if (!CID.test(id)) return [];
    const repo = str(v.Repository);
    const ref = repo && repo !== NONE ? `${repo}:${str(v.Tag) || NONE}` : null;
    const n = str(v.Containers);
    const size = str(v.Size);
    return [
      {
        id,
        ref,
        name: remoteText(ref ?? NONE),
        size: remoteText(spaced(size)),
        bytes: sizeOf(size),
        created: remoteText(str(v.CreatedSince) || str(v.CreatedAt)),
        containers: /^\d+$/.test(n) ? Number(n) : null,
      },
    ];
  });
}

/** Whether a container's image reference (`ps`' Image: a tag, implied `:latest`, or an id) names image `i`.
 * shortcut: a tag moved to a newer image since the container was made still matches the new one by name; the
 * daemon refuses that remove anyway (no `-f`). */
const names = (i: Image, r: string) => {
  if (i.ref && (r === i.ref || withTag(r) === i.ref)) return true;
  const h = hex(r);
  return /^[0-9a-f]{12,64}$/.test(h) && (h.startsWith(i.id) || i.id.startsWith(h));
};

/** The names of the containers using image `i`. */
export const usersOf = (i: Image, cs: readonly Container[]): string[] =>
  cs.filter((c) => names(i, c.image)).map((c) => c.name);

/** How many containers use `i`: the matched ones, or the daemon's count when that is higher. */
export const usedBy = (i: Image, cs: readonly Container[]) => Math.max(usersOf(i, cs).length, i.containers ?? 0);

/** What `image prune -a -f` removes: images no container uses. */
export const unusedOf = (is: readonly Image[], cs: readonly Container[]) => is.filter((i) => usedBy(i, cs) === 0);

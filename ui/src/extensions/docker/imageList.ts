/** The `images` row's output (untrusted remote text, P104): parsed fail-safe like parse.ts, junk lines skipped. */
import { remoteText } from "../../app/remoteText";
import { CID, hex, isObj, jsonLines, sizeOf, str, withTag, type Container } from "./parse";

export type Image = {
  /** The short id as the row prints it: what Copy ID copies, and what `image_rm` takes for an untagged image. */
  readonly id: string;
  /** The repository, or null for a dangling image. */
  readonly repo: string | null;
  /** The tag, or null (dangling, or digest-only). */
  readonly tag: string | null;
  /** `repository:tag`, or null without a tag: what `image_rm` takes for a tagged row (P117). */
  readonly ref: string | null;
  /** `sha256:…` from `--digests`, or null. */
  readonly digest: string | null;
  /** As shown (remoteText): the ref, the repository alone (digest-only), or "<none>". */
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
const some = (s: string) => (s && s !== NONE ? s : null);

/** `image ls --digests --format '{{json .}}'`: one row per tag (podman's `Id` with `sha256:` too). */
export function parseImages(out: string): Image[] {
  return jsonLines(out).flatMap((v) => {
    if (!isObj(v)) return [];
    const id = hex(str(v.ID ?? v.Id));
    if (!CID.test(id)) return [];
    const repo = some(str(v.Repository));
    const tag = repo ? some(str(v.Tag)) : null;
    const ref = repo && tag ? `${repo}:${tag}` : null;
    const n = str(v.Containers);
    const size = str(v.Size);
    return [
      {
        id,
        repo,
        tag,
        ref,
        digest: some(str(v.Digest)),
        name: remoteText(ref ?? repo ?? NONE),
        size: remoteText(spaced(size)),
        bytes: sizeOf(size),
        created: remoteText(str(v.CreatedSince) || str(v.CreatedAt)),
        containers: /^\d+$/.test(n) ? Number(n) : null,
      },
    ];
  });
}

/** Whether a container's image reference (`ps`' Image: a tag, implied `:latest`, `repo@digest`, or an id) names
 * row `i`. shortcut: a tag moved to a newer image since the container was made still matches the new one by name;
 * the daemon refuses that remove anyway (no `-f`). Docker 29 prints a digest-started container as the bare
 * repository; its own Containers count covers that case. */
const names = (i: Image, r: string) => {
  if (i.ref && (r === i.ref || withTag(r) === i.ref)) return true;
  if (i.repo && i.digest && r === `${i.repo}@${i.digest}`) return true;
  const h = hex(r);
  return /^[0-9a-f]{12,64}$/.test(h) && (h.startsWith(i.id) || i.id.startsWith(h));
};

/** Every row of `i`'s image (one per tag), `i` included. */
const rowsOf = (i: Image, all: readonly Image[]) => all.filter((x) => x.id === i.id);

/** The names of the containers using `i`'s image, by whichever of its tags, digests or id they name it. */
export const usersOf = (i: Image, all: readonly Image[], cs: readonly Container[]): string[] => {
  const rows = rowsOf(i, all);
  return cs.filter((c) => rows.some((r) => names(r, c.image))).map((c) => c.name);
};

/** How many containers use `i`'s image: the matched ones, or the daemon's count when that is higher. */
export const usedBy = (i: Image, all: readonly Image[], cs: readonly Container[]) =>
  Math.max(usersOf(i, all, cs).length, ...rowsOf(i, all).map((r) => r.containers ?? 0));

/** The other tags of `i`'s image: while any remains, removing `i`'s tag leaves the image (P117). */
export const otherTags = (i: Image, all: readonly Image[]) => rowsOf(i, all).filter((x) => x !== i && x.ref);

/** What `image prune -a -f` removes: each image no container uses, once (its first row). */
export const unusedOf = (all: readonly Image[], cs: readonly Container[]) =>
  all.filter((i, n) => all.findIndex((x) => x.id === i.id) === n && usedBy(i, all, cs) === 0);

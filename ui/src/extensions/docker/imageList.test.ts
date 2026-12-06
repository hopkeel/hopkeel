import { expect, it } from "vitest";
import images from "./fixtures/images.txt?raw";
import ps from "./fixtures/ps.txt?raw";
import { otherTags, parseImages, unusedOf, usedBy, usersOf, type Image } from "./imageList";
import { parsePs, type Container } from "./parse";

const D2 = "sha256:9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f1e0d9c8b7a6f5e4d3c2b1a0f9e8d";

it("images: repository:tag, short id, size and created; dangling and digest-only rows; junk and bad ids skipped", () => {
  const is = parseImages(images);
  expect(is.map((i) => [i.name, i.tag, i.id, i.size, i.created, i.containers])).toEqual([
    ["ghcr.io/acme/api:1.42.0", "1.42.0", "77aa0c4e1b23", "412 MB", "4 days ago", 2],
    ["ghcr.io/acme/api:1.41.2", "1.41.2", "3c1f8e0a7b92", "398 MB", "2 weeks ago", 0],
    ["ghcr.io/acme/api:stable", "stable", "3c1f8e0a7b92", "398 MB", "2 weeks ago", 0],
    ["<none>", null, "7d1e0f3a9b2c", "612 MB", "3 weeks ago", null],
    ["redis:7.4-alpine", "7.4-alpine", "9f0e1d2c3b4a", "41.2 MB", "3 weeks ago", null],
    ["containrrr/watchtower:latest", "latest", "5a6b7c8d9e0f", "15.6 MB", "2 years ago", null],
    // Digest-only: its repository, and no tag (shown with a dim <none>).
    ["quay.io/acme/job", null, "1b2c3d4e5f60", "88 MB", "2 months ago", null],
  ]);
  expect(is[3]?.ref).toBeNull();
  expect(is[6]?.ref).toBeNull();
  expect(is[4]?.digest).toBe(D2);
  expect(is[1]?.bytes).toBe(398e6);
  expect(parseImages("")).toEqual([]);
});

it("images: podman's shape (Id with sha256:) reads too", () => {
  const [i] = parseImages(
    '{"Id":"sha256:3c1f8e0a7b92aa","Repository":"quay.io/x/y","Tag":"1","Size":"10 MB","CreatedSince":"1 day ago"}',
  );
  expect(i).toMatchObject({ id: "3c1f8e0a7b92aa", name: "quay.io/x/y:1", size: "10 MB" });
});

const c = (name: string, image: string): Container => ({ ...parsePs(ps)[0]!, name, image });
/** An image list from (ref, id) pairs, the daemon's count "N/A" throughout. */
const list = (rows: [string, string][]): Image[] =>
  parseImages(
    rows
      .map(([r, id]) => {
        const [repo, tag] = r.split(":");
        return JSON.stringify({ ID: id, Repository: repo, Tag: tag, Containers: "N/A", Size: "1MB" });
      })
      .join("\n"),
  );

it("used by counts per image id: a:1 in use makes a:latest (same id) in use too", () => {
  const is = list([
    ["a:1", "aaaaaaaaaaaa"],
    ["a:latest", "aaaaaaaaaaaa"],
    ["b:1", "bbbbbbbbbbbb"],
  ]);
  const cs = [c("web", "a:1")];
  expect(usersOf(is[1]!, is, cs)).toEqual(["web"]);
  expect(usedBy(is[1]!, is, cs)).toBe(1);
  expect(usedBy(is[2]!, is, cs)).toBe(0);
  expect(otherTags(is[0]!, is).map((i) => i.name)).toEqual(["a:latest"]);
});

it("used by: by tag (implied :latest too), by id prefix, and by repo@digest for a digest-started container", () => {
  const is = parseImages(images);
  const cs = [
    c("api", "ghcr.io/acme/api:1.42.0"),
    c("migrate", "77aa0c4e1b23"),
    c("watch", "containrrr/watchtower"),
    c("cache", `redis@${D2}`),
    c("other", "ghcr.io/acme/api:1.42"),
  ];
  expect(usersOf(is[0]!, is, cs)).toEqual(["api", "migrate"]);
  expect(usersOf(is[5]!, is, cs)).toEqual(["watch"]);
  expect(usersOf(is[4]!, is, cs)).toEqual(["cache"]);
  expect(usersOf(is[1]!, is, cs)).toEqual([]);
});

it("Containers N/A everywhere: only the matched containers count", () => {
  const is = list([
    ["x:1", "cccccccccccc"],
    ["y:1", "dddddddddddd"],
  ]);
  expect(is.every((i) => i.containers === null)).toBe(true);
  expect(usedBy(is[0]!, is, [c("x", "x:1")])).toBe(1);
  expect(unusedOf(is, [c("x", "x:1")]).map((i) => i.name)).toEqual(["y:1"]);
});

it("unused: one entry per image id, only images no container uses", () => {
  const is = parseImages(images);
  const cs = [c("api", "ghcr.io/acme/api:1.42.0"), c("redis", "redis:7.4-alpine")];
  expect(unusedOf(is, cs).map((i) => i.id)).toEqual(["3c1f8e0a7b92", "7d1e0f3a9b2c", "5a6b7c8d9e0f", "1b2c3d4e5f60"]);
});

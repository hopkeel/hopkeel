import { expect, it } from "vitest";
import images from "./fixtures/images.txt?raw";
import ps from "./fixtures/ps.txt?raw";
import { parseImages, unusedOf, usersOf } from "./images";
import { parsePs, type Container } from "./parse";

it("images: repository:tag, short id, size and created; dangling shown as <none>; junk and bad ids skipped", () => {
  const is = parseImages(images);
  expect(is.map((i) => [i.name, i.id, i.size, i.created, i.containers])).toEqual([
    ["ghcr.io/acme/api:1.42.0", "77aa0c4e1b23", "412 MB", "4 days ago", 2],
    ["ghcr.io/acme/api:1.41.2", "3c1f8e0a7b92", "398 MB", "2 weeks ago", 0],
    ["<none>", "7d1e0f3a9b2c", "612 MB", "3 weeks ago", null],
    ["redis:7.4-alpine", "9f0e1d2c3b4a", "41.2 MB", "3 weeks ago", null],
    ["containrrr/watchtower:latest", "5a6b7c8d9e0f", "15.6 MB", "2 years ago", null],
  ]);
  expect(is[2]?.ref).toBeNull();
  expect(is[1]?.bytes).toBe(398e6);
  expect(parseImages("")).toEqual([]);
});

it("images: podman's shape (Id with sha256:, Names) reads too", () => {
  const [i] = parseImages(
    '{"Id":"sha256:3c1f8e0a7b92aa","Repository":"quay.io/x/y","Tag":"1","Size":"10 MB","CreatedSince":"1 day ago"}',
  );
  expect(i).toMatchObject({ id: "3c1f8e0a7b92aa", name: "quay.io/x/y:1", size: "10 MB" });
});

const c = (name: string, image: string): Container => ({ ...parsePs(ps)[0]!, name, image });

it("used by: containers naming the image by tag (implied :latest too) or by id prefix", () => {
  const is = parseImages(images);
  const cs = [
    c("api", "ghcr.io/acme/api:1.42.0"),
    c("migrate", "77aa0c4e1b23"),
    c("watch", "containrrr/watchtower"),
    c("other", "ghcr.io/acme/api:1.42"),
  ];
  expect(usersOf(is[0]!, cs)).toEqual(["api", "migrate"]);
  expect(usersOf(is[4]!, cs)).toEqual(["watch"]);
  expect(usersOf(is[1]!, cs)).toEqual([]);
});

it("unused: no container matched and the daemon's own count (when it gives one) is 0", () => {
  const is = parseImages(images);
  const cs = [c("api", "ghcr.io/acme/api:1.42.0"), c("redis", "redis:7.4-alpine")];
  expect(unusedOf(is, cs).map((i) => i.name)).toEqual([
    "ghcr.io/acme/api:1.41.2",
    "<none>",
    "containrrr/watchtower:latest",
  ]);
});

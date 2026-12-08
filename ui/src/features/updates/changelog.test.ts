import { expect, it } from "vitest";
import CHANGELOG from "../../../../CHANGELOG.md";
import { compareVersions, longDate, parseChangelog, since, upTo } from "./changelog";
import { launchView } from "./whatsNewState";

const MD = `# Changelog

## [Unreleased]

### Added

- **Not out yet.**

## [0.2.0] - 2026-12-11

### Added

- **Reset.** Sets Hopkeel aside.

## [0.2.0-beta.1] - 2026-12-09

- **Beta.**

## [0.1.3] - 2026-12-07

### Fixed

- **Three.**

## [0.1.2] - 2026-12-07

- **Two.**

## [0.1.1] - 2026-12-06

- **One.**

[0.1.1]: https://example.com/v0.1.1
`;
const ALL = parseChangelog(MD);
const versions = (r: readonly { version: string }[]) => r.map((x) => x.version);

it("versions_order_numerically_with_a_beta_before_its_release", () => {
  expect(compareVersions("0.10.0", "0.9.9")).toBe(1);
  expect(compareVersions("0.2.0-beta.1", "0.2.0")).toBe(-1);
  expect(compareVersions("0.2.0-beta.10", "0.2.0-beta.2")).toBe(1);
  expect(compareVersions("0.2.0", "0.2.0")).toBe(0);
});

it("the_changelog_never_includes_unreleased_or_link_lines", () => {
  expect(versions(ALL)).toEqual(["0.2.0", "0.2.0-beta.1", "0.1.3", "0.1.2", "0.1.1"]);
  expect(ALL.find((r) => r.version === "0.1.1")?.notes).toBe("- **One.**");
  expect(MD).toContain("Not out yet");
  expect(ALL.some((r) => r.notes.includes("Not out yet"))).toBe(false);
  expect(ALL[0]?.date).toBe("2026-12-11");
  expect(longDate("2026-12-11")).toBe("11 December 2026");
});

it("the_built_in_changelog_has_released_versions", () => {
  expect(versions(parseChangelog(CHANGELOG))).toContain("0.1.3");
});

it("an_update_shows_every_version_since_the_last_run_newest_first", () => {
  expect(versions(since(ALL, "0.1.3", "0.2.0"))).toEqual(["0.2.0", "0.2.0-beta.1"]);
  // 0.1.2 and 0.1.3 were skipped on this computer: their notes are shown too.
  expect(versions(since(ALL, "0.1.1", "0.2.0"))).toEqual(["0.2.0", "0.2.0-beta.1", "0.1.3", "0.1.2"]);
  // From a beta to its release: only the release.
  expect(versions(since(ALL, "0.2.0-beta.1", "0.2.0"))).toEqual(["0.2.0"]);
});

it("the_same_version_or_a_downgrade_shows_nothing", () => {
  expect(since(ALL, "0.2.0", "0.2.0")).toEqual([]);
  expect(since(ALL, "0.2.0", "0.1.3")).toEqual([]);
  expect(launchView(MD, "0.2.0", "0.1.3", false)).toBeNull();
});

it("a_fresh_install_shows_nothing", () => {
  expect(launchView(MD, null, "0.2.0", true)).toBeNull();
});

it("an_install_from_before_the_record_shows_this_version_only", () => {
  const v = launchView(MD, null, "0.2.0", false);
  expect(v?.mode === "launch" && v.since).toBeNull();
  expect(versions(v?.releases ?? [])).toEqual(["0.2.0"]);
});

it("after_an_update_the_launch_view_names_the_version_last_run", () => {
  const v = launchView(MD, "0.1.2", "0.2.0", false);
  expect(v).toMatchObject({ mode: "launch", since: "0.1.2" });
  expect(versions(v?.releases ?? [])).toEqual(["0.2.0", "0.2.0-beta.1", "0.1.3"]);
});

it("about_shows_this_version_and_every_earlier_one", () => {
  expect(versions(upTo(ALL, "0.1.3"))).toEqual(["0.1.3", "0.1.2", "0.1.1"]);
});

// F12 (owner): the server the vaults sync with has one name, "repository", and its URL is the "repository address".
// This keeps the old names out of the app's source (comments, tests and palette keywords may still use them).
import { expect, it } from "vitest";

const SOURCES = import.meta.glob<string>(
  ["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!../visual/**", "!../test/**"],
  {
    query: "?raw",
    import: "default",
    eager: true,
  },
);
// The sync sense only: the remote desktop, remote ports and remote paths are other things and keep their words.
const OLD =
  /sync address|sync server|add a remote|remove remote|remote url|git remote|has no remote|remote's history|reach the remote|your remote\b(?! desktop)|sign in to the remote/i;

it("no_visible_text_names_the_repository_by_an_old_name", () => {
  const hits = Object.entries(SOURCES).flatMap(([file, text]) =>
    text
      .split("\n")
      .map((line, i) => ({ line: line.trim(), at: `${file}:${i + 1}` }))
      .filter(({ line }) => !/^(\/\/|\*|\/\*)/.test(line) && !line.includes("keywords:") && OLD.test(line))
      .map(({ at, line }) => `${at}: ${line}`),
  );
  expect(Object.keys(SOURCES).length).toBeGreaterThan(100);
  expect(hits).toEqual([]);
});

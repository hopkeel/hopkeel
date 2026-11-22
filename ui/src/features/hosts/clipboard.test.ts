import { expect, it } from "vitest";
import { copiedText, pasteRefusal, pasteShown, type Clip } from "./clipboard";

const cut = (folders: string[][], hosts: string[] = []): Clip => ({ mode: "cut", hosts, folders, vault: "p" });

it("Paste is hidden on the cut item, inside a marked folder and its hosts, and when nothing is marked", () => {
  const c = cut([["prod"]], []);
  expect(pasteShown(null, { folder: [] })).toBe(false);
  expect(pasteShown(c, { folder: ["prod"] })).toBe(false);
  expect(pasteShown(c, { folder: ["prod", "db"] })).toBe(false);
  expect(pasteShown(c, { folder: ["prod", "db"], host: "h9" })).toBe(false);
  expect(pasteShown(c, { folder: ["production"] })).toBe(true);
  expect(pasteShown(c, { folder: [] })).toBe(true);
  expect(pasteShown(cut([], ["h1"]), { folder: ["prod"], host: "h1" })).toBe(false);
  expect(pasteShown({ mode: "copy", hosts: ["h1"], folders: [], vault: "p" }, { folder: ["prod"], host: "h1" })).toBe(
    true,
  );
});

it("refusals: into itself or below it; a cut folder onto a same-named one, the top level by the vault's name", () => {
  const folders = ["prod/databases/x", "staging/databases", "databases"];
  expect(pasteRefusal(cut([["prod"]]), ["prod", "databases"], folders, "personal")).toBe(
    "Can't paste prod into prod/databases — that's inside it.",
  );
  expect(pasteRefusal(cut([["prod", "databases"]]), ["staging"], folders, "personal")).toBe(
    "staging already has a folder named databases.",
  );
  expect(pasteRefusal(cut([["prod", "databases"]]), [], folders, "personal")).toBe(
    "personal already has a folder named databases.",
  );
  // Its own parent is a no-op, not a clash; a copy takes a " (copy)" name instead.
  expect(pasteRefusal(cut([["staging", "databases"]]), ["staging"], folders, "personal")).toBeNull();
  expect(
    pasteRefusal({ mode: "copy", hosts: [], folders: [["prod", "databases"]], vault: "p" }, ["staging"], folders, "p"),
  ).toBeNull();
});

it("the copied status counts folders and hosts", () => {
  expect(copiedText({ mode: "copy", hosts: [], folders: [["a"]], vault: "p" })).toBe("1 folder copied");
  expect(copiedText({ mode: "copy", hosts: ["a", "b", "c"], folders: [], vault: "p" })).toBe("3 hosts copied");
  expect(copiedText(cut([["a"]]))).toBe("");
});

it("a cut folder's name clash ignores case (one folder on a case-insensitive file system)", () => {
  expect(pasteRefusal(cut([["prod", "db"]]), ["staging"], ["staging/DB/x"], "personal")).toBe(
    "staging already has a folder named db.",
  );
});

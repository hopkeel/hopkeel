import { expect, it } from "vitest";
import { fuzzy } from "./fuzzy";

it("fuzzy ranks word-start matches above mid-word", () => {
  expect(fuzzy("db", "prod/db-1")!).toBeGreaterThan(fuzzy("db", "hdbx")!);
});
it("fuzzy returns null for non-subsequence", () => {
  expect(fuzzy("zz", "prod/db-1")).toBeNull();
  expect(fuzzy("bd", "db")).toBeNull();
});
it("fuzzy breaks ties by shorter text", () => {
  expect(fuzzy("db", "db")!).toBeGreaterThan(fuzzy("db", "db-long-name")!);
});

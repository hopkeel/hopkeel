import { beforeEach, expect, it } from "vitest";
import {
  HIGHLIGHTS_KEY,
  SLOW_NOTE,
  addRule,
  compileRule,
  readRules,
  removeRule,
  setRuleOn,
  useHighlights,
  wordHits,
} from "./highlight";
import { regexHits } from "./regexHits";

beforeEach(() => {
  localStorage.clear();
  useHighlights.setState({ rules: [] });
});
const ids = () => useHighlights.getState().rules.map((r) => r.id);

it("highlight_rule_applies_and_bad_regex_refused", () => {
  // A word matches whole words, any case (owner 2026-11-22), on the main thread; a /pattern/ is a regex (a worker).
  expect(wordHits("error", "x ERROR y Error error errors terror error_x")).toEqual([
    [2, 5],
    [10, 5],
    [16, 5],
  ]);
  // Dots are literal; a word that starts or ends with punctuation matches next to anything.
  expect(wordHits("a.b", "axb a.b")).toEqual([[4, 3]]);
  expect(wordHits("[ERR]", "x[err]y")).toEqual([[1, 5]]);
  // Unicode letters count as word characters, and offsets are string offsets as the cell map expects.
  expect(wordHits("loss", "日本 Loss lossé élloss loss")).toEqual([
    [3, 4],
    [21, 4],
  ]);
  const re = compileRule("/rank \\d+/");
  expect(re).toEqual({ ok: true, rule: { kind: "re", source: "rank \\d+", flags: "" } });
  expect(regexHits("rank \\d+", "", ["WARN rank 3: timeout", "none"])).toEqual([[[5, 6]], []]);
  // An empty match moves the scan on instead of ending it (/foo|\b/ still finds foo).
  expect(regexHits("foo|\\b", "", ["a foo"])).toEqual([[[2, 3]]]);

  // Refused with a reason: invalid, nested repeats, alternation in a repeat, stacked repeats, empty-matching, empty.
  for (const bad of [
    "/(/",
    "/(a+)+$/",
    "/(\\w+\\s?)*/",
    "/(a|aa)+$/",
    "/(x|y)*z/",
    "/\\s*\\s*\\s*\\s*\\s*x/",
    "/.*.*=/",
    "/(a{2})+/",
    "/a*/",
    "",
    "  ",
  ]) {
    const r = compileRule(bad);
    expect(r.ok, bad).toBe(false);
    if (!r.ok) expect(r.reason).toMatch(/\S/);
  }
  // Repeats over different characters side by side are fine.
  expect(compileRule("/\\d+\\s+ms/").ok).toBe(true);
  expect(addRule("/(a|aa)+$/", "red")).toMatch(/too long/);
  expect(useHighlights.getState().rules).toEqual([]);

  // A good rule is kept on this device with a stable id; the same pattern twice is refused.
  expect(addRule("WARN", "amber")).toBeNull();
  expect(addRule(" WARN ", "red")).toBe("This one is already in the list.");
  const [id] = ids();
  expect(id).toMatch(/\S/);
  expect(readRules()).toEqual([{ id, pattern: "WARN", colour: "amber", enabled: true }]);
  expect(JSON.parse(localStorage.getItem(HIGHLIGHTS_KEY) ?? "[]")).toHaveLength(1);
  // Rules saved before ids get one, and duplicates are dropped as they load.
  localStorage.setItem(
    HIGHLIGHTS_KEY,
    JSON.stringify([
      { pattern: "ERROR", colour: "red", enabled: true },
      { pattern: "ERROR", colour: "teal", enabled: true },
    ]),
  );
  const loaded = readRules();
  expect(loaded).toHaveLength(1);
  expect(loaded[0]?.id).toMatch(/\S/);
});

it("slow_rule_turned_off_with_reason", () => {
  addRule("/rank \\d+/", "violet");
  addRule("loss", "teal");
  const [slow, word] = ids();
  if (!slow || !word) throw new Error("rules");
  useHighlights.getState().turnOffSlow(slow);
  // Words are never timed out.
  useHighlights.getState().turnOffSlow(word);
  const [a, b] = useHighlights.getState().rules;
  expect(a).toMatchObject({ enabled: false, off: "slow" });
  expect(SLOW_NOTE).toBe("Turned off: this pattern took too long on one line.");
  expect(b?.enabled).toBe(true);
  // Turning it back on clears the reason; ids stay as they were.
  setRuleOn(slow, true);
  expect(useHighlights.getState().rules[0]).toEqual({
    id: slow,
    pattern: "/rank \\d+/",
    colour: "violet",
    enabled: true,
  });
  removeRule(slow);
  expect(ids()).toEqual([word]);
});

it("without lookbehind support the same whole-word, any-case matches come from a neighbour check", () => {
  const cases = [
    ["error", "x ERROR y Error error errors terror error_x"],
    ["a.b", "axb a.b"],
    ["[ERR]", "x[err]y"],
    ["loss", "日本 Loss lossé élloss loss"],
    ["日本", "日本 日本語 x日本"],
    ["𝒜b", "𝒜b x𝒜b 𝒜bc 𝒜b"],
  ] as const;
  for (const [word, text] of cases) expect(wordHits(word, text, false), word).toEqual(wordHits(word, text, true));
  expect(wordHits("error", "x ERROR errors", false)).toEqual([[2, 5]]);
});

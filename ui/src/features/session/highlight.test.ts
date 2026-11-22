import { beforeEach, expect, it, vi } from "vitest";
import {
  HIGHLIGHTS_KEY,
  SLOW_NOTE,
  addRule,
  compileRule,
  readRules,
  scanLine,
  setRuleOn,
  useHighlights,
} from "./highlight";

beforeEach(() => {
  localStorage.clear();
  useHighlights.setState({ rules: [] });
});

it("highlight_rule_applies_and_bad_regex_refused", () => {
  // A word matches literally (its dots are not wildcards); a /pattern/ is a regex.
  const word = compileRule("ERROR");
  const dots = compileRule("a.b");
  const re = compileRule("/rank \\d+/");
  if (!word.ok || !dots.ok || !re.ok) throw new Error("should compile");
  expect(scanLine([word.re], "x ERROR y ERROR")).toEqual([
    [0, 2, 5],
    [0, 10, 5],
  ]);
  expect(scanLine([dots.re], "axb a.b")).toEqual([[0, 4, 3]]);
  expect(scanLine([re.re], "WARN rank 3: timeout")).toEqual([[0, 5, 6]]);

  // Invalid, catastrophic (nested repeats) and empty-matching patterns are refused with a reason.
  for (const bad of ["/(/", "/(a+)+$/", "/(\\w+\\s?)*/", "/a*/", "", "  "]) {
    const r = compileRule(bad);
    expect(r.ok, bad).toBe(false);
    if (!r.ok) expect(r.reason).toMatch(/\S/);
  }
  expect(addRule("/(a+)+/", "red")).toMatch(/too long/);
  expect(useHighlights.getState().rules).toEqual([]);

  // A good rule is kept on this device.
  expect(addRule("WARN", "amber")).toBeNull();
  expect(readRules()).toEqual([{ pattern: "WARN", colour: "amber", enabled: true }]);
  expect(JSON.parse(localStorage.getItem(HIGHLIGHTS_KEY) ?? "[]")).toHaveLength(1);
});

it("slow_rule_turned_off_with_reason", () => {
  addRule("/rank \\d+/", "violet");
  addRule("loss", "teal");
  const now = vi.spyOn(performance, "now");
  // The first rule takes 3 ms on this line: over the 2 ms budget.
  now.mockReturnValueOnce(0).mockReturnValueOnce(3).mockReturnValueOnce(10).mockReturnValueOnce(10.5);
  const rules = useHighlights.getState().rules;
  const compiled = rules.map((r) => compileRule(r.pattern)).map((c) => (c.ok ? c.re : null));
  const hits = scanLine(compiled, "rank 3 loss 1.9", (i) => useHighlights.getState().turnOffSlow(i));
  now.mockRestore();
  expect(hits.some(([i]) => i === 0)).toBe(false);
  const [slow, fast] = useHighlights.getState().rules;
  expect(slow).toMatchObject({ enabled: false, off: "slow" });
  expect(SLOW_NOTE).toBe("Turned off: this pattern took too long on one line.");
  expect(fast?.enabled).toBe(true);
  // Turning it back on clears the reason.
  setRuleOn(0, true);
  expect(useHighlights.getState().rules[0]).toEqual({ pattern: "/rank \\d+/", colour: "violet", enabled: true });
});

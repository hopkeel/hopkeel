import { beforeEach, expect, it } from "vitest";
import { SETTINGS_KEY, readSettings, setSetting } from "../../state/tabs";
import { PERSONAL_COLOUR, TEAM_COLOURS, assignColours, shortName } from "./colours";

beforeEach(() => localStorage.clear());

const v = (id: string, role: "owner" | "member" = "member") => ({ id, role });

it("gives Personal grey and teams the palette in join order, keeping what is already given", () => {
  const first = assignColours([v("p", "owner"), v("a"), v("b")], {});
  expect(first).toEqual({ p: PERSONAL_COLOUR, a: "#c4b5fd", b: "#7dd3fc" });
  // Nothing new: the same object (no write).
  expect(assignColours([v("p", "owner"), v("a"), v("b")], first)).toBe(first);
  // "a" was removed; a new team takes the first free colour, and "b" keeps its own.
  const { a: _gone, ...rest } = first;
  expect(assignColours([v("p", "owner"), v("b"), v("c")], rest)).toEqual({ ...rest, c: "#c4b5fd" });
  // Past five teams the palette cycles.
  const six = assignColours(
    ["t1", "t2", "t3", "t4", "t5", "t6"].map((id) => v(id)),
    {},
  );
  expect(Object.values(six)).toEqual([...TEAM_COLOURS, TEAM_COLOURS[0]]);
});

it("short names drop a trailing Team Vault, Team or Vault", () => {
  expect(shortName("ARIA Team Vault")).toBe("ARIA");
  expect(shortName("Infra Team")).toBe("Infra");
  expect(shortName("Personal")).toBe("Personal");
  expect(shortName("Vault")).toBe("Vault");
});

it("tab settings read back validated: bad modes, widths and colours fall back entry by entry", () => {
  localStorage.setItem(
    SETTINGS_KEY,
    JSON.stringify({
      tabMode: "bottom",
      barWidth: 9000,
      barCollapsed: "yes",
      expandOnHover: false,
      groupByVault: true,
      vaultColours: { a: "#c4b5fd", b: "red", c: 4 },
    }),
  );
  expect(readSettings()).toMatchObject({
    tabMode: "top",
    barWidth: 420,
    barCollapsed: false,
    expandOnHover: false,
    groupByVault: true,
    vaultColours: { a: "#c4b5fd" },
  });
});

it("tab settings saved on this device read back as saved", () => {
  setSetting({ tabMode: "left", barWidth: 333, barCollapsed: true, groupByVault: true, expandOnHover: false });
  expect(readSettings()).toMatchObject({
    tabMode: "left",
    barWidth: 333,
    barCollapsed: true,
    groupByVault: true,
    expandOnHover: false,
  });
  setSetting({ tabMode: "top", barWidth: 300, barCollapsed: false, groupByVault: false, expandOnHover: true });
});

import { expect, it } from "vitest";
import cases from "../extensions/mask-cases.json";
import { maskArgs, remoteText, visible } from "./remoteText";

it("visible escapes invisible characters that make two names look alike", () => {
  for (const c of ["﻿", " ", " ", "؜", "­"]) {
    expect(visible(`a${c}b`)).toBe(`a\\u${c.charCodeAt(0).toString(16).padStart(4, "0")}b`);
  }
  expect(visible("plain ü")).toBe("plain ü");
});

it("remoteText drops terminal escape sequences before escaping what is left", () => {
  expect(remoteText("\u001b[31mred\u001b[0m ok")).toBe("red ok");
  expect(remoteText("\u001b]0;title\u0007x")).toBe("x");
  expect(remoteText("\u001b]8;;http://e\u001b\\link")).toBe("link");
  expect(remoteText("\u009b2Jx")).toBe("x");
  expect(remoteText("a\u0007b‮c")).toBe("a\\x07b\\u202ec");
});

it("maskArgs follows the cases shared with the backend (P50/P51)", () => {
  expect(cases.length).toBeGreaterThan(0);
  for (const c of cases) expect(maskArgs(c.in)).toEqual(c.out);
});

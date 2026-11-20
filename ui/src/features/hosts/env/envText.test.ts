import { describe, expect, it } from "vitest";
import { envFileText, parseEnvText } from "./envText";

const vars = (t: string) => parseEnvText(t).filter((e) => e.kind === "var");

describe("parseEnvText", () => {
  it("reads NAME=value lines, skipping blanks and comments", () => {
    expect(parseEnvText("A=1\n\n# note\nB=two words\n")).toEqual([
      { kind: "var", name: "A", value: "1" },
      { kind: "var", name: "B", value: "two words" },
    ]);
  });

  it("accepts export, CRLF, a BOM and = inside values", () => {
    expect(vars("﻿export A=x=y\r\nB=\r\n")).toEqual([
      { kind: "var", name: "A", value: "x=y" },
      { kind: "var", name: "B", value: "" },
    ]);
  });

  it("unquotes double quotes with escapes and single quotes literally", () => {
    expect(vars(String.raw`A="line1\nline2 \"q\" \\" # c` + "\nB='raw \\n #x'\nC=v # comment")).toEqual([
      { kind: "var", name: "A", value: 'line1\nline2 "q" \\' },
      { kind: "var", name: "B", value: "raw \\n #x" },
      { kind: "var", name: "C", value: "v" },
    ]);
  });

  it("keeps the last of duplicate names", () => {
    expect(vars("A=1\nB=2\nA=3")).toEqual([
      { kind: "var", name: "A", value: "3" },
      { kind: "var", name: "B", value: "2" },
    ]);
  });

  it("keeps a line it can't read, with the reason", () => {
    const out = parseEnvText('1BAD=x\nno equals\nA="open\nB=ok');
    expect(out.map((e) => e.kind)).toEqual(["bad", "bad", "bad", "var"]);
    expect(out[0]).toMatchObject({ kind: "bad", line: 1, text: "1BAD=x" });
    expect(out[1]).toMatchObject({ kind: "bad", line: 2, text: "no equals" });
  });
});

describe("envFileText (Copy as .env)", () => {
  it("quotes only what needs it and round-trips", () => {
    const rows = [
      { name: "A", value: "plain", sealed: false },
      { name: "B", value: " padded ", sealed: false },
      { name: "C", value: 'two\nlines "q"', sealed: false },
      { name: "D", value: "", sealed: false },
      { name: "E", value: "a #b", sealed: false },
    ];
    const text = envFileText(rows);
    expect(text.split("\n")[0]).toBe("A=plain");
    expect(vars(text).map((v) => (v.kind === "var" ? v.value : null))).toEqual(rows.map((r) => r.value));
  });

  it("names a sealed variable in a comment and never writes its value, stored or typed", () => {
    const text = envFileText([
      { name: "PGPASSWORD", value: null, sealed: true },
      { name: "API_TOKEN", value: "typed-secret", sealed: true },
      { name: "LANG", value: "C", sealed: false },
    ]);
    expect(text).toBe("# PGPASSWORD (sealed, not copied)\n# API_TOKEN (sealed, not copied)\nLANG=C");
    expect(text).not.toContain("typed-secret");
  });
});

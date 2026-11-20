import { describe, expect, it } from "vitest";
import { parseEnvText } from "./envText";
import { type EnvRow, cellPasteNote, fromForm, mergePaste, pasteNote, previewText, rowError, toForm } from "./envRows";

const v = (name: string, value: string | null, sealed = false, keep: string | null = null): EnvRow => ({
  id: name,
  name,
  value,
  sealed,
  keep,
});
const strip = (rows: EnvRow[]) => rows.map(({ id: _id, ...r }) => r);

describe("form ↔ rows", () => {
  it("loads plain and sealed variables and saves them back", () => {
    const env = {
      LANG: { value: "C", sealed: false, keep: null, unseal: false },
      PGPASSWORD: { value: null, sealed: true, keep: "s1", unseal: false },
    };
    const rows = fromForm(env);
    expect(strip(rows)).toEqual([
      { name: "LANG", value: "C", sealed: false, keep: null, saved: "LANG" },
      { name: "PGPASSWORD", value: null, sealed: true, keep: "s1", saved: "PGPASSWORD" },
    ]);
    expect(toForm(rows)).toEqual(env);
  });

  it("drops a fully empty row; sends unseal only for an unsealed row", () => {
    expect(toForm([v("", "")])).toEqual({});
    expect(toForm([{ ...v("A", "x", false, "s1"), unseal: true }])).toEqual({
      A: { value: "x", sealed: false, keep: "s1", unseal: true },
    });
  });
});

describe("rowError", () => {
  it("checks the name rule, duplicates, a value without a name, and empty values that would lose a secret", () => {
    const rows = [v("1A", "x"), v("B", "1"), { ...v("B", "2"), id: "B2" }, v("", "x"), v("", "")];
    expect(rows.map((r) => rowError(r, rows))).toEqual([
      "Letters, digits and _, not starting with a digit",
      null,
      "B is already set above",
      "Enter a name",
      null,
    ]);
    for (const r of [v("TOKEN", "", true), v("TOKEN", "", false, "s1")])
      expect(rowError(r, [r])).toBe("Enter a value or remove the variable");
    expect(rowError(v("TOKEN", null, true, "s1"), [])).toBeNull();
    expect(rowError(v("EMPTY_OK", ""), [])).toBeNull();
  });
});

describe("mergePaste", () => {
  it("fills the empty row, adds, updates in place, auto-seals, keeps a sealed row sealed", () => {
    const rows = [v("PGHOST", "old"), v("MY_CONN", null, true, "c1"), v("", "")];
    const m = mergePaste(rows, parseEnvText("PGHOST=127.0.0.1\nPGUSER=ro\nPGPASSWORD=pw\nMY_CONN=new"), "");
    expect(strip(m.rows)).toEqual(
      strip([
        v("PGHOST", "127.0.0.1"),
        v("MY_CONN", "new", true, "c1"),
        v("PGUSER", "ro"),
        v("PGPASSWORD", "pw", true),
      ]).map((r) => (r.name === "MY_CONN" ? { ...r, unseal: false } : r)),
    );
    expect([m.added, m.updated, m.sealed]).toEqual([2, 2, 1]);
    expect(pasteNote(m)).toBe("Added 2 variables from pasted text · Updated 2 · Sealed 1 value that looks secret");
    expect(previewText(m)).toBe("Adds 2 · updates 2 · seals 1");
  });

  it("a cell paste's note counts the lines it could not read", () => {
    const m = mergePaste([], parseEnvText('A=1\nB=2\nKEY="abc'));
    expect(cellPasteNote(m)).toBe("Added 2 variables from pasted text · 1 line not read (Paste .env… lists them)");
    expect(cellPasteNote(mergePaste([], parseEnvText("x\ny")))).toBe("2 lines not read (Paste .env… lists them)");
  });

  it("leaves unreadable lines out and lists them by number", () => {
    const m = mergePaste([], parseEnvText("A=1\n9X=2\nnot a line"));
    expect(m.rows.map((r) => r.name)).toEqual(["A"]);
    expect(m.bad).toEqual([
      { line: 2, text: "9X=2", reason: "Letters, digits and _, not starting with a digit" },
      { line: 3, text: "not a line", reason: "Not NAME=value" },
    ]);
    expect(previewText(mergePaste([], []))).toBe("Nothing to add yet");
  });
});

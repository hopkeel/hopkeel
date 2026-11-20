import { describe, expect, it } from "vitest";
import { SEALED_MARK, parseEnvText } from "./envText";
import { type EnvRow, fromForm, mergeParsed, pasteNote, rowError, toForm } from "./envRows";

const v = (name: string, value: string | null, sealed = false, keep: string | null = null): EnvRow => ({
  id: name,
  kind: "var",
  name,
  value,
  sealed,
  keep,
});
const strip = (rows: EnvRow[]) => rows.map(({ id: _id, ...r }) => r);

describe("form ↔ rows", () => {
  it("loads plain and sealed variables and saves them back", () => {
    const env = {
      LANG: { value: "C", sealed: false, keep: null },
      PGPASSWORD: { value: null, sealed: true, keep: "s1" },
    };
    const rows = fromForm(env);
    expect(strip(rows)).toEqual([
      { ...strip([v("LANG", "C")])[0], saved: "LANG" },
      { ...strip([v("PGPASSWORD", null, true, "s1")])[0], saved: "PGPASSWORD" },
    ]);
    expect(toForm(rows)).toEqual(env);
  });

  it("drops a fully empty row", () => {
    expect(toForm([v("", "")])).toEqual({});
  });
});

describe("rowError", () => {
  it("checks the name rule, duplicates and a value without a name", () => {
    const rows = [v("1A", "x"), v("B", "1"), { ...v("B", "2"), id: "B2" }, v("", "x"), v("", "")];
    expect(rows.map((r) => rowError(r, rows))).toEqual([
      "Letters, digits and _, not starting with a digit",
      null,
      "B is already set above",
      "Enter a name",
      null,
    ]);
  });
});

describe("mergeParsed", () => {
  it("paste: fills the empty row, adds, updates and auto-seals", () => {
    const rows = [v("PGHOST", "old"), v("", "")];
    const r = mergeParsed(rows, parseEnvText("PGHOST=127.0.0.1\nPGUSER=ro\nPGPASSWORD=pw"), { into: "" });
    expect(strip(r.rows)).toEqual(strip([v("PGHOST", "127.0.0.1"), v("PGUSER", "ro"), v("PGPASSWORD", "pw", true)]));
    expect([r.added, r.updated, r.sealed]).toEqual([2, 1, 1]);
    expect(pasteNote(r)).toBe("Added 2 variables from pasted text · Updated 1 · Sealed 1 value that looks secret");
  });

  it("source → table: keeps the sealed mark, re-seals a new value of a sealed row, marks bad lines", () => {
    const rows = [v("PGPASSWORD", null, true, "s1"), v("TOKEN", null, true, "s2"), v("PLAIN_KEY", "k")];
    const text = `PGPASSWORD=${SEALED_MARK}\nTOKEN=new\nPLAIN_KEY=k\nOTHER=${SEALED_MARK}\n9X=1`;
    const r = mergeParsed(rows, parseEnvText(text), { replace: true });
    expect(strip(r.rows.slice(0, 3))).toEqual(
      strip([v("PGPASSWORD", null, true, "s1"), v("TOKEN", "new", true, "s2"), v("PLAIN_KEY", "k")]),
    );
    expect(r.rows[3]).toMatchObject({ kind: "bad", text: `OTHER=${SEALED_MARK}` });
    expect(r.rows[4]).toMatchObject({ kind: "bad", text: "9X=1" });
    // An unchanged row the user left plain stays plain; nothing new was sealed.
    expect(r.sealed).toBe(0);
  });
});

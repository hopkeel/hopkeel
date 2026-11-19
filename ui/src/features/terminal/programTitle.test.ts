import { describe, expect, it } from "vitest";
import { cleanTitle, isHostEcho, TITLE_MAX } from "./programTitle";

describe("cleanTitle", () => {
  it.each([
    ["vim app.toml", "vim app.toml"],
    ["  vim\tapp.toml  ", "vim app.toml"],
    ["a \n\r b", "a b"],
    ["bell\u0007 esc\u001b[31m del\u007f c1\u009b", "bell esc[31m del c1"],
    // Bidi overrides and isolates, zero-width, BOM, soft hyphen, word joiner, Arabic letter mark.
    ["‮gnp.exe‬", "gnp.exe"],
    ["a⁦b⁩c​d﻿e­f⁠g؜h᠎i", "abcdefghi"],
    ["‏‎", ""],
    ["", ""],
  ])("%j → %j", (raw, want) => expect(cleanTitle(raw)).toBe(want));

  it("caps at 120 code points, never splitting a surrogate pair, and trims the cut", () => {
    expect(cleanTitle("x".repeat(200))).toHaveLength(TITLE_MAX);
    const emoji = "😀".repeat(130);
    expect([...cleanTitle(emoji)]).toHaveLength(TITLE_MAX);
    expect(cleanTitle(`${"a".repeat(119)} b`)).toBe("a".repeat(119));
    expect(cleanTitle("abcdef", 3)).toBe("abc");
  });
});

describe("isHostEcho", () => {
  const names = ["prod-db", "prod-db.example.net"];
  it.each([
    ["prod-db", true],
    ["PROD-DB", true],
    ["prod-db.example.net", true],
    ["prod-db: ~/src", true],
    ["deploy@prod-db", true],
    ["deploy@prod-db:~", true],
    ["deploy@prod-db: ~/app", true],
    // The remote's own name often differs from the saved address: any user@host[:path] is a prompt echo.
    ["root@ip-10-0-0-5: /var/log", true],
    ["vim app.toml", false],
    ["htop", false],
    ["ssh deploy@prod-db", false],
    ["prod-db-2", false],
    ["deploy@prod-db and more", false],
  ])("%j → %s", (title, want) => expect(isHostEcho(title, names)).toBe(want));
});

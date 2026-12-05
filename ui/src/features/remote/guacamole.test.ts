import { describe, expect, it } from "vitest";
import { Guacamole } from "./guacamole";

describe("the vendored guacamole-common-js", () => {
  it("loads as a strict ES module with the classes the app uses", () => {
    for (const k of [
      "Client",
      "Tunnel",
      "Parser",
      "Keyboard",
      "Mouse",
      "StringReader",
      "StringWriter",
      "Status",
    ] as const)
      expect(typeof Guacamole[k]).toBe("function");
    expect(Guacamole.Client.State.CONNECTED).toBe(3);
  });

  it("parses instructions with lengths in code points", () => {
    const got: [string, string[]][] = [];
    const p = new Guacamole.Parser();
    p.oninstruction = (op, args) => got.push([op, args]);
    p.receive("4.size,1.0,4.1024,3.768;9.clipboard,1.é;");
    expect(got).toEqual([
      ["size", ["0", "1024", "768"]],
      ["clipboard", ["é"]],
    ]);
    expect(Guacamole.Parser.toInstruction(["key", 65307, 1])).toBe("3.key,5.65307,1.1;");
  });
});

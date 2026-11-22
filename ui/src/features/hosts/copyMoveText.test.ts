import { expect, it } from "vitest";
import { notCopiedText } from "./copyMoveText";

it("a copy into Personal says a Run on connect set by others is not copied", () => {
  expect(notCopiedText({ kind: "RunOnConnect", host: "db" })).toBe("Run on connect on db: set by others is not copied");
});

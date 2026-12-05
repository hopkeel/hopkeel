import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({ commands: {}, GUAC_EVENT: "guac" }));
const { groupTree, remoteKey } = await import("./RemoteTree");

it("gives every group its own key, even when a name holds a slash (review M7)", () => {
  // A group named "a/b" at the top, and a group "b" inside "a": two groups, two keys.
  expect(remoteKey("srv", ["a/b"])).not.toBe(remoteKey("srv", ["a", "b"]));
  expect(remoteKey("srv", [])).not.toBe(remoteKey("srv", [""]));
  // Nor can a server id run into a path.
  expect(remoteKey("s:1", ["x"])).not.toBe(remoteKey("s", ["1:x"]));
  const keys = groupTree([["a/b"], ["a", "b"]]).flatMap(function walk(g): string[] {
    return [remoteKey("srv", g.path), ...g.children.flatMap(walk)];
  });
  expect(new Set(keys).size).toBe(keys.length);
});

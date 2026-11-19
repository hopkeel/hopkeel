import { beforeEach, expect, it } from "vitest";
import { moveFolderPrefs, useExtStore } from "./prefs";

const folders = () => {
  const w = useExtStore.getState().x?.where;
  return w?.mode === "match" ? w.folders : [];
};
beforeEach(() => useExtStore.setState({ x: { where: { mode: "match", tags: ["t"], folders: [] } } }, true));

it("rewrites the moved folder and its subfolders, leaves siblings and other modes alone", () => {
  useExtStore.setState({
    x: { where: { mode: "match", tags: ["t"], folders: ["prod", "prod/db", "prod2", "#prod", "/prod/", "staging"] } },
    y: { where: { mode: "all" } },
  });
  moveFolderPrefs(["prod"], ["infra", "prod"]);
  expect(folders()).toEqual(["infra/prod", "infra/prod/db", "prod2", "infra/prod", "infra/prod", "staging"]);
  expect(useExtStore.getState().y?.where).toEqual({ mode: "all" });
});

it("a move to the top level drops the prefix", () => {
  useExtStore.setState({ x: { where: { mode: "match", tags: [], folders: ["a/b", "a/bc"] } } });
  moveFolderPrefs(["a", "b"], ["b"]);
  expect(folders()).toEqual(["b", "a/bc"]);
});

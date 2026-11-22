import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { useSnippets } from "../../state/snippets";
import type { Level } from "./common";
import { RunOnConnectRow, inheritedSnippet, seenHash } from "./RunOnConnectRow";

const level = (path: string[], s: Partial<Level["s"]>): Level => ({ path, s: s as Level["s"] });
const chain = [level([], {}), level(["gpu"], { startup_snippet: "s1" })];

beforeEach(() =>
  useSnippets.setState({
    snippets: [
      { id: "s1", vault_id: "v1", label: "Load GPU env", body: "source /opt/env\n" },
      { id: "s2", vault_id: "v1", label: "Check disk", body: "df -h\n" },
      { id: "s3", vault_id: "other", label: "Elsewhere", body: "x" },
    ],
  }),
);

it("inherits the nearest folder's snippet; a folder's None stops the walk", () => {
  expect(inheritedSnippet(chain)).toEqual({ value: "s1", from: "gpu" });
  expect(inheritedSnippet([...chain, level(["gpu", "quiet"], { no_startup_snippet: true })])).toEqual({
    value: null,
    from: "quiet",
  });
  expect(inheritedSnippet([level([], {})])).toBeNull();
  // Both at one level (a clean merge of two members' edits): None wins, as core resolves it.
  expect(inheritedSnippet([level(["gpu"], { startup_snippet: "s1", no_startup_snippet: true })])).toEqual({
    value: null,
    from: "gpu",
  });
});

it("Run on connect: shows the inherited snippet, offers None and this vault's snippets, and sets the choice", async () => {
  const onChange = vi.fn();
  render(
    <RunOnConnectRow
      vaultId="v1"
      value={{ startup_snippet: null, no_startup_snippet: false }}
      chain={chain}
      onChange={onChange}
    />,
  );
  const select = screen.getByRole("combobox", { name: "Run on connect" });
  expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual([
    "Inherit: Load GPU env (from gpu)",
    "None",
    "Load GPU env",
    "Check disk",
  ]);
  expect(screen.getByText("Runs once after the shell opens. A snippet with blanks asks first.")).toBeInTheDocument();
  await userEvent.selectOptions(select, "None");
  expect(onChange).toHaveBeenLastCalledWith({ startup_snippet: null, no_startup_snippet: true });
  await userEvent.selectOptions(select, "Check disk");
  expect(onChange).toHaveBeenLastCalledWith({ startup_snippet: "s2", no_startup_snippet: false });
  await userEvent.selectOptions(select, "Inherit: Load GPU env (from gpu)");
  expect(onChange).toHaveBeenLastCalledWith({ startup_snippet: null, no_startup_snippet: false });
});

it("the seen hash is the backend's: SHA-256 of the snippet id and body", async () => {
  // Same constant as run_on_connect.rs `seen_hash_matches_the_ui`.
  expect(await seenHash("s1", "echo hi\n")).toBe("5b4a9f819ca29842de72f05971dfd09f93cd3c36c77a0ad4a3eac084871c616e");
});

it("a chosen snippet shows its body under the row before saving, invisible characters made visible", () => {
  useSnippets.setState({
    snippets: [{ id: "s9", vault_id: "v1", label: "Tricky", body: "echo {{who}}‮ hi\n" }],
  });
  render(
    <RunOnConnectRow
      vaultId="v1"
      value={{ startup_snippet: "s9", no_startup_snippet: false }}
      chain={[]}
      onChange={() => {}}
    />,
  );
  expect(screen.getByLabelText("Command that runs")).toHaveTextContent("echo {{who}}\\u202e hi");
});

// Docker's host strip names the host it runs on: its ⋯ edits that host (owner, 2026-12-05); a local tab's has no edit.
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { host } from "../testManifest";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { HostStrip } from "./HostStrip";
import type { DockerCtx } from "./ui";

const ctx = (over: Partial<DockerCtx> = {}): DockerCtx => ({
  key: "k",
  prefix: "docker",
  hostId: "h1",
  local: false,
  tabId: "t",
  run: async () => null,
  act: () => {},
  say: () => {},
  ...over,
});

beforeEach(() => {
  useHosts.setState({
    hosts: [host({ id: "h1", label: "db" })],
    vaults: [{ id: "v", role: "owner", read_only: false } as never], // why: only id, role and read_only are read
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null });
});

it("the strip's menu edits the host Docker runs on", async () => {
  render(<HostStrip cs={[]} df={null} d={ctx()} onRefresh={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "More Docker actions" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
});

it("a local tab's strip has no Edit host…", async () => {
  render(<HostStrip cs={[]} df={null} d={ctx({ local: true, hostId: null })} onRefresh={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "More Docker actions" }));
  expect(await screen.findByRole("menuitem", { name: "Refresh now" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Edit host…" })).toBeNull();
});

it("the strip's menu also edits each jump host, as the other session menus do", async () => {
  useHosts.setState({
    hosts: [
      host({ id: "h1", label: "db", chain_labels: ["bastion"], chain_ids: ["b1"] }),
      host({ id: "b1", label: "bastion" }),
    ],
  });
  render(<HostStrip cs={[]} df={null} d={ctx()} onRefresh={() => {}} />);
  await userEvent.click(screen.getByRole("button", { name: "More Docker actions" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Edit bastion…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "b1", folder: [] });
});

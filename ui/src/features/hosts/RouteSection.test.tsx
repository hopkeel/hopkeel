import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { beforeEach, expect, it } from "vitest";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { RouteSection } from "./RouteSection";

const h = (id: string, label: string, hostname: string): HostSummary =>
  ({
    id,
    label,
    hostname,
    port: 22,
    username: "deploy",
    folder: [],
    tags: [],
    chain_labels: [],
    chain_ids: [],
    vault_id: "v",
  }) as never;

beforeEach(() => {
  useHosts.setState({
    hosts: [h("b", "bastion-eu", "203.0.113.10"), h("j", "jump-db", "10.0.2.5"), h("x", "extra", "10.0.9.9")],
  });
});

let last: string[] | null = null;
function Harness({ start, inherited }: { start: string[] | null; inherited?: string[] }) {
  const [v, setV] = useState(start);
  return (
    <RouteSection
      value={v}
      inherited={inherited ? { value: inherited, from: "prod" } : null}
      exclude="me"
      dest={{ label: "prod-db-ro", address: "10.0.4.12:22" }}
      onChange={(x) => {
        last = x;
        setV(x);
      }}
    />
  );
}

it("numbers the hops, then this host, with a reorder grip and a remove icon per hop", () => {
  render(<Harness start={["b", "j"]} />);
  const steps = within(screen.getByRole("list", { name: "Route, in connection order" })).getAllByRole("listitem");
  expect(steps.map((s) => s.textContent)).toEqual([
    "1bastion-eudeploy@203.0.113.10:22",
    "2jump-dbdeploy@10.0.2.5:22",
    "3this hostprod-db-ro · 10.0.4.12:22",
  ]);
  expect(screen.getByRole("button", { name: "Reorder bastion-eu" })).toHaveAttribute(
    "title",
    "Reorder bastion-eu (drag, or Alt+↑ / Alt+↓)",
  );
  expect(screen.getByText("2 jump hosts")).toBeInTheDocument();
});

it("Alt+Down / Alt+Up move a hop and keep focus on its grip; remove takes it out", async () => {
  render(<Harness start={["b", "j"]} />);
  const grip = screen.getByRole("button", { name: "Reorder bastion-eu" });
  grip.focus();
  fireEvent.keyDown(grip, { key: "ArrowDown", altKey: true });
  expect(last).toEqual(["j", "b"]);
  expect(screen.getByRole("button", { name: "Reorder bastion-eu" })).toHaveFocus();
  expect(screen.getByRole("status")).toHaveTextContent("bastion-eu moved to step 2 of 3");
  fireEvent.keyDown(screen.getByRole("button", { name: "Reorder bastion-eu" }), { key: "ArrowUp", altKey: true });
  expect(last).toEqual(["b", "j"]);
  await userEvent.click(screen.getByRole("button", { name: "Remove jump-db" }));
  expect(last).toEqual(["b"]);
});

it("drags a hop onto another to reorder", () => {
  render(<Harness start={["b", "j", "x"]} />);
  const data = new Map<string, string>();
  const dataTransfer = {
    types: ["application/x-hopkeel-hop"],
    setData: (k: string, v: string) => data.set(k, v),
    getData: (k: string) => data.get(k) ?? "",
    effectAllowed: "",
    dropEffect: "",
  };
  fireEvent.dragStart(screen.getByRole("button", { name: "Reorder extra" }), { dataTransfer });
  const first = within(screen.getByRole("list", { name: "Route, in connection order" })).getAllByRole("listitem")[0]!;
  fireEvent.dragOver(first, { dataTransfer });
  fireEvent.drop(first, { dataTransfer });
  expect(last).toEqual(["x", "b", "j"]);
});

it("adds a jump host from the menu, leaving out this host and hops already on the route", async () => {
  render(<Harness start={["b"]} />);
  await userEvent.click(screen.getByRole("button", { name: "Add jump host" }));
  const items = (await screen.findAllByRole("menuitem")).map((i) => i.textContent);
  expect(items).toEqual(["jump-db", "extra"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "jump-db" }));
  expect(last).toEqual(["b", "j"]);
});

it("with every other host already on the route, Add jump host is greyed and says why", () => {
  render(<Harness start={["b", "j", "x"]} />);
  const add = screen.getByRole("button", { name: "Add jump host" });
  expect(add).toBeDisabled();
  expect(add).toHaveAccessibleDescription("Every other saved host is already on the route");
});

it("an inherited route is one dimmed block; Override copies it into an editable list", async () => {
  render(<Harness start={null} inherited={["b", "j"]} />);
  const list = screen.getByRole("list", { name: "Route, in connection order, inherited from prod" });
  expect(within(list).getAllByText("from prod")).toHaveLength(2);
  expect(screen.queryByRole("button", { name: /Reorder/ })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Override" }));
  expect(last).toEqual(["b", "j"]);
  expect(screen.getByRole("button", { name: "Reorder jump-db" })).toBeInTheDocument();
});

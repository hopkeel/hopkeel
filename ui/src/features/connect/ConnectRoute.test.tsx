import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { ConnectRoute } from "./ConnectRoute";
import type { RouteNode } from "./route";

const html = (nodes: readonly RouteNode[], reduced: boolean) =>
  render(<ConnectRoute nodes={nodes} reduced={reduced} glyph={null} />).container.innerHTML.replace(
    /co-glow-[^")]+/g,
    "co-glow-ID",
  );

// Pinned before the lost/gave-up additions: the connecting render must not change (brief R, owner 2026-11-19).
const CONNECTING: readonly RouteNode[] = [
  { label: "bastion-eu", state: "up" },
  { label: "db-jump", state: "auth" },
  { label: "prod-db", state: "idle" },
];
const FAILED: readonly RouteNode[] = [
  { label: "bastion-eu", state: "up" },
  { label: "db-jump", state: "failed", failure: "refused" },
  { label: "prod-db", state: "idle" },
];

it("the connecting and first-failure renders are unchanged", () => {
  expect(html(CONNECTING, false)).toMatchSnapshot("connecting");
  expect(html(CONNECTING, true)).toMatchSnapshot("connecting reduced");
  expect(html(FAILED, false)).toMatchSnapshot("failed");
});

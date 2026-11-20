import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { listRailCards } from "../features/rail/cards";
import { availableViews, listSideViews } from "../features/sidepane/views";
import { useHosts } from "../state/hosts";
import { LOCAL_ANSWER, answerAsk, extensionRunsOn, readExtPrefs, setWhere, useExtStore } from "./prefs";
import { defineExtension, extensionSignal, forgetExtensions, setExtensionOn, setViewVisible } from "./registry";
import { listRailCards as cards } from "../features/rail/cards";
import { isHidden, setHidden, useRailPrefs } from "../features/rail/prefs";
import { TEST_EXT, host } from "./testManifest";
import type { Where } from "./types";

const ctx = { tabId: "t", hostId: "h1", backendId: "b", route: null };
const ids = () =>
  [...listRailCards().map((c) => c.id), ...listSideViews().map((v) => v.id)].filter((i) => i.startsWith("tx."));

beforeEach(() => {
  localStorage.clear();
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  useExtStore.setState(readExtPrefs(), true);
  useHosts.setState({ hosts: [host()] });
});
afterEach(() => forgetExtensions());

it("registers cards and views as <id>.<name> with the extension's name as provider", () => {
  defineExtension(TEST_EXT);
  expect(ids()).toEqual(["tx.disk", "tx.pods"]);
  expect(listRailCards().find((c) => c.id === "tx.disk")?.provider).toBe("Test Ext");
  expect(listSideViews().find((v) => v.id === "tx.pods")?.provider).toBe("Test Ext");
});

it("off unregisters cards and views and aborts signal", () => {
  defineExtension(TEST_EXT);
  const signal = extensionSignal("tx");
  const tick = vi.fn();
  signal.addEventListener("abort", tick);
  setExtensionOn("tx", false);
  expect(ids()).toEqual([]);
  expect(signal.aborted).toBe(true);
  expect(tick).toHaveBeenCalledOnce();
  expect(extensionSignal("tx").aborted).toBe(true);
  // On again: registered again with a fresh signal, and the choice is kept on this device.
  setExtensionOn("tx", true);
  expect(ids()).toEqual(["tx.disk", "tx.pods"]);
  expect(extensionSignal("tx").aborted).toBe(false);
  setExtensionOn("tx", false);
  expect(readExtPrefs().tx?.on).toBe(false);
});

it("a view the user unticked is not registered", () => {
  defineExtension(TEST_EXT);
  setViewVisible("tx", "tx.pods", false);
  expect(ids()).toEqual(["tx.disk"]);
  setViewVisible("tx", "tx.pods", true);
  expect(ids()).toEqual(["tx.disk", "tx.pods"]);
});

it("where=match by tag or folder", () => {
  defineExtension(TEST_EXT);
  expect(extensionRunsOn("tx", host())).toBe(true);
  setWhere("tx", { mode: "match", tags: ["#docker"], folders: [] });
  expect(extensionRunsOn("tx", host())).toBe(true);
  expect(extensionRunsOn("tx", host({ tags: ["web"] }))).toBe(false);
  setWhere("tx", { mode: "match", tags: [], folders: ["prod/"] });
  expect(extensionRunsOn("tx", host({ tags: [] }))).toBe(true);
  setWhere("tx", { mode: "match", tags: [], folders: ["/prod"] });
  expect(extensionRunsOn("tx", host({ tags: [] }))).toBe(true);
  expect(extensionRunsOn("tx", host({ tags: [], folder: ["production"] }))).toBe(false);
  expect(extensionRunsOn("tx", host({ tags: [], folder: [] }))).toBe(false);
  // A connection with no saved host only runs where every host is allowed.
  expect(extensionRunsOn("tx", null)).toBe(false);
  setExtensionOn("tx", false);
  setWhere("tx", { mode: "all" });
  expect(extensionRunsOn("tx", host())).toBe(false);
});

it("ask remembers per host", () => {
  defineExtension(TEST_EXT);
  setWhere("tx", { mode: "ask" });
  expect(extensionRunsOn("tx", host())).toBe("ask");
  // An unanswered view is still offered (it shows the prompt); a refused one is not.
  expect(availableViews(ctx).some((v) => v.id === "tx.pods")).toBe(true);
  answerAsk("tx", "h1", false);
  expect(extensionRunsOn("tx", host())).toBe(false);
  expect(availableViews(ctx).some((v) => v.id === "tx.pods")).toBe(false);
  expect(extensionRunsOn("tx", host({ id: "h2" }))).toBe("ask");
  answerAsk("tx", "h2", true);
  expect(extensionRunsOn("tx", host({ id: "h2" }))).toBe(true);
  expect(readExtPrefs().tx?.answers).toEqual({ h1: false, h2: true });
});

it("stored prefs are guarded", () => {
  localStorage.setItem(
    "hopline.extensions",
    JSON.stringify({ tx: { on: "yes", where: { mode: "match", tags: [1, "a"] }, options: { a: {} }, hidden: [2] } }),
  );
  // Only well-formed fields are kept; the rest come from the manifest.
  expect(readExtPrefs().tx).toEqual({ where: { mode: "match", tags: ["a"], folders: [] }, options: {} });
  localStorage.setItem("hopline.extensions", "{not json");
  expect(readExtPrefs()).toEqual({});
});

it("manifest defaults apply on first run and a user change overrides them", () => {
  defineExtension({
    ...TEST_EXT,
    defaultOn: false,
    defaultWhere: { mode: "ask" },
    railCards: [{ id: "disk", title: "Disk usage", order: 45, defaultHidden: true, render: () => "82%" }],
    sideViews: [{ id: "pods", title: "Pods", order: 30, defaultHidden: true, render: () => "pods body" }],
  });
  expect(ids()).toEqual([]);
  expect(extensionRunsOn("tx", host())).toBe(false);
  // Nothing is written until the user changes something.
  expect(localStorage.getItem("hopline.extensions")).toBeNull();
  setExtensionOn("tx", true);
  expect(extensionRunsOn("tx", host())).toBe("ask");
  // The default-hidden view is not offered; the default-hidden card is registered but hidden in the rail.
  expect(ids()).toEqual(["tx.disk"]);
  const disk = cards().find((c) => c.id === "tx.disk");
  if (!disk) throw new Error("no card");
  expect(isHidden(useRailPrefs.getState().hidden, disk)).toBe(true);
  setHidden(["tx.disk"], false);
  expect(useRailPrefs.getState().hidden).toEqual({ "tx.disk": false });
  setViewVisible("tx", "tx.pods", true);
  setWhere("tx", { mode: "all" });
  expect(ids()).toEqual(["tx.disk", "tx.pods"]);
  expect(extensionRunsOn("tx", host())).toBe(true);
  expect(readExtPrefs().tx).toEqual({ on: true, views: { "tx.pods": true }, where: { mode: "all" } });
  setHidden(["tx.disk"], true);
  expect(useRailPrefs.getState().hidden).toEqual({});
});

it("the local tab: match and all run, ask asks once for This device, off never runs (Task L)", () => {
  defineExtension(TEST_EXT);
  const wheres: Where[] = [{ mode: "match", tags: ["#docker"], folders: [] }, { mode: "all" }];
  for (const w of wheres) {
    setWhere("tx", w);
    expect(extensionRunsOn("tx", null, true)).toBe(true);
  }
  setWhere("tx", { mode: "ask" });
  expect(extensionRunsOn("tx", null, true)).toBe("ask");
  // Quick connect has no host either, but is not this computer.
  expect(extensionRunsOn("tx", null)).toBe(false);
  answerAsk("tx", LOCAL_ANSWER, false);
  expect(extensionRunsOn("tx", null, true)).toBe(false);
  answerAsk("tx", LOCAL_ANSWER, true);
  expect(extensionRunsOn("tx", null, true)).toBe(true);
  // A host's answer is its own.
  expect(extensionRunsOn("tx", host())).toBe("ask");
  setExtensionOn("tx", false);
  expect(extensionRunsOn("tx", null, true)).toBe(false);
});

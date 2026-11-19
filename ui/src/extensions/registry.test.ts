import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { listRailCards } from "../features/rail/cards";
import { availableViews, listSideViews } from "../features/sidepane/views";
import { useHosts } from "../state/hosts";
import { answerAsk, extensionRunsOn, readExtPrefs, setWhere, useExtStore } from "./prefs";
import { defineExtension, extensionSignal, forgetExtensions, setExtensionOn, setViewVisible } from "./registry";
import { TEST_EXT, host } from "./testManifest";

const ctx = { tabId: "t", hostId: "h1", backendId: "b", route: null };
const ids = () =>
  [...listRailCards().map((c) => c.id), ...listSideViews().map((v) => v.id)].filter((i) => i.startsWith("tx."));

beforeEach(() => {
  localStorage.clear();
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
  expect(readExtPrefs().tx).toEqual({
    on: true,
    where: { mode: "match", tags: ["a"], folders: [] },
    options: {},
    hidden: [],
    answers: {},
  });
  localStorage.setItem("hopline.extensions", "{not json");
  expect(readExtPrefs()).toEqual({});
});

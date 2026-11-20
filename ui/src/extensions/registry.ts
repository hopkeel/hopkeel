import { createElement } from "react";
import type { HostSummary } from "../bindings";
import { registerRailCard, unregisterRailCard, type RailCard } from "../features/rail/cards";
import { registerSideView, unregisterSideView, type SideView, type SideViewCtx } from "../features/sidepane/views";
import { useHosts } from "../state/hosts";
import { AskPrompt } from "./AskPrompt";
import { place } from "./session";
import { DEFAULT_PREFS, LOCAL_ANSWER, extensionRunsOn, prefsOf, savePrefs, setDefaults, useExtStore } from "./prefs";
import type {
  ExtRailCard,
  ExtSideView,
  ExtensionManifest,
  ExtensionPrefs,
  OptionSpec,
  OptionValue,
  StoredPrefs,
} from "./types";

const ID = /^[a-z][a-z0-9-]{1,31}$/;
const manifests = new Map<string, ExtensionManifest>();
/** One per "on" spell: aborted when the extension is turned off, replaced when it is turned on again. */
const controllers = new Map<string, AbortController>();

const hostOf = (ctx: SideViewCtx) => useHosts.getState().hosts.find((h) => h.id === ctx.hostId) ?? null;

/** Every contribution goes through here, so no extension can skip "where it runs": off or not matched
 * hides it, "ask" shows the one-line prompt instead of its body. */
const gate = (
  m: ExtensionManifest,
  host: HostSummary | null,
  local: boolean,
  body: () => ReturnType<RailCard["render"]>,
) => {
  const r = extensionRunsOn(m.id, host, local);
  if (r === "ask") {
    // Prose says "this computer"; "This device" is only the tab's name.
    const [label, answer] = local ? [place(true), LOCAL_ANSWER] : host ? [host.label, host.id] : [null, null];
    return label && answer ? createElement(AskPrompt, { ext: m.id, name: m.name, label, answer }) : null;
  }
  return r ? body() : null;
};

const card = (m: ExtensionManifest, c: ExtRailCard): RailCard => ({
  ...c,
  id: `${m.id}.${c.id}`,
  provider: m.name,
  // In ask mode the prompt is also the summary, so a collapsed card can be answered without opening it.
  summary: (ctx) => {
    const local = !!ctx.session?.target.local;
    const r = extensionRunsOn(m.id, ctx.host, local);
    if (r === "ask") return gate(m, ctx.host, local, () => null);
    return r ? (c.summary?.(ctx) ?? null) : null;
  },
  render: (ctx) => gate(m, ctx.host, !!ctx.session?.target.local, () => c.render(ctx)),
});

const view = (m: ExtensionManifest, v: ExtSideView): SideView => {
  const subtitle = v.subtitle;
  return {
    ...v,
    id: `${m.id}.${v.id}`,
    provider: m.name,
    available: (ctx) => extensionRunsOn(m.id, hostOf(ctx), !!ctx.local) !== false && (v.available?.(ctx) ?? true),
    subtitle: subtitle && ((ctx) => (extensionRunsOn(m.id, hostOf(ctx), !!ctx.local) === true ? subtitle(ctx) : null)),
    render: (ctx) => gate(m, hostOf(ctx), !!ctx.local, () => v.render(ctx)),
  };
};

/** Makes the registries match `p`: on registers every card and visible view, off removes them all and aborts the signal. */
function sync(m: ExtensionManifest, p: ExtensionPrefs) {
  for (const c of m.railCards ?? []) {
    if (p.on) registerRailCard(card(m, c));
    else unregisterRailCard(`${m.id}.${c.id}`);
  }
  for (const v of m.sideViews ?? []) {
    const id = `${m.id}.${v.id}`;
    if (p.on && (p.views[id] ?? !v.defaultHidden)) registerSideView(view(m, v));
    else unregisterSideView(id);
  }
  if (p.on && !controllers.has(m.id)) controllers.set(m.id, new AbortController());
  if (!p.on) {
    controllers.get(m.id)?.abort();
    controllers.delete(m.id);
  }
}

/** Registers a built-in extension: its cards and views as "<id>.<name>" with `provider` = its name, when it is on. */
export function defineExtension(m: ExtensionManifest) {
  if (!ID.test(m.id)) throw new Error(`extension id "${m.id}" must match ${ID}`);
  manifests.set(m.id, m);
  setDefaults(m.id, { on: m.defaultOn ?? true, where: m.defaultWhere ?? { mode: "all" } });
  sync(m, prefsOf(useExtStore.getState(), m.id));
}

/** Changes `id`'s prefs, updating the registries first so every reader re-renders on both together. */
function change(id: string, p: StoredPrefs) {
  const m = manifests.get(id);
  if (m) sync(m, { ...prefsOf(useExtStore.getState(), id), ...p });
  savePrefs(id, p);
}
export const setExtensionOn = (id: string, on: boolean) => change(id, { on });
export const setViewVisible = (id: string, viewId: string, visible: boolean) =>
  change(id, { views: { ...prefsOf(useExtStore.getState(), id).views, [viewId]: visible } });

/** The extension's current signal: timers and requests check it. Aborted while the extension is off. */
export const extensionSignal = (id: string) => controllers.get(id)?.signal ?? AbortSignal.abort();

export const listExtensions = () => [...manifests.values()].sort((a, b) => a.name.localeCompare(b.name));

const valid = (s: OptionSpec, v: OptionValue | undefined): v is OptionValue => {
  switch (s.kind) {
    case "select":
      return s.choices.some((c) => c.value === v);
    case "boolean":
      return typeof v === "boolean";
    case "percent":
      return typeof v === "number" && v >= s.min && v <= s.max;
  }
};
/** Each declared option's stored value when it still fits its spec, else its default. */
export const optionValues = (m: ExtensionManifest | undefined, stored: Record<string, OptionValue>) =>
  Object.fromEntries((m?.options ?? []).map((s) => [s.key, valid(s, stored[s.key]) ? stored[s.key] : s.default]));

/** `id`'s prefs with manifest defaults filled in; re-renders when they change. `hidden`: side views not shown. */
export function useExtensionPrefs(id: string) {
  const stored = useExtStore((s) => s[id]);
  const p = prefsOf({ [id]: stored ?? {} }, id);
  const m = manifests.get(id);
  const hidden = (m?.sideViews ?? [])
    .map((v) => ({ id: `${id}.${v.id}`, v }))
    .filter(({ id: vid, v }) => !(p.views[vid] ?? !v.defaultHidden))
    .map(({ id: vid }) => vid);
  return { on: p.on, where: p.where, options: optionValues(m, p.options), hidden, answers: p.answers };
}

/** Test seam: removes every extension, its contributions and its signal. */
export function forgetExtensions() {
  for (const m of manifests.values()) sync(m, { ...DEFAULT_PREFS, on: false });
  manifests.clear();
}

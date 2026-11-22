import { useLayoutEffect, useRef, useState } from "react";

/** The "+N" slot's width before it has been drawn once (its margin included; "+99" at 12.5 px). */
const MORE_GUESS = 44;
/** Flex gap between tabs in the strip (app.css .tablist). */
const GAP = 2;
/** A tab not measured yet (opened this frame): the widest a tab gets (.tab max-width 190, its × 32, the gap). */
const TAB_MAX = 190 + 32 + GAP;

/**
 * Which tabs collapse into "+N": `ids` in strip order (Hosts first), `widths` each tab's footprint by id, `room` the
 * width they may use, `more` the "+N" slot's footprint. Fills from the left and stops at the first tab that does not
 * fit; the first tab always stays, and a hidden `active` tab takes the last visible slot. A tab not measured yet counts as
 * the widest a tab gets, so opening one into a full strip never shows every tab for a frame. Nothing measured yet
 * (or no room known): none hidden.
 */
export function fitTabs(
  ids: readonly string[],
  widths: Readonly<Record<string, number>>,
  room: number,
  more: number,
  active: string,
): string[] {
  if (room <= 0 || !ids.some((id) => (widths[id] ?? 0) > 0)) return [];
  const w = (id: string) => widths[id] || TAB_MAX;
  if (ids.reduce((sum, id) => sum + w(id), 0) <= room) return [];
  const budget = room - more;
  const shown: string[] = [];
  let used = 0;
  for (const id of ids) {
    if (shown.length > 0 && used + w(id) > budget) break;
    shown.push(id);
    used += w(id);
  }
  if (ids.includes(active) && !shown.includes(active)) {
    while (shown.length > 1 && used + w(active) > budget) used -= w(shown.pop() ?? "");
    shown.push(active);
  }
  return ids.filter((id) => !shown.includes(id));
}

const marginLeft = (el: Element) => Number.parseFloat(getComputedStyle(el).marginLeft) || 0;
const marginRight = (el: Element) => Number.parseFloat(getComputedStyle(el).marginRight) || 0;

type Measure = { room: number; more: number; widths: Readonly<Record<string, number>> };
const same = (a: Measure, b: Measure) =>
  a.room === b.room &&
  a.more === b.more &&
  Object.keys(a.widths).length === Object.keys(b.widths).length &&
  Object.entries(a.widths).every(([k, v]) => b.widths[k] === v);

/**
 * Measures the tab strip (`strip`: tabs, "+N", New tab) and every tab in it, rAF-batched off one ResizeObserver, and
 * derives which of `order` collapse into "+N" so the strip never runs into the title-bar actions. Hidden tabs stay
 * mounted (out of flow, invisible) so their widths keep updating as titles change.
 */
export function useTabOverflow(order: readonly string[], active: string) {
  const strip = useRef<HTMLDivElement>(null);
  const [m, setM] = useState<Measure>({ room: 0, more: 0, widths: {} });
  // A layout effect: the first measure lands before the first paint.
  useLayoutEffect(() => {
    const el = strip.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let frame = 0;
    const measure = () => {
      frame = 0;
      // The active tab can be squeezed (app.css): read every tab at its natural width, in one forced layout.
      el.dataset.measuring = "";
      const widths: Record<string, number> = {};
      for (const wrap of el.querySelectorAll<HTMLElement>(".tab-wrap")) {
        const id = wrap.querySelector<HTMLElement>("[role=tab]")?.dataset.tab;
        if (id) widths[id] = wrap.offsetWidth + GAP;
      }
      // The divider after the pinned tabs counts against the last pinned one (1 px, 6 px margins, a gap).
      const div = el.querySelector<HTMLElement>(".tab-divider");
      const lastPinned = div?.previousElementSibling?.querySelector<HTMLElement>("[role=tab]")?.dataset.tab;
      if (div && lastPinned && widths[lastPinned]) widths[lastPinned] += div.offsetWidth + 12 + GAP;
      const add = el.querySelector<HTMLElement>(".new-tab");
      // The vault tab leads the strip and never collapses: its width (it follows the vault's name) is not the tabs'.
      const vault = el.querySelector<HTMLElement>(".vault-switch");
      const room =
        el.clientWidth -
        (add ? add.offsetWidth + marginLeft(add) : 0) -
        (vault ? vault.offsetWidth + marginLeft(vault) + marginRight(vault) + GAP : 0);
      const tov = el.querySelector<HTMLElement>(".tov");
      const more = tov ? tov.offsetWidth + marginLeft(tov) : MORE_GUESS;
      delete el.dataset.measuring;
      const next = { room, more, widths };
      setM((prev) => (same(prev, next) ? prev : next));
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    const ro = new ResizeObserver(schedule);
    ro.observe(el);
    // Tabs opened, closed, pinned, renamed or moved into "+N", and "+N"'s count: observe the new boxes (observing one
    // twice is a no-op) and measure again.
    const watch = () => {
      el.querySelectorAll(".tab-wrap, .tov, .vault-switch").forEach((w) => ro.observe(w));
      schedule();
    };
    const mo = new MutationObserver(watch);
    mo.observe(el, { childList: true, subtree: true, characterData: true, attributeFilter: ["data-over"] });
    el.querySelectorAll(".tab-wrap, .tov, .vault-switch").forEach((w) => ro.observe(w));
    measure();
    return () => {
      mo.disconnect();
      ro.disconnect();
      cancelAnimationFrame(frame);
    };
  }, []);
  return { strip, hidden: fitTabs(order, m.widths, m.room, m.more, active) };
}

import type { ReactNode } from "react";
import type { HostSummary } from "../../bindings";
import type { Session } from "../../state/sessions";

export type SectionCtx = { host: HostSummary | null; session?: Session };
export type Section = { id: string; title: string; order: number; render: (ctx: SectionCtx) => ReactNode | null };

const registry = new Map<string, Section>();
/** Re-registering an id replaces the entry. A section whose render returns null is hidden. */
export const registerSection = (s: Section) => void registry.set(s.id, s);
/** Test seam: removes a section. */
export const unregisterSection = (id: string) => void registry.delete(id);
export const listSections = () => [...registry.values()].sort((a, b) => a.order - b.order);

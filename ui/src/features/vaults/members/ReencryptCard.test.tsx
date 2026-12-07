import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { ReencryptEvent } from "../../../bindings";

const clip = vi.hoisted(() => ({ copyText: vi.fn(async () => {}) }));
vi.mock("../../../app/clipboard", () => ({ copyText: clip.copyText }));
vi.mock("../../../bindings", () => ({
  commands: {
    syncNow: vi.fn(async () => ({ type: "UpToDate" })),
    listHosts: vi.fn(async () => []),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "p", name: "Personal" })),
  },
  SYNC_EVENT: "sync-round",
  REENCRYPT_EVENT: "reencrypt",
}));
import { commands } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { useUi } from "../../../state/ui";
import { useNotices } from "../../notify/store";
import { useVaultTab } from "../store";
import { ReencryptCard } from "./ReencryptCard";
import { onReencrypt, useReencrypt } from "./reencrypt";

const ROTATE = [
  "prod-deploy · SSH key",
  "db-admin · password",
  "bastion-eu · password",
  "ci · password",
  "s3 · variable KEY",
];
const ev = (phase: ReencryptEvent["phase"], over: Partial<ReencryptEvent> = {}): ReencryptEvent => ({
  vault_id: "t1",
  subject: "old-laptop",
  secrets: 42,
  people: 3,
  rotate: ROTATE.map((r, i) => {
    const [label = "", kind = ""] = r.split(" · ");
    return { secret: `s${i}`, label, kind };
  }),
  queued: false,
  recovered: false,
  kept_aside: false,
  phase,
  ...over,
});

beforeEach(() => {
  useReencrypt.setState({ byVault: {} });
  useNotices.setState({ items: [] });
  useHosts.setState({ vaults: [] });
  vi.clearAllMocks();
});

it("reencrypt_card_progress_done_failed", async () => {
  const user = userEvent.setup();
  const openTool = vi.fn();
  useUi.setState({ openTool });
  const { container } = render(<ReencryptCard vaultId="t1" />);
  expect(container).toBeEmptyDOMElement();

  // Progress.
  act(() => onReencrypt(ev({ phase: "running", done: 26, total: 42 })));
  const card = screen.getByRole("region", { name: "Re-encryption" });
  expect(card).toHaveTextContent("Re-encrypting 42 secrets for 3 people…");
  expect(card).toHaveTextContent("After revoking old-laptop.");
  expect(within(card).getByRole("progressbar", { name: "Secrets re-encrypted" })).toHaveAttribute(
    "aria-valuenow",
    "26",
  );
  expect(card).toHaveTextContent("26 of 42");
  expect(useNotices.getState().items).toHaveLength(0);

  // Not pushed: the reason, who stays listed, Retry syncs; an action item with Retry.
  act(() =>
    onReencrypt(ev({ phase: "failed", reason: "The push failed: the repository has changes you don't have yet" })),
  );
  expect(card).toHaveTextContent("Re-encryption not sent");
  expect(card).toHaveTextContent(
    "the repository has changes you don't have yet old-laptop stays on the member list until this succeeds.",
  );
  await user.click(within(card).getByRole("button", { name: "Retry" }));
  expect(commands.syncNow).toHaveBeenCalledWith("t1");
  // The log is Activity (review M3): a team vault has no Changes section.
  await user.click(within(card).getByRole("button", { name: "Show log" }));
  expect(useVaultTab.getState().tab).toMatchObject({ id: "t1", section: "activity" });
  const [failed] = useNotices.getState().items;
  expect(failed).toMatchObject({ kind: "action", title: "Re-encryption not sent in the vault" });
  expect(failed?.actions.map((a) => a.label)).toEqual(["Retry"]);

  // Done: pushed, three credentials named and the rest counted; the failed item resolves, a notice follows.
  act(() => onReencrypt(ev({ phase: "done", at: 1_700_000_000 })));
  expect(card).toHaveTextContent(/Re-encrypted 42 secrets for 3 people · sent \d/);
  expect(card).toHaveTextContent("old-laptop still has the versions it could read before. Rotate these 5 credentials:");
  expect(
    within(card)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(ROTATE.slice(0, 3));
  expect(card).toHaveTextContent("and 2 more.");
  await user.click(within(card).getByRole("button", { name: "Copy list" }));
  expect(clip.copyText).toHaveBeenCalledWith(ROTATE.join("\n"));
  await user.click(within(card).getByRole("button", { name: "Open Keychain" }));
  expect(openTool).toHaveBeenCalledWith("tool:keychain");
  const items = useNotices.getState().items;
  expect(items.map((n) => [n.kind, n.title])).toEqual([["notice", "old-laptop removed · 42 secrets re-encrypted"]]);

  // A removal on the other side re-sealed secrets before this device's push: they are what to rotate.
  const one = [{ secret: "s9", label: "cache", kind: "proxy password" }];
  act(() =>
    onReencrypt(ev({ phase: "done", at: 1 }, { subject: "", people: 0, secrets: 1, rotate: one, queued: true })),
  );
  expect(card).toHaveTextContent(/^Re-encrypted 1 secret · sent/);
  expect(card).toHaveTextContent("Whoever was just removed still has the versions they could read before.");
  expect(
    within(card)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["cache · proxy password"]);
  expect(useNotices.getState().items[0]?.title).toBe("1 secret re-encrypted before sending");
  // Re-encryption refused before the push: the reason, Retry, and no member-list line.
  act(() =>
    onReencrypt(
      ev(
        {
          phase: "failed",
          reason: "Only an admin or someone who can read cache (proxy password) can make this change",
        },
        { subject: "", people: 0, secrets: 0, rotate: [], queued: true },
      ),
    ),
  );
  expect(card).toHaveTextContent("Re-encryption not sent");
  expect(card).not.toHaveTextContent("member list");
  expect(useNotices.getState().items.find((n) => n.kind === "action")?.title).toBe(
    "Re-encryption not sent in the vault",
  );

  // An interrupted re-encryption's changes were put back: a notice, and no empty card.
  useNotices.setState({ items: [] });
  act(() => useReencrypt.setState({ byVault: {} }));
  act(() =>
    onReencrypt(ev({ phase: "done", at: 2 }, { subject: "", secrets: 0, rotate: [], queued: true, recovered: true })),
  );
  expect(screen.queryByRole("region", { name: "Re-encryption" })).toBeNull();
  expect(useNotices.getState().items.map((n) => n.title)).toEqual([
    "Recovered your unsynced changes after an interrupted re-encryption",
  ]);
  // Kept aside (the branch moved on): one action item, however many rounds report it.
  const kept = ev({ phase: "done", at: 3 }, { subject: "", secrets: 0, rotate: [], queued: true, kept_aside: true });
  act(() => onReencrypt(kept));
  act(() => onReencrypt(kept));
  expect(
    useNotices
      .getState()
      .items.filter((n) => n.title.startsWith("Some unsynced changes"))
      .map((n) => n.kind),
  ).toEqual(["action"]);
  expect(screen.queryByRole("region", { name: "Re-encryption" })).toBeNull();
  // A 0-secret Done that isn't only a recovery still replaces a Failed card.
  act(() => onReencrypt(ev({ phase: "failed", reason: "offline" })));
  act(() => onReencrypt(ev({ phase: "done", at: 4 }, { secrets: 0, rotate: [] })));
  expect(screen.getByRole("region", { name: "Re-encryption" })).not.toHaveTextContent("not pushed");
});

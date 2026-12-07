import { expect, it } from "vitest";
import type { SyncAttention, SyncStateDto, VaultSummaryDto } from "../../bindings";
import { footerRow } from "./syncRow";

const v = (state: SyncStateDto, attention: SyncAttention | null = null, over: Partial<VaultSummaryDto> = {}) =>
  ({
    id: "t1",
    name: "Platform team",
    remote: "git@git.example.com:p/v.git",
    role: "admin",
    state,
    unverified: 0,
    conflicts: 0,
    read_only: false,
    attention,
    joining: null,
    ready_to_send: 0,
    helper_sign_in: false,
    ...over,
  }) satisfies VaultSummaryDto;
const NOW = 1_000_000_000_000;
const at = (m: number) => NOW / 1000 - m * 60;

it("footer_row_shape_and_text_per_state", () => {
  const quiet = (s: SyncStateDto, o: { running?: boolean; lastAt?: number } = {}) => {
    const r = footerRow(v(s), { now: NOW, ...o });
    if (r.kind !== "quiet") throw new Error(`loud: ${r.title}`);
    return [r.dot, r.label, r.detail ?? null];
  };
  expect(quiet({ type: "UpToDate" }, { lastAt: at(2) })).toEqual(["ok", "Up to date", "2 min ago"]);
  expect(quiet({ type: "UpToDate" })).toEqual(["ok", "Up to date", null]);
  expect(quiet({ type: "UpToDate" }, { running: true })).toEqual(["sync", "Syncing…", "get, verify, send"]);
  expect(quiet({ type: "Offline", queued: 2 })).toEqual(["off", "Offline", "2 queued"]);
  expect(quiet({ type: "Behind", incoming: 3 })).toEqual(["behind", "3 incoming", "next sync"]);
  expect(quiet({ type: "PushFailed", reason: "remote ahead" })).toEqual(["fail", "Sending failed", "remote ahead"]);
  expect(quiet({ type: "LocalOnly" })).toEqual(["loc", "Local only", null]);
  expect(quiet({ type: "Paused" })).toEqual(["paused", "Paused", "edits wait on this computer"]);
  expect(quiet({ type: "NotSynced" })[1]).toBe("Not synced yet");
  const err = footerRow(v({ type: "UpToDate" }, { type: "Error", kind: "Net", message: "bad url" }), { now: NOW });
  expect(err).toMatchObject({
    kind: "quiet",
    dot: "fail",
    label: "Sync failed",
    detail: "bad url",
  });
});

it("loud_rows_carry_their_buttons", () => {
  const loud = (s: SyncStateDto, a: SyncAttention | null = null, role = "admin") => {
    const r = footerRow(v(s, a, { role: role as VaultSummaryDto["role"] }), {
      now: NOW,
    });
    if (r.kind !== "loud") throw new Error("quiet");
    return r;
  };
  expect(loud({ type: "WaitingForReview", unverified: 2 })).toMatchObject({
    tone: "warn",
    title: "2 unverified changes",
    detail: "Still using the trusted version",
    buttons: [{ id: "review", label: "Review" }],
  });
  expect(loud({ type: "Conflicts", paths: ["db-1"] })).toMatchObject({
    tone: "danger",
    title: "1 conflict",
    detail: "db-1 waits; the rest synced",
    buttons: [{ id: "resolve", label: "Resolve…" }],
  });
  expect(loud({ type: "HistoryRewritten" })).toMatchObject({
    tone: "danger",
    title: "The remote's history was rewritten",
    detail: "Nothing was applied or sent",
    buttons: [{ id: "whatnow", label: "What now?" }],
  });
  expect(
    loud({
      type: "LocalChangesRefused",
      count: 3,
      reason: "You no longer have write access to prod/",
    }),
  ).toMatchObject({
    tone: "warn",
    title: "3 of your changes weren't accepted",
    detail: "You no longer have write access to prod/",
    buttons: [
      { id: "details", label: "Details" },
      { id: "discard", label: "Discard…" },
    ],
  });
  expect(loud({ type: "UpToDate" }, { type: "SignIn" })).toMatchObject({
    tone: "warn",
    title: "Sign in to sync",
    buttons: [{ id: "signin", label: "Sync now" }],
  });
});

it("a_team_vaults_refused_changes_are_loud_and_open_the_sync_center", () => {
  const r = footerRow(v({ type: "ChangesRefused", refused: 2 }), { now: NOW });
  expect(r).toEqual({
    kind: "loud",
    tone: "warn",
    title: "2 changes refused",
    detail: "Nothing in your vault changed",
    buttons: [{ id: "refused", label: "Show" }],
  });
});

it("a_personal_vault_with_no_remote_warns_it_is_only_on_this_computer", () => {
  expect(footerRow(v({ type: "LocalOnly" }, null, { role: "owner", remote: null }), { now: NOW })).toEqual({
    kind: "loud",
    tone: "warn",
    title: "Only on this computer",
    detail: "Lose this computer and the vault is gone",
    buttons: [{ id: "backup", label: "Back up…" }],
  });
});

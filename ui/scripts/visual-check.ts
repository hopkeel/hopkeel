// App visual check (Task V, P86): renders each harness scene (visual.html?s=<scene>) in headless Chrome at its size,
// saves a PNG to ui/.visual-shots/, runs the layout checker (scripts/visual/check.js, shared with the board tool) on
// the live page and prints its findings. Exit 1 on any finding that is neither accepted nor expected.
//   bun scripts/visual-check.ts [scene...]   all M2 scenes, or the named ones (any harness scene)
//   bun scripts/visual-check.ts --selftest   every check fires on scripts/visual/selftest.html, and only there
// CHROME overrides the browser path; VQA_EVAL prints a JS expression's value from each scene (debugging).
// Drives Chrome over the DevTools protocol with Bun's own WebSocket, so it needs no dependency.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { createServer, type ViteDevServer } from "vite";

const UI = resolve(import.meta.dir, "..");
const OUT = join(UI, ".visual-shots");
const CHECK = readFileSync(join(import.meta.dir, "visual/check.js"), "utf8");
const SELFTEST = join(import.meta.dir, "visual/selftest.html");
const CHROME = process.env.CHROME ?? "/usr/bin/google-chrome";
const SEND_MS = 15_000;
/** Vite and Chrome must each be up within this, or the run fails saying which (it never hangs). */
const START_MS = 60_000;
/** How long a scene may keep moving before NOT AT REST names what still moves. */
const REST_MS = 10_000;

/** Scene name (the `?s=` value), window size, and an element to hold in :hover (forced through DevTools), or with
 * `pointer:` an element to move a real pointer over (script hover: a tooltip). */
/** Scenes that show keyboard focus: the headless page gets emulated window focus, so :focus-visible draws its ring.
 * Only these, so every other scene renders as before. */
const FOCUS = new Set(["edit-route"]);

const SCENES: [string, number, number, string?][] = [
  ["flyover-new", 1400, 820],
  ["flyover-new-min", 1400, 820],
  ["flyover-tunnels", 1400, 820],
  ["flyover-gone", 1400, 820],
  ["flyover-discard", 1400, 820],
  ["flyover-saving", 1400, 820],
  ["save-toasts", 1400, 820],
  ["connect-lost", 1400, 820],
  ["connect-retry", 1400, 820],
  ["connect-gaveup", 1400, 820],
  ["connect-lost-split", 1400, 820],
  ["connect-retry-split", 1400, 820],
  ["connect-gaveup-split", 1400, 820],
  // A stacked split's ~250 px pane: the overlay's actions are in view or scroll into it.
  ["connect-lost-stacked", 1400, 600],
  ["connect-gaveup-stacked", 1400, 600],
  ["xfer", 1400, 820],
  ["xfer-strip", 1400, 820],
  ["xfer-done", 1400, 820],
  ["xfer-cancel", 1400, 820],
  ["keys-rename", 1400, 820],
  ["keys-rename-hover", 1400, 820, ".rn"],
  ["keys-rename-edit", 1400, 820],
  ["keys-rename-error", 1400, 820],
  ["keys-menu", 1400, 820],
  ["clip-folder", 1400, 820],
  ["clip-host", 1400, 820],
  ["clip-host-over-menu", 1400, 820],
  ["clip-blank", 1400, 820],
  ["clip-status", 1400, 820],
  ["clip-refused", 1400, 820],
  ["hosts-long", 1400, 820],
  ["hosts-subfolders", 1400, 820],
  ["hosts-subfolders-grid", 1400, 820],
  ["status-run", 1400, 820],
  ["status-keys", 1400, 820],
  ["docker-logs", 1400, 820],
  ["notify-panel", 1400, 820],
  // The board is 640 wide; the window's minimum is 760, so the real bar needs that.
  ["notify-empty", 760, 420],
  ["fields", 1400, 820],
  // Task D: Docker images (P104) and the Disk usage card (P105).
  ["images-remote", 1400, 820],
  ["images-local", 1400, 820],
  ["images-rm", 1400, 820],
  ["images-prune", 1400, 820],
  ["images-cleanup", 1400, 820],
  ["images-empty", 1400, 820],
  ...["ok", "warn", "crit"].flatMap((l): [string, number, number][] => [
    [`disk-${l}-1`, 1400, 820],
    [`disk-${l}-5`, 1400, 820],
  ]),
  ["toasts", 1400, 820],
  // P92: overlays stay on whole pixels at an odd window size too (FRACTIONAL at more than one size).
  ["flyover-discard", 1367, 769],
  ["xfer", 1367, 769],
  ["connect-lost", 1367, 769],
  ["connect-retry-split", 1367, 769],
  ["toasts", 1367, 769],
  ["toasts", 1401, 821],
  // Task O: the real title bar with 14 tabs, the active one late: +N, never under the pill (TABSTRIP).
  ["tabs-overflow", 1400, 820],
  ["tabs-overflow-menu", 1400, 820],
  ["tabs-overflow", 1367, 769],
  ["tabs-overflow", 1024, 700],
  ["tabs-overflow", 900, 700],
  ["tabs-overflow", 760, 700],
  ["tabs-overflow-menu", 1367, 769],
  // Task M (A-09): a right-click's context menu on each kind of surface, at the pointer, on whole pixels.
  ["menu-host", 1400, 820],
  ["menu-folder", 1400, 820],
  // Bug 1 guard: never ready unless Rename's field still has focus once the menu has closed.
  ["menu-rename-folder", 1400, 820],
  ["menu-key", 1400, 820],
  ["menu-file", 1400, 820],
  ["menu-card", 1400, 820],
  ["menu-host", 1367, 769],
  // Task L: the local tab with Host Stats, Docker with containers, and Docker not installed or refused.
  ["local-tab-stats", 1400, 820],
  ["local-tab-docker", 1400, 820],
  ["local-tab-docker-missing", 1400, 820],
  ["local-tab-docker-denied", 1400, 820],
  ["local-tab-docker", 1367, 769],
  // Task E: the host editor's Environment, Route, Tunnels and one-time-code note, at 480 and 380 px flyovers.
  ...[
    "ed-env-table",
    "ed-env-dialog",
    "ed-env-paste",
    "ed-route-steps",
    "ed-route-inherited",
    "ed-tunnel-local",
    "ed-tunnel-remote",
    "ed-tunnel-socks",
    "ed-tunnel-error",
    "ed-totp-tip",
  ].flatMap((s): [string, number, number, string?][] => {
    const hover = s === "ed-totp-tip" ? "pointer:.info-tip" : undefined;
    return [
      [s, 1400, 820, hover],
      [`${s}-380`, 1400, 820, hover],
    ];
  }),
  // Task K: the shortcut list; the palette at rest under the pill (wide, odd and narrow windows) and mid-growth.
  ["settings-keys", 1400, 820],
  ["palette", 1400, 820],
  ["palette", 1367, 769],
  ["palette", 860, 700],
  ["palette-mid", 1400, 820],
  // Task T: the multi-line paste warning (normal, PROD; P92 at an odd size too), the text menu, Settings › Terminal.
  ["paste-ask", 1400, 820],
  ["paste-prod", 1400, 820],
  ["paste-ask", 1367, 769],
  ["paste-prod", 1367, 769],
  ["menu-term", 1400, 820],
  ["settings-terminal", 1400, 820],
  // Task 10b: add a team vault (A clone, B first sync, C https refused), create and its failure, the Vault tab, its
  // settings (admin, member), the remove confirm (with and without unsynced changes), and the Hosts nav's team section.
  ["vault-add-clone", 1400, 820],
  ["vault-add-stepper", 1400, 820],
  ["vault-add-https", 1400, 820],
  // UsabilityAutoAdd: added without asking (the steps ticked, no button), and the admins changed (Sam is new).
  ["vault-add-auto", 1400, 820],
  ["vault-add-changed", 1400, 820],
  ["vault-create", 1400, 820],
  ["vault-create-fail", 1400, 820],
  // T9 (FirstRunVaultFound, FirstRunNotMember, FirstRunTour): Create new at an address holding a team vault; a team
  // vault that doesn't list this computer; the tour's welcome, a step and "You're set".
  ["vault-create-found", 1400, 820],
  ["vault-not-member", 1400, 820],
  ["vault-tour-welcome", 1400, 820],
  ["vault-tour-step", 1400, 820],
  ["vault-tour-done", 1400, 820],
  ["vault-overview", 1400, 820],
  ["vault-settings-admin", 1400, 1000],
  ["vault-settings-member", 1400, 1000],
  ["vault-remove", 1400, 1000],
  ["vault-remove-clean", 1400, 1000],
  ["hosts-team", 1400, 820],
  // Task 11b: the footer in every state, the popover, the menus, the two destructive confirms, Settings › Vaults.
  ["sync-uptodate", 1400, 820],
  ["sync-syncing", 1400, 820],
  ["sync-offline", 1400, 820],
  ["sync-behind", 1400, 820],
  ["sync-pushfailed", 1400, 820],
  ["sync-untrusted", 1400, 820],
  ["sync-conflict", 1400, 820],
  // Task 18 (M3Conflicts): Resolve… opens the conflict flyover over Hosts, whole host and conflicts only.
  ["sync-conflict-resolve", 1400, 820],
  ["sync-conflict-only", 1400, 820],
  ["sync-paused", 1400, 820],
  ["sync-history", 1400, 820],
  ["sync-refused", 1400, 820],
  ["sync-signin", 1400, 820],
  ["sync-popover", 1400, 820],
  ["sync-popover-history", 1400, 820],
  ["sync-menu-row", 1400, 820],
  ["sync-menu-heading", 1400, 820],
  ["sync-confirm-push", 1400, 820],
  ["sync-confirm-discard", 1400, 820],
  ["sync-settings", 1400, 820],
  // Task 12 (M3PersonalRemote2): A add a remote, B the personal menu, C the menu once set, D refused, remove confirm.
  ["remote-add", 1400, 820],
  ["remote-menu", 1400, 820],
  ["remote-menu-set", 1400, 820],
  ["remote-fail", 1400, 820],
  ["remote-confirm", 1400, 820],
  ["reencrypt-running", 1400, 820],
  ["reencrypt-done", 1400, 820],
  ["reencrypt-failed", 1400, 820],
  // Task 14b (M3Members A–D, M3Invite 1–5b): Members & access for an admin and a member, a person's menu, Edit access,
  // Add person, the remove confirm, Invite… and its created code; Join pasted, waiting, declined and stopped; the
  // approve item and its confirm; the connect confirm and the no-host notice; Share my keys.
  ...[
    "members-admin",
    "members-member",
    "members-menu",
    "members-add",
    "members-remove",
    "members-invite",
    "members-invite-created",
    "join-paste",
    "join-waiting",
    "join-declined",
    "join-mismatch",
    "approve-item",
    "approve-confirm",
    "link-connect",
    "link-nohost",
    "share-keys",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  // Owner screenshot 2026-12-05: Join team vault empty, the flyover at 467 px in a 1198×1391 window.
  ["join-empty", 1198, 1391],
  // The footer hint in the narrowest (380 px) flyover.
  ["join-empty-380", 1400, 820],
  // New view (a dialog): its `.mono` Query field keeps the mono font (the scene throws, THROWN, if it does not), and
  // "In Personal" sits before Cancel, centred on the buttons. Import: the same "In <vault>" in its buttons row.
  ["view-new", 1400, 820],
  ["import-dialog", 1400, 820],
  // Task 15u (M3Devices A, B; M3Pairing both sides; M3Recovery 1–8): Settings › Devices, its menu, Revoke… and its
  // result, Rename…, Regenerate… and the show-once key; Add device found, wrong, expired and added; Pair this device's
  // code, reverse check, done and expired; recovery's question and confirm (online, offline); the recovered team
  // vault; Replace devices from key file (menu, flyover); the only-one-admin warning.
  ...[
    "devices-page",
    "devices-menu",
    "devices-revoke",
    "devices-revoked",
    "devices-rename",
    "devices-regen",
    "devices-regen-once",
    "devices-reset",
    "devices-undo",
    "devices-backups",
    "devices-backup-restore",
    "devices-backup-pick",
    "devices-restored",
    "pair-add",
    "pair-add-wrong",
    "pair-add-expired",
    "pair-added",
    "pair-new",
    // FirstRunStart, RestoreFromRepo 2–6 (T4): the start screen; restore's address, key, a recent device, progress, done.
    "firstrun-start",
    "restore-repo",
    "restore-key",
    "restore-recent",
    "restore-running",
    "restore-done",
    "pair-check",
    "pair-done",
    "pair-expired",
    "recover-ask",
    "recover-confirm",
    "recover-offline",
    "recovered-team",
    "members-replace-menu",
    "members-replace",
    "members-oneadmin",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  // M3Rotation: Credentials to rotate (open, half done), Rotate now's last step, the quiet sign-in retry that worked
  // and the one that didn't. The setup copy is in vault-add-clone and vault-create.
  ...["members-rotate", "members-rotate-done", "members-rotate-dialog", "connect-signin", "connect-signin-failed"].map(
    (s): [string, number, number] => [s, 1400, 820],
  ),
  // Task 15b UI (M3Nearby 1–7): the setting; Add device listening, a request received nearby, blocked, wrong code;
  // Pair this device offering and its reverse check; the invite waiting and the approve confirm; Join looking (5) and
  // its "ready" row (2b, drawn on Add device; only a requester learns a device is nearby).
  ...[
    "devices-nearby",
    "pair-add-nearby",
    "join-nearby-ready",
    "pair-add-nearby-found",
    "pair-new-nearby",
    "pair-check-nearby",
    "members-invite-nearby",
    "approve-confirm-nearby",
    "join-nearby",
    "pair-add-nearby-blocked",
    "pair-add-nearby-wrong",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  // Task 16 (M3Review A–C): Vault › Changes for an admin and its first card's ⋯ menu, one change's diff, and the
  // same list for a viewer of prod/ (Endorse greyed with its reason); an endorse queued behind another waiting change,
  // and a change too large for a vault (only View diff and Keep ignoring; Accept greyed elsewhere).
  ...["review-list", "review-menu", "review-diff", "review-viewer", "review-queued", "review-toolarge"].map(
    (s): [string, number, number] => [s, 1400, 820],
  ),
  // Task 17 (M3Summaries A–B): the notification panel after a sync (one row per change group, the security-relevant
  // count in amber) and Vault › Activity deep-linked to a group.
  ...["summary-notices", "summary-activity"].map((s): [string, number, number] => [s, 1400, 820]),
  // Task 19 (M3Signing): Settings › Security › Commit signing.
  ["signing-security", 1400, 820],
  // Task 20 (M3Sessions): Run on connect, the ask card, Save output… in the tab menu, Saving alone and in a split pane.
  ...["sess-run-on-connect", "sess-ask", "sess-ask-team", "sess-save-menu", "sess-saving", "sess-saving-split"].map(
    (s): [string, number, number] => [s, 1400, 820],
  ),
  // M3b G4/G5: remote desktop, tabs on top and on the left: Settings › Remote desktop, a server's folder signed out,
  // in, signing in and failing, an RDP tab connecting, connected (real Guacamole instructions drawn by the client),
  // reconnecting, ended by the server's own instruction, expired, restored, on a removed server, asking for credentials and with no server list, letterboxed VNC,
  // the capture hint, split view, and the Add server, password and one-time code flyovers.
  ...[
    "rd-settings",
    "rd-folder-out",
    "rd-folder-in",
    "rd-sso",
    "rd-folder-error",
    "rd-connecting",
    "rd-connected",
    "rd-reconnecting",
    "rd-ended",
    "rd-expired",
    "rd-split",
    "rd-restored",
    "rd-gone",
    "rd-credentials",
    "rd-list-failed",
    "rd-vnc",
    "rd-hint",
    "rd-details",
  ].flatMap((s): [string, number, number][] => [
    [s, 1400, 820],
    [`${s}-left`, 1400, 820],
  ]),
  // The remote desktop flyovers, tabs on top as the other flyover scenes (with tabs on the left, Hosts' own table is
  // squeezed behind a flyover at this width: an app-wide layout, not the flyover's).
  ...["rd-add", "rd-password", "rd-code"].map((s): [string, number, number] => [s, 1400, 820]),
  // M3b G8: adding a server (board GuacSignIn): its password step, single sign-on, then the one-time code.
  ...["rd-add-password", "rd-add-sso", "rd-add-code"].map((s): [string, number, number] => [s, 1400, 820]),
  // Task 21 (M3Sessions): highlights in the terminal, Settings › Highlighting, a finished command in another tab
  // (tick and toast), progress on tabs (percent and elapsed), the busy tab's hover card; tabs on top and on the left.
  ...[
    "task-highlights",
    "task-osc",
    "task-settings",
    "task-finished",
    "task-finished-left",
    "task-progress",
    "task-progress-left",
    "task-progress-split",
    "task-progress-split-left",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  ["task-hover", 1400, 820, "pointer:.tab-wrap[data-prog] [role=tab]"],
  ["task-hover-left", 1400, 820, "pointer:.lb-wrap[data-prog] .lb-row"],
  ["task-hover-elapsed", 1400, 820, "pointer:.tab-wrap:not([data-prog]):has(.tab-task) [role=tab]"],
  // Owner R1 (OwnerTabs, OwnerVaultTab): the vault tab with Hosts and Keychain fixed beside it, its menu; the left bar
  // expanded, grouped by vault, collapsed and peeking; Settings › Appearance › Tabs; the strip's menu; the Keychain.
  ...[
    "owner-top",
    "owner-vault-menu",
    "owner-left",
    "owner-left-grouped",
    "owner-left-collapsed",
    "owner-left-collapsed-grouped",
    "owner-settings-tabs",
    "owner-strip-menu",
    "owner-keychain",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  ["owner-left-peek", 1400, 820, "pointer:.lbar"],
  // Owner R2 (OwnerVaultFocus): D2 the first-secret confirm, E Ready to send, F changes came in, I1/I2 Vault settings
  // (admin, member), I2 the Keychain's greyed New key, the credential-helper sign-in, G2 Ctrl+K's other vaults.
  ...[
    "owner-r2-first-secret",
    "owner-r2-ready",
    "owner-r2-came-in",
    "owner-r2-settings",
    "owner-r2-settings-member",
    // R02 (board UsabilitySignIn): Signs in as, named by the server for a token.
    "owner-r2-signs-in-as",
    "owner-r2-signs-in-as-helper",
    "owner-r2-helper",
    "owner-r2-palette",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  // Owner 2026-11-23 (M3SyncCenter): one scene per board frame; the pointer on the third Accept fills the line; 12
  // changes scrolled to the bottom keep Accept all in view, also at 900 px.
  ...[
    "owner-sc-all",
    "owner-sc-send",
    "owner-sc-diff",
    "owner-sc-sent",
    "owner-sc-came-in",
    "owner-sc-many",
    "owner-sc-problem",
    ...["Protected", "NoWrite", "ForcePush", "PushRule", "TooLarge", "Other"].map((k) => `owner-sc-refused-${k}`),
    // R02: the account line for a token the server didn't name, an SSH key with its fingerprint, the SSH agent, and
    // git's credential helper the server named.
    ...["unknown", "ssh", "agent", "helper"].map((h) => `owner-sc-refused-Protected-${h}`),
    "owner-sc-header",
    "owner-sc-edit",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  ["simple-members", 1400, 820],
  ["simple-member-menu", 1400, 820],
  ["simple-sync-refused", 1400, 820],
  ["simple-remove-refused", 1400, 820],
  ["simple-rotate", 1400, 820],
  ["simple-settings", 1400, 820],
  ["simple-folder-access", 1400, 820],
  // Edit everywhere (owner, 2026-12-05): the tab menu's edit group on top and in the left bar; the route card with
  // its first pencil focused from the keyboard (ArrowDown from the tab).
  ...["edit-tab-menu", "edit-tab-menu-left", "edit-route"].map((s): [string, number, number] => [s, 1400, 820]),
  // Menus and edit actions round 2 (owner, 2026-12-05): the menu of a tab that isn't active, opened while the active
  // tab's was; the route card while connecting through a jump host (the destination's pencil on the status line); the
  // rail's Host, Login and Route cards with their pencils in sight.
  ["edit-tab-menu-inactive", 1400, 820],
  ["edit-route-connecting", 1400, 820, "pointer:.tab-wrap[data-active=true] [role=tab]"],
  ["edit-rail", 1400, 820, ".rail .rcard:first-child"],
  ["owner-sc-accept", 1400, 820, "pointer:.sc-row:nth-child(3) .sc-go"],
  ["owner-sc-many-narrow", 900, 700],
  // Owner R3 (OwnerCopyMove): A the folder menu, B the picker, C the confirm, D1 the result line, D2 Ready to send in
  // the team vault, E a refusal in the picker, F an identity still used here, copied with the reason.
  // Review round 1: an unfinished move in the footer (Finish / Keep both).
  ...[
    "owner-r3-a",
    "owner-r3-b",
    "owner-r3-c",
    "owner-r3-d1",
    "owner-r3-d2",
    "owner-r3-e",
    "owner-r3-f",
    "owner-r3-unfinished",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  // Owner R4 (OwnerTabs, split across vaults): picks and the tray (left, top), layouts with a fifth pick refused and a
  // saved one, the sketch, three sessions from two vaults (left, top), a tab dragged onto a pane's edge (left, top).
  ...[
    "owner-r4-pick",
    "owner-r4-layouts",
    "owner-r4-sketch",
    "owner-r4-reshape",
    "owner-r4-three",
    "owner-r4-top-pick",
    "owner-r4-top-three",
    "owner-r4-top-drag",
  ].map((s): [string, number, number] => [s, 1400, 820]),
  ["owner-top", 900, 700],
  ["owner-left", 1024, 700],
];

/** Scenes that hold a frame mid-transition: no wait for motion to end, and FRACTIONAL is exempt (it binds at rest). */
const MID = new Set(["palette-mid"]);
/**
 * In the page: waits until no finite animation or transition runs (spinners and pulses loop forever, so they are left
 * out), re-checking on every transitionend, animationend, their cancels and each animation's finish (an element
 * removed mid-transition fires no end), up to `ms`. Resolves to the elements still moving: empty means at rest.
 */
const atRest = (ms: number) => `(async () => {
  const moving = () => document.getAnimations().filter(
    (a) => a.playState === "running" && a.effect?.getTiming().iterations !== Infinity);
  const name = (a) => {
    const t = a.effect?.target;
    if (!(t instanceof Element)) return "an animation with no element";
    const cls = typeof t.className === "string" && t.className.trim() ? "." + t.className.trim().split(/\\s+/).join(".") : "";
    return (t.localName + (t.id ? "#" + t.id : "") + cls).slice(0, 80) + (a.effect.pseudoElement ?? "");
  };
  const events = ["transitionend", "transitioncancel", "animationend", "animationcancel"];
  const end = Date.now() + ${ms};
  for (let m = moving(); m.length; m = moving()) {
    const left = end - Date.now();
    if (left <= 0) return [...new Set(m.map(name))];
    await new Promise((res) => {
      const done = () => {
        clearTimeout(timer);
        events.forEach((e) => document.removeEventListener(e, done, true));
        res();
      };
      const timer = setTimeout(done, left);
      events.forEach((e) => document.addEventListener(e, done, true));
      m.forEach((a) => a.finished.then(done, done));
    });
  }
  return [];
})()`;

/** Findings looked at and kept on purpose (Task V report): printed, but they do not fail the run. */
const ACCEPTED: [RegExp, string][] = [
  [/^WRAP: span\.irow-label /, "the flyover's label column is 100 px by design (hosts.css .flyover .irow)"],
  [/^WRAP: td\.mono\.ht-route /, "a route wraps at its hop separators when the flyover narrows the list"],
  [
    /^WRAP: button\.fr-choice[. ]/,
    "a first-run choice is a title over its sentence, as the FirstRunStart board draws it",
  ],
];
/** Real findings another task owns: printed, not failing until that task lands; then delete the entry. */
const EXPECTED: [RegExp, string][] = [];

/** The selftest fixture's must-fire and must-not-fire findings. */
const MUST = [
  'WRAP: button "Change passphrase"',
  "OVERFLOW: div",
  'OVERLAP: button "One"',
  'TITLEBAR: button[role=tab] "B"',
  "CLASH: span.ht-w.on",
  'short text "482 913"',
  'CLIP: button "Cut"',
  'CLIP: div "bare text cut"',
  'HSCROLL: div "Sideways"',
  'SQUEEZED: div "squeezed list"',
  'FRACTIONAL: div[role=dialog] "frac dialog"',
  'FIELDH: select "tall pick"',
  'UNREACHABLE: button "Cut off"',
  'UNREACHABLE: button "Held by transform"',
  'TABSTRIP: button[role=tab] "Too close"',
  'TABSTRIP: button[role=tab] "Clipped tab"',
  'TABSTRIP: button[role=tab] "Squeezed"',
  'TABSTRIP: button[role=tab] "Scrolled strip"',
];
const MUST_NOT = [
  'OVERLAP: button "Row"',
  'FRACTIONAL: div[role=dialog] "whole dialog"',
  'FIELDH: select "even pick"',
  'UNREACHABLE: button "Scrolled to"',
  'CLIP: span "ellipsis',
  'CLIP: button "Scrolls"',
  'TABSTRIP: button[role=tab] "Clear"',
  'TABSTRIP: button[role=tab] "At max"',
  "VSCROLL",
];

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const withTimeout = <T>(p: Promise<T>, ms: number, what: string) =>
  Promise.race([
    p,
    sleep(ms).then((): never => {
      throw new Error(`${what}: no answer in ${ms / 1000} s`);
    }),
  ]);

// Everything started here is torn down once, on any exit path (success, error, Ctrl+C, kill).
let vite: ViteDevServer | null = null;
let chrome: ReturnType<typeof Bun.spawn> | null = null;
let ws: WebSocket | null = null;
let profile: string | null = null;
let cleaned = false;
/** Each scene with findings and its finding lines: printed again at the end, and on a crash part-way. */
const failures: [string, string[]][] = [];
function printFailures() {
  if (!failures.length) return;
  console.log(`scenes with findings (${failures.length}):`);
  for (const [scene, lines] of failures) console.log(`  ${scene}\n${lines.map((l) => `    ${l}`).join("\n")}`);
}
async function cleanup() {
  if (cleaned) return;
  cleaned = true;
  ws?.close();
  chrome?.kill();
  // Chrome writes to its profile until it has exited: wait (briefly) before removing it.
  if (chrome) await Promise.race([chrome.exited, sleep(5000)]);
  await vite?.close().catch(() => {});
  // Chrome's helper processes can outlive it by a moment and write again: retry until the profile stays gone.
  for (let i = 0; i < 10; i++) {
    if (!profile || !existsSync(profile)) break;
    rmSync(profile, { recursive: true, force: true });
    await sleep(200);
  }
}
const onSignal = () => void cleanup().finally(() => process.exit(130));
/** Ours only: Vite adds its own SIGTERM handler, which exits 0 before Chrome and the profile are gone. */
const ownSignals = () => {
  for (const sig of ["SIGINT", "SIGTERM"] as const) {
    process.removeAllListeners(sig);
    process.on(sig, onSignal);
  }
};
ownSignals();

type Reply = { result?: Record<string, unknown>; error?: { message: string } };

async function main(): Promise<number> {
  if (!existsSync(CHROME)) throw new Error(`Chrome not found at ${CHROME}; set CHROME=/path/to/chrome`);
  const selftest = process.argv.includes("--selftest");
  const want = process.argv.slice(2).filter((a) => !a.startsWith("--"));
  // Named scenes keep their size; any other harness scene runs at 1400x820.
  const scenes = want.length
    ? want.map((w): [string, number, number, string?] => SCENES.find(([s]) => s === w) ?? [w, 1400, 820])
    : SCENES;
  mkdirSync(OUT, { recursive: true });

  let base = "";
  if (!selftest) {
    // One deadline for create and listen together.
    const start = async () => {
      vite = await createServer({
        root: UI,
        logLevel: "error",
        server: { port: 1430, strictPort: false },
      });
      await vite.listen();
    };
    await withTimeout(start(), START_MS, "Vite dev server start");
    ownSignals();
    base = vite?.resolvedUrls?.local[0] ?? "http://localhost:1430/";
  }

  profile = mkdtempSync(join(tmpdir(), "hopkeel-vqa-"));
  const flags = [
    "--headless=new",
    "--disable-gpu",
    "--hide-scrollbars",
    "--no-first-run",
    "--no-default-browser-check",
  ];
  chrome = Bun.spawn([CHROME, ...flags, `--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank"], {
    stdout: "ignore",
    stderr: "ignore",
  });
  let port = "";
  for (const end = Date.now() + START_MS; Date.now() < end && !port;) {
    await sleep(100);
    try {
      port = readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0] ?? "";
    } catch {
      // not written yet
    }
  }
  if (!port) throw new Error(`Chrome (${CHROME}) did not open its DevTools port within ${START_MS / 1000} s`);
  const list = await withTimeout(fetch(`http://127.0.0.1:${port}/json/list`), SEND_MS, "DevTools target list");
  const targets = (await list.json()) as {
    type: string;
    webSocketDebuggerUrl: string;
  }[];
  const page = targets.find((t) => t.type === "page");
  if (!page) throw new Error("no Chrome page target");
  const sock = new WebSocket(page.webSocketDebuggerUrl);
  ws = sock;
  await withTimeout(new Promise((r) => sock.addEventListener("open", r, { once: true })), SEND_MS, "DevTools socket");

  let seq = 0;
  const waiting = new Map<number, (v: Reply) => void>();
  // Uncaught page errors of the current scene: a crashed panel can otherwise look clean.
  let thrown: string[] = [];
  sock.addEventListener("message", (e) => {
    const m = JSON.parse(String(e.data)) as Reply & {
      id?: number;
      method?: string;
      params?: {
        exceptionDetails?: {
          text?: string;
          exception?: { description?: string };
        };
      };
    };
    if (m.id !== undefined) waiting.get(m.id)?.(m);
    const x = m.method === "Runtime.exceptionThrown" ? m.params?.exceptionDetails : undefined;
    if (x) thrown.push(`${x.text ?? ""} ${x.exception?.description?.split("\n")[0] ?? ""}`.trim());
  });
  const send = async (method: string, params: Record<string, unknown> = {}) => {
    const id = ++seq;
    sock.send(JSON.stringify({ id, method, params }));
    const m = await withTimeout(new Promise<Reply>((r) => waiting.set(id, r)), SEND_MS, method).finally(() =>
      waiting.delete(id),
    );
    if (m.error) throw new Error(`${method}: ${m.error.message}`);
    return m.result ?? {};
  };
  const evaluate = async (expression: string) => {
    const r = await send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
    });
    return (r.result as { value?: unknown } | undefined)?.value;
  };
  const until = async (expression: string, ms: number) => {
    for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) if (await evaluate(expression)) return true;
    return false;
  };
  /** Runs the checker on the page; null when it never wrote its findings. */
  const check = async () => {
    await evaluate(CHECK);
    if (!(await until("!!document.getElementById('vqa')", 5000))) return null;
    return String(await evaluate("document.getElementById('vqa').textContent"))
      .split("\n")
      .slice(1);
  };

  await send("Runtime.enable");
  await send("DOM.enable");
  await send("CSS.enable");

  if (selftest) {
    await send("Emulation.setDeviceMetricsOverride", {
      width: 400,
      height: 300,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await send("Page.navigate", { url: pathToFileURL(SELFTEST).href });
    await until("document.readyState === 'complete'", 5000);
    const res = (await check()) ?? ["checker did not run"];
    // VSCROLL needs the page scrolled, which would shift every other fixture: a second pass, scrolled by 1 px.
    await evaluate("document.getElementById('vqa').remove(); scrollTo(0, 1)");
    const scrolled = (await check()) ?? ["checker did not run"];
    const missing = MUST.filter((k) => !res.some((l) => l.includes(k)));
    const extra = MUST_NOT.filter((k) => res.some((l) => l.includes(k)));
    if (!scrolled.some((l) => l.startsWith("VSCROLL: document"))) missing.push("VSCROLL: document (scrolled pass)");
    for (const k of missing) console.log(`selftest FAIL: no ${k}`);
    for (const k of extra) console.log(`selftest FAIL: flagged ${k}`);
    if (missing.length || extra.length) console.log(res.map((l) => `  ${l}`).join("\n"));
    // The at-rest wait names what still moves, and comes back empty once it stops.
    await evaluate(
      "document.body.insertAdjacentHTML('beforeend', '<div id=\"vqa-busy\"></div>');" +
        "document.getElementById('vqa-busy').animate([{ opacity: 1 }, { opacity: 0.5 }], 60000)",
    );
    const busy = (await evaluate(atRest(300))) as string[];
    await evaluate("document.getAnimations().forEach((a) => a.cancel())");
    const still = (await evaluate(atRest(300))) as string[];
    const restOk = busy.join() === "div#vqa-busy" && still.length === 0;
    if (!restOk) console.log(`selftest FAIL: at-rest wait gave ${JSON.stringify(busy)} then ${JSON.stringify(still)}`);
    if (!missing.length && !extra.length && restOk) console.log("selftest OK");
    return missing.length || extra.length || !restOk ? 1 : 0;
  }

  // Warm-up: Vite's first load optimizes dependencies and may reload the page, which can outlast a scene's wait.
  await send("Page.navigate", { url: `${base}visual.html?s=hosts` });
  if (!(await until("document.documentElement.dataset.visualReady === '1'", 90_000)))
    throw new Error("the harness never became ready (visual.html?s=hosts) within 90 s");
  let failed = 0;
  for (const [scene, width, height, hover] of scenes) {
    await send("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 1,
      mobile: false,
    });
    // Each scene starts from empty storage: saved tabs and settings from the scene before would be restored. Leave the
    // page first, since it saves its tabs as it unloads.
    await send("Page.navigate", { url: "about:blank" });
    await until("location.href === 'about:blank' && document.readyState === 'complete'", 5000);
    await send("Storage.clearDataForOrigin", {
      origin: new URL(base).origin,
      storageTypes: "all",
    });
    await send("Emulation.setFocusEmulationEnabled", { enabled: FOCUS.has(scene) });
    await send("Page.navigate", { url: `${base}visual.html?s=${scene}` });
    thrown = [];
    const ready = await until("document.documentElement.dataset.visualReady === '1'", 20_000);
    if (hover?.startsWith("pointer:")) {
      // A real (trusted) pointer over the element, for UI that opens on hover in script (a tooltip), not only CSS.
      const sel = JSON.stringify(hover.slice("pointer:".length));
      const at = await evaluate(
        `(() => { const r = document.querySelector(${sel})?.getBoundingClientRect(); return r ? [r.left + r.width / 2, r.top + r.height / 2] : null; })()`,
      );
      if (Array.isArray(at))
        await send("Input.dispatchMouseEvent", {
          type: "mouseMoved",
          x: at[0],
          y: at[1],
        });
    } else if (hover) {
      const { root } = (await send("DOM.getDocument")) as {
        root: { nodeId: number };
      };
      const q = (await send("DOM.querySelector", {
        nodeId: root.nodeId,
        selector: hover,
      })) as { nodeId: number };
      if (q.nodeId)
        await send("CSS.forcePseudoState", {
          nodeId: q.nodeId,
          forcedPseudoClasses: ["hover"],
        });
    }
    await sleep(600); // the docker poll settles
    // A mid-transition scene holds its own frame (paused animations); FRACTIONAL is exempt for it below.
    const rest = MID.has(scene) ? [] : await evaluate(atRest(REST_MS));
    const moving = Array.isArray(rest) ? rest.map(String) : ["the at-rest check gave no answer"];
    // The checker's root is #root by default; portaled dialogs and menus live beside it, so check the whole body.
    // An open modal marks the rest of the page aria-hidden, which the checker reads as decoration and skips: unmark
    // what holds controls (decoration never does; no visual change) so the page under a dialog is checked too.
    await evaluate(
      "document.body.dataset.vqaRoot = ''; document.getElementById('vqa')?.remove();" +
        "document.querySelectorAll('[aria-hidden=true]').forEach((e) => " +
        "e.querySelector('button,input,select,textarea,a[href],[tabindex]') && e.removeAttribute('aria-hidden'))",
    );
    const res = (await check()) ?? ["NO CHECK: the checker wrote no findings within 5 s"];
    if (process.env.VQA_EVAL) console.log(await evaluate(process.env.VQA_EVAL));
    const shot = await send("Page.captureScreenshot", { format: "png" });
    const png = join(OUT, width === 1400 && height === 820 ? `${scene}.png` : `${scene}@${width}x${height}.png`);
    await Bun.write(png, Buffer.from(String(shot.data), "base64"));
    // The real pointer must not stay over the next scene.
    if (hover?.startsWith("pointer:"))
      await send("Input.dispatchMouseEvent", {
        type: "mouseMoved",
        x: 0,
        y: 0,
      });
    const crashed = Number(await evaluate("document.querySelectorAll('.panel-error').length"));
    // The harness names what it was still waiting for (`when` in src/visual/m2.tsx).
    const waitingFor = ready ? "" : String(await evaluate("document.documentElement.dataset.visualWaiting ?? ''"));
    const lines = [
      ...(ready
        ? []
        : [`NOT READY: the scene never set data-visual-ready${waitingFor ? `, waiting for ${waitingFor}` : ""}`]),
      ...(moving.length ? [`NOT AT REST: still moving after ${REST_MS / 1000} s: ${moving.join(", ")}`] : []),
      ...thrown.map((t) => `THROWN: ${t}`),
      ...(crashed ? [`CRASHED: ${crashed} panel error boundary shown`] : []),
      ...res
        .filter((l) => l !== "CLEAN")
        .map((l) => {
          const ok =
            ACCEPTED.find(([re]) => re.test(l))?.[1] ??
            (MID.has(scene) && l.startsWith("FRACTIONAL: ") ? "mid-transition frame, not at rest" : undefined);
          const owed = EXPECTED.find(([re]) => re.test(l))?.[1];
          return ok ? `accepted (${ok}): ${l}` : owed ? `expected (${owed}): ${l}` : l;
        }),
    ];
    if (!lines.every((l) => l.startsWith("accepted ") || l.startsWith("expected "))) {
      failed++;
      failures.push([`${scene} (${width}x${height})`, lines]);
    }
    console.log(
      `== ${scene} (${width}x${height})\n${(lines.length ? lines : ["CLEAN"]).map((l) => `  ${l}`).join("\n")}`,
    );
    console.log(`  png: ${png}`);
  }
  printFailures();
  console.log(failed ? `${failed} of ${scenes.length} scenes have findings` : `all ${scenes.length} scenes clean`);
  return failed ? 1 : 0;
}

let code = 1;
try {
  code = await main();
} catch (e) {
  console.error(`visual-check: ${e instanceof Error ? e.message : String(e)}`);
  printFailures();
} finally {
  await cleanup();
}
process.exit(code);

import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import type { HostSummary, SignInNote } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { ConnectLayer } from "./ConnectLayer";

const HOST: HostSummary = {
  id: "h-gpu",
  label: "ARIA-PROD-MI300x1-192GB-ATL1",
  hostname: "10.0.4.12",
  folder: [],
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "t1",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: true,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};

function Layer({ id }: { id: string }) {
  const s = useSessions((x) => x.sessions[id]);
  return s ? <ConnectLayer id={id} s={s} /> : null;
}
const note = (id: string, data: SignInNote) =>
  act(() => useSessions.getState().applyEvent(id, { type: "SignIn", data }));

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [HOST] });
});

it("says, quietly, that a refused saved password was fetched again and worked", () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, HOST.label);
  render(<Layer id={id} />);
  note(id, { type: "Refused", kind: "Password" });
  note(id, { type: "Retried", vault: "ARIA Team Vault" });
  note(id, { type: "Connected" });
  expect(screen.getByRole("heading", { name: `Connecting to ${HOST.label}` })).toBeInTheDocument();
  const lines = screen.getAllByRole("listitem").map((l) => l.textContent);
  expect(lines).toEqual(
    expect.arrayContaining([
      "Sign-in was refused with the saved password.",
      "It was changed recently, so Hopkeel got the latest from ARIA Team Vault and tried again.",
      "Connected.",
    ]),
  );
  // A new attempt starts with no lines.
  act(() => useSessions.getState().reconnect(id));
  expect(screen.queryByText("Connected.")).toBeNull();
});

it("when the retry also fails, names who changed it and when, with the log and Try again", async () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, HOST.label);
  const at = Math.floor(Date.now() / 1000) - 5 * 60;
  render(<Layer id={id} />);
  note(id, { type: "Refused", kind: "Password" });
  note(id, { type: "Retried", vault: "ARIA Team Vault" });
  note(id, { type: "StillRefused", host: HOST.label, kind: "Password", by: "Priya", at });
  act(() =>
    useSessions.getState().applyEvent(id, {
      type: "Progress",
      data: { hop_index: 0, label: HOST.label, state: { type: "Failed", data: "authentication failed" } },
    }),
  );
  act(() =>
    useSessions.getState().fail(id, {
      kind: "AuthFailed",
      message: `authentication failed for ${HOST.label}: server offers: password`,
    }),
  );
  expect(screen.getByRole("heading", { name: `Couldn't sign in to ${HOST.label}` })).toBeInTheDocument();
  expect(
    screen.getByText("Priya changed the password 5 minutes ago and you have that change. The server still refuses it."),
  ).toBeInTheDocument();
  expect(screen.getByText("Check with Priya that the server was updated.")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Connection log" }));
  expect(useSessions.getState().sessions[id]?.logOpen).toBe(true);
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(useSessions.getState().sessions[id]?.state).toBe("connecting");
});

it("a refusal with no one to name keeps the usual failure", () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, HOST.label);
  render(<Layer id={id} />);
  note(id, { type: "Refused", kind: "Key" });
  act(() =>
    useSessions.getState().applyEvent(id, {
      type: "Progress",
      data: { hop_index: 0, label: HOST.label, state: { type: "Failed", data: "authentication failed" } },
    }),
  );
  act(() => useSessions.getState().fail(id, { kind: "AuthFailed", message: "authentication failed" }));
  expect(screen.queryByRole("heading", { name: /Couldn't sign in/ })).toBeNull();
  expect(screen.getByText("Sign-in was refused with the saved key.")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
});

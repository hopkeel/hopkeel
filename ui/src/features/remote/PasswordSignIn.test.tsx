import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { GuacField } from "../../bindings";

const cmd = vi.hoisted(() => ({ guacSignIn: vi.fn(), guacConnections: vi.fn(async () => []) }));
vi.mock("../../bindings", () => ({ commands: cmd, GUAC_EVENT: "guac" }));
import { PasswordSignIn } from "./PasswordSignIn";
import { useRemote } from "./store";

const USER: GuacField = { name: "username", kind: { kind: "Username" } };
const PASS: GuacField = { name: "password", kind: { kind: "Password" } };
const CODE: GuacField = { name: "guac-totp", kind: { kind: "Code" } };

beforeEach(() => {
  vi.clearAllMocks();
  useRemote.setState({
    servers: [
      {
        id: "srv",
        name: "Work desktops",
        url: "https://desktops.example/",
        stay_signed_in: false,
        can_stay_signed_in: true,
        clipboard: "Off",
        state: { kind: "SignedOut" },
      },
    ],
    signInError: {},
    conns: {},
  });
});

const fill = async () => {
  await userEvent.type(screen.getByLabelText("Username"), "ben");
  await userEvent.type(screen.getByLabelText("Password"), "s3cret");
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
};

it("signs in with a username and password, and closes", async () => {
  cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
  const done = vi.fn();
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={done} />);
  expect(screen.getByRole("dialog", { name: "Sign in to Work desktops" })).toBeInTheDocument();
  await fill();
  expect(cmd.guacSignIn).toHaveBeenCalledWith("srv", [
    { name: "username", value: "ben" },
    { name: "password", value: "s3cret" },
  ]);
  expect(done).toHaveBeenCalled();
  expect(useRemote.getState().servers[0]?.state).toEqual({ kind: "SignedIn", username: "ben" });
});

it("asks for the one-time code next, sending the first answers again with it", async () => {
  cmd.guacSignIn
    .mockResolvedValueOnce({ kind: "Needs", fields: [CODE] })
    .mockResolvedValueOnce({ kind: "SignedIn", username: "ben" });
  const done = vi.fn();
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={done} />);
  await fill();
  const code = await screen.findByLabelText("One-time code");
  expect(screen.queryByLabelText("Password")).toBeNull();
  // Step 2 of the board: for this user, at this server.
  expect(screen.getByRole("dialog", { name: "Enter your one-time code" })).toHaveTextContent("Step 2 of 2");
  expect(
    screen.getByText(
      (_, el) =>
        el?.tagName === "P" &&
        el.textContent === "desktops.example asks for the 6-digit code from your authenticator app for ben.",
    ),
  ).toBeInTheDocument();
  // The code step has no password: its note speaks of the code.
  expect(
    screen.getByText("The sign-in token stays in Hopkeel's memory and ends when you lock, quit or sign out."),
  ).toBeInTheDocument();
  expect(screen.queryByText(/Your password goes/)).toBeNull();
  await userEvent.type(code, "123456");
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(cmd.guacSignIn).toHaveBeenLastCalledWith("srv", [
    { name: "username", value: "ben" },
    { name: "password", value: "s3cret" },
    { name: "guac-totp", value: "123456" },
  ]);
  expect(done).toHaveBeenCalled();
});

it("a refused sign-in says so in plain words and clears the password", async () => {
  cmd.guacSignIn.mockRejectedValue({ kind: "AuthFailed", message: "The username or password is wrong", details: null });
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={() => {}} />);
  await fill();
  expect(await screen.findByRole("alert")).toHaveTextContent("The username or password is wrong");
  expect(screen.getByLabelText("Username")).toHaveValue("ben");
  expect(screen.getByLabelText("Password")).toHaveValue("");
});

it("a refused one-time code clears only the code; the first answers are kept for the retry (review M8)", async () => {
  cmd.guacSignIn
    .mockResolvedValueOnce({ kind: "Needs", fields: [CODE] })
    .mockRejectedValueOnce({ kind: "AuthFailed", message: "That code is wrong", details: null })
    .mockResolvedValueOnce({ kind: "SignedIn", username: "ben" });
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={() => {}} />);
  await fill();
  await userEvent.type(await screen.findByLabelText("One-time code"), "111111");
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("That code is wrong");
  expect(screen.getByLabelText("One-time code")).toHaveValue("");
  await userEvent.type(screen.getByLabelText("One-time code"), "222222");
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(cmd.guacSignIn).toHaveBeenLastCalledWith("srv", [
    { name: "username", value: "ben" },
    { name: "password", value: "s3cret" },
    { name: "guac-totp", value: "222222" },
  ]);
});

it("a code the server wants set up first is explained, not asked for", async () => {
  cmd.guacSignIn.mockResolvedValue({
    kind: "Needs",
    fields: [{ name: "guac-totp", kind: { kind: "Enrol", digits: 6, period: 30, issuer: null } }],
  });
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={() => {}} />);
  await fill();
  expect(await screen.findByRole("alert")).toHaveTextContent(/set up a one-time code/i);
  expect(screen.queryByLabelText("One-time code")).toBeNull();
  // Sign-in can't go on here, so the password isn't kept (review 9).
  expect(screen.getByLabelText("Password")).toHaveValue("");
});

it("Cancel works while a round is out, and its late answer is dropped (review I2)", async () => {
  let answer: (v: unknown) => void = () => {};
  cmd.guacSignIn.mockReturnValueOnce(new Promise((r) => (answer = r)));
  const done = vi.fn();
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={done} />);
  await fill();
  expect(screen.getByRole("status")).toHaveTextContent("Signing in");
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(done).toHaveBeenCalledTimes(1);
  await act(async () => answer({ kind: "SignedIn", username: "ben" }));
  expect(done).toHaveBeenCalledTimes(1);
});

it("the password never leaves the form: nothing of it is in the store", async () => {
  cmd.guacSignIn.mockResolvedValue({ kind: "SignedIn", username: "ben" });
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={() => {}} />);
  await fill();
  expect(JSON.stringify(useRemote.getState())).not.toContain("s3cret");
});

it("Back from the code returns to the first step with its answers, the code dropped", async () => {
  cmd.guacSignIn.mockResolvedValueOnce({ kind: "Needs", fields: [CODE] });
  render(<PasswordSignIn serverId="srv" fields={[USER, PASS]} onClose={() => {}} />);
  await fill();
  await userEvent.type(await screen.findByLabelText("One-time code"), "123");
  await userEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(screen.getByLabelText("Username")).toHaveValue("ben");
  expect(screen.getByLabelText("Password")).toHaveValue("s3cret");
  cmd.guacSignIn.mockResolvedValueOnce({ kind: "Needs", fields: [CODE] });
  await userEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect(await screen.findByLabelText("One-time code")).toHaveValue("");
});

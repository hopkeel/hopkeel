import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";
import { AuthPromptDialog } from "./AuthPromptDialog";
import { HostKeyDialog, MismatchPanel } from "./HostKeyDialog";

const info = {
  hop: "jump-db",
  host: "10.20.0.9",
  port: 22,
  fingerprint: "SHA256:abc123",
  randomart: "+--[ED25519]--+",
};

test("HostKeyDialog default focus is Cancel and shows fingerprint", async () => {
  render(<HostKeyDialog info={info} onChoose={() => {}} />);
  expect(screen.getByText("SHA256:abc123")).toBeInTheDocument();
  expect(await screen.findByRole("button", { name: "Cancel" })).toHaveFocus();
});

test("HostKeyDialog Trust and save sends AcceptAndSave", async () => {
  const onChoose = vi.fn();
  render(<HostKeyDialog info={info} onChoose={onChoose} />);
  await userEvent.click(screen.getByRole("button", { name: "Trust and save" }));
  expect(onChoose).toHaveBeenCalledWith("AcceptAndSave");
});

test("Escape rejects", async () => {
  const onChoose = vi.fn();
  render(<HostKeyDialog info={info} onChoose={onChoose} />);
  await userEvent.keyboard("{Escape}");
  expect(onChoose).toHaveBeenCalledWith("Reject");
});

test("Enter on the default focus rejects", async () => {
  const onChoose = vi.fn();
  render(<HostKeyDialog info={info} onChoose={onChoose} />);
  await screen.findByRole("button", { name: "Cancel" });
  await userEvent.keyboard("{Enter}");
  expect(onChoose).toHaveBeenCalledWith("Reject");
});

test("AuthPromptDialog clears values after send", async () => {
  const onSubmit = vi.fn();
  render(<AuthPromptDialog kind={{ type: "Passphrase", hop: "h" }} onSubmit={onSubmit} />);
  const input = screen.getByLabelText("Key passphrase");
  await userEvent.type(input, "hunter2{Enter}");
  expect(onSubmit).toHaveBeenCalledWith(["hunter2"]);
  expect(input).toHaveValue("");
});

test("mismatch renders without trust button", () => {
  render(
    <MismatchPanel
      error={{
        message: "m",
        details: {
          hop: "bastion",
          host: "h.example",
          port: 22,
          presented: "SHA256:new",
          expected: ["SHA256:old1", "SHA256:old2"],
          sources: ["Vault"],
        },
      }}
    />,
  );
  expect(screen.getByText("SHA256:new")).toBeInTheDocument();
  expect(screen.getByText("SHA256:old2")).toBeInTheDocument();
  expect(screen.queryByRole("button")).toBeNull();
});

test("AuthPromptDialog masks non-echo prompts", () => {
  render(
    <AuthPromptDialog
      kind={{
        type: "KeyboardInteractive",
        hop: "h",
        name: "",
        instructions: "",
        prompts: [
          { text: "Password", echo: false },
          { text: "Code", echo: true },
        ],
      }}
      onSubmit={() => {}}
    />,
  );
  expect(screen.getByLabelText("Password")).toHaveAttribute("type", "password");
  expect(screen.getByLabelText("Code")).toHaveAttribute("type", "text");
});

test("mismatch without details shows message verbatim", () => {
  render(<MismatchPanel error={{ message: "odd format", details: null }} />);
  expect(screen.getByText("odd format")).toBeInTheDocument();
});

const base = { hop: "web", host: "h.example", presented: "SHA256:new", expected: ["SHA256:old"] };

test("mismatch from the user file gives the ssh-keygen -R hint, bracketed off port 22", () => {
  const { unmount } = render(
    <MismatchPanel error={{ message: "m", details: { ...base, port: 2222, sources: ["UserFile"] } }} />,
  );
  expect(screen.getByRole("alert").textContent).toContain('ssh-keygen -R "[h.example]:2222"');
  expect(screen.getByRole("alert").textContent).toContain("~/.ssh/known_hosts");
  unmount();
  render(<MismatchPanel error={{ message: "m", details: { ...base, port: 22, sources: ["UserFile"] } }} />);
  expect(screen.getByRole("alert").textContent).toContain('ssh-keygen -R "h.example"');
});

test("mismatch from the vault points to Keychain known hosts", () => {
  render(<MismatchPanel error={{ message: "m", details: { ...base, port: 22, sources: ["Vault"] } }} />);
  const t = screen.getByRole("alert").textContent!;
  expect(t).toMatch(/Keychain.*Known hosts/);
  expect(t).not.toContain("ssh-keygen");
});

test("revoked key says so and offers no removal hint", () => {
  render(<MismatchPanel error={{ message: "m", details: { ...base, port: 22, sources: ["Revoked"] } }} />);
  const t = screen.getByRole("alert").textContent!;
  expect(t).toMatch(/revoked/i);
  expect(t).not.toContain("ssh-keygen");
});

import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";
import { AuthPromptDialog } from "./AuthPromptDialog";
import { HostKeyDialog, MismatchPanel } from "./HostKeyDialog";

const info = { hop: "jump-db", host: "10.20.0.9", port: 22, fingerprint: "SHA256:abc123", randomart: "+--[ED25519]--+" };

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

test("mismatch renders without trust button", () => {
  render(<MismatchPanel message={'host key for h.example:22 (bastion) has changed: presented SHA256:new, expected one of ["SHA256:old1", "SHA256:old2"]'} />);
  expect(screen.getByText("SHA256:new")).toBeInTheDocument();
  expect(screen.getByText("SHA256:old2")).toBeInTheDocument();
  expect(screen.queryByRole("button")).toBeNull();
});

test("AuthPromptDialog masks non-echo prompts", () => {
  render(<AuthPromptDialog kind={{ type: "KeyboardInteractive", hop: "h", name: "", instructions: "", prompts: [{ text: "Password", echo: false }, { text: "Code", echo: true }] }} onSubmit={() => {}} />);
  expect(screen.getByLabelText("Password")).toHaveAttribute("type", "password");
  expect(screen.getByLabelText("Code")).toHaveAttribute("type", "text");
});

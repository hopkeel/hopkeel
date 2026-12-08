import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useEffect } from "react";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../../bindings", () => ({ commands: { copyEnvValue: vi.fn(async () => null) } }));
vi.mock("../../../app/clipboard", () => ({ copyText: vi.fn(async () => {}) }));
import { commands, type EnvVar } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { EnvSection } from "./EnvSection";
import { type EnvEditor, useEnvEditor } from "./useEnvEditor";

let ed: EnvEditor;
function Harness({ env }: { env: Record<string, EnvVar> }) {
  const e = useEnvEditor();
  // The test reads the editor after each render.
  useEffect(() => {
    ed = e;
  });
  const { reset } = e;
  // Loads once, like an editor's fetch: `reset` is stable and each test renders one `env`.
  useEffect(() => reset(env), [reset, env]);
  return (
    <EnvSection
      ed={e}
      owner={{ type: "Host", value: "h1" }}
      where="host"
      inherited={[{ name: "LANG", value: "en_US.UTF-8", sealed: false, from: "prod" }]}
    />
  );
}
const sealed = (keep: string) => ({ value: null, sealed: true, keep, unseal: false });
const plain = (value: string) => ({ value, sealed: false, keep: null, unseal: false });
const PW = { PGPASSWORD: sealed("s1") };
const savedNow = () => {
  let r: unknown;
  act(() => {
    r = ed.saved();
  });
  return r;
};

beforeEach(() => vi.clearAllMocks());

it("shows inherited variables dimmed and read-only, and has no Source view (P101)", () => {
  render(<Harness env={{}} />);
  expect(screen.getByRole("row", { name: /LANG/ })).toHaveTextContent("from prod");
  expect(screen.queryByRole("textbox", { name: /LANG/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Source" })).toBeNull();
  expect(screen.queryByRole("group", { name: "Show variables as" })).toBeNull();
});

it("pasting lines into a Name cell adds one row each and seals what looks secret", async () => {
  render(<Harness env={{}} />);
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  fireEvent.paste(screen.getByRole("textbox", { name: "Name, row 1" }), {
    clipboardData: { getData: () => "PGHOST=127.0.0.1\nPGUSER=ro\nPGPASSWORD=pw" },
  });
  expect(screen.getByRole("status", { name: "" })).toHaveTextContent(
    "Added 3 variables from pasted text · Sealed 1 value that looks secret",
  );
  expect(screen.getByRole("textbox", { name: "Name, row 1" })).toHaveValue("PGHOST");
  expect(screen.getByLabelText("Value of PGPASSWORD, sealed")).toHaveValue("pw");
  expect(ed.saved()).toEqual({
    env: {
      PGHOST: plain("127.0.0.1"),
      PGUSER: plain("ro"),
      PGPASSWORD: { value: "pw", sealed: true, keep: null, unseal: false },
    },
  });
});

it("Paste .env… previews adds, updates and seals, lists unreadable lines, and adds them", async () => {
  render(<Harness env={{ PGHOST: plain("old") }} />);
  await userEvent.click(screen.getByRole("button", { name: "Paste .env…" }));
  const dlg = await screen.findByRole("dialog", { name: "Paste .env" });
  const box = within(dlg).getByRole("textbox", { name: ".env text, one NAME=value per line" });
  fireEvent.change(box, { target: { value: "PGHOST=127.0.0.1\nPGUSER=ro\nAPI_TOKEN=t\n9X=1\nnope" } });
  expect(within(dlg).getByRole("status")).toHaveTextContent("Adds 2 · updates 1 · seals 1");
  const bad = within(dlg).getByRole("list", { name: "Lines that can't be read (not added)" });
  expect(
    within(bad)
      .getAllByRole("listitem")
      .map((l) => l.textContent),
  ).toEqual(["Line 4: Letters, digits and _, not starting with a digit", "Line 5: Not NAME=value"]);
  await userEvent.click(within(dlg).getByRole("button", { name: "Add 3 variables" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ed.saved()).toEqual({
    env: {
      PGHOST: { ...plain("127.0.0.1") },
      PGUSER: plain("ro"),
      API_TOKEN: { value: "t", sealed: true, keep: null, unseal: false },
    },
  });
});

it("Copy as .env copies plain values only; sealed ones are named in comments", async () => {
  render(<Harness env={{ A: plain("1"), ...PW }} />);
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name, row 3" }), "NEW_TOKEN");
  await userEvent.type(screen.getByRole("textbox", { name: "Value of NEW_TOKEN" }), "typed-secret");
  await userEvent.click(screen.getByRole("button", { name: "Seal NEW_TOKEN" }));
  await userEvent.click(screen.getByRole("button", { name: "Copy as .env" }));
  expect(copyText).toHaveBeenCalledWith("A=1\n# PGPASSWORD (sealed, not copied)\n# NEW_TOKEN (sealed, not copied)");
  const text = vi.mocked(copyText).mock.calls[0]?.[0] ?? "";
  expect(text).not.toContain("typed-secret");
  expect(await screen.findByText("Copied 1 variable · 2 sealed not included")).toBeInTheDocument();
});

it("Copy on a device the team vault hasn't added says so in full, naming every admin", async () => {
  const message =
    "This device isn't in Platform infrastructure team yet. Add it from Settings › Devices on another of your computers, or ask Priya Raman, Marco Rossi and Sam Okafor.";
  vi.mocked(commands.copyEnvValue).mockRejectedValueOnce({ kind: "NotInVault", message, details: null });
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Copy PGPASSWORD" }));
  expect(await screen.findByText(message)).toBeInTheDocument();
});

it("a stored sealed value stays masked: no Reveal, Copy goes through the backend, typing replaces it", async () => {
  render(<Harness env={PW} />);
  const field = screen.getByLabelText("Value of PGPASSWORD, sealed");
  expect(field).toHaveAttribute("type", "password");
  expect(field).toHaveValue("");
  expect(screen.queryByRole("button", { name: /Reveal/ })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Copy PGPASSWORD" }));
  expect(commands.copyEnvValue).toHaveBeenCalledWith({ type: "Host", value: "h1" }, "PGPASSWORD");
  expect(copyText).not.toHaveBeenCalled();
  expect(await screen.findByText("Copied PGPASSWORD · clears in 30 s")).toBeInTheDocument();
  // P102: the note says the copy was marked secret, and what that cannot promise.
  expect(screen.getByRole("button", { name: "Marked as secret" })).toHaveAccessibleDescription(
    "Marked as secret so clipboard history skips it. Tools that ignore that mark may still keep a copy.",
  );
  expect(ed.saved()).toEqual({ env: PW });
  await userEvent.type(field, "new");
  expect(ed.saved()).toEqual({ env: { PGPASSWORD: { value: "new", sealed: true, keep: "s1", unseal: false } } });
  expect(screen.queryByRole("button", { name: "Copy PGPASSWORD" })).toBeNull();
  await userEvent.clear(field);
  expect(ed.saved()).toEqual({ env: PW });
});

it("Unseal starts an empty plain value, sends unseal only then, and Save needs a value", async () => {
  render(<Harness env={{ MY_CONN: sealed("c1") }} />);
  await userEvent.click(screen.getByRole("button", { name: "Unseal MY_CONN" }));
  expect(screen.getByRole("textbox", { name: "Value of MY_CONN" })).toHaveValue("");
  expect(savedNow()).toEqual({ error: expect.stringContaining("Fix the variables") });
  expect(screen.getByRole("textbox", { name: "Name, row 1" })).toHaveAccessibleDescription(
    "Enter a value or remove the variable",
  );
  await userEvent.type(screen.getByRole("textbox", { name: "Value of MY_CONN" }), "plain");
  expect(ed.saved()).toEqual({ env: { MY_CONN: { value: "plain", sealed: false, keep: "c1", unseal: true } } });
});

it("unseal then seal again without typing keeps the stored secret", async () => {
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Unseal PGPASSWORD" }));
  await userEvent.click(screen.getByRole("button", { name: "Seal PGPASSWORD" }));
  expect(ed.saved()).toEqual({ env: PW });
});

it("sealing a variable stored plain warns that the vault's history keeps the old value", async () => {
  render(<Harness env={{ DB_PASS: plain("old") }} />);
  await userEvent.click(screen.getByRole("button", { name: "Seal DB_PASS" }));
  expect(screen.getByText("Earlier versions in the vault's history still contain the old value.")).toBeInTheDocument();
});

it("marks a bad name inline and removes a row with its icon", async () => {
  render(<Harness env={{}} />);
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  await userEvent.type(screen.getByRole("textbox", { name: "Name, row 1" }), "9X");
  expect(screen.getByRole("textbox", { name: "Name, row 1" })).toHaveAccessibleDescription(
    "Letters, digits and _, not starting with a digit",
  );
  await userEvent.click(screen.getByRole("button", { name: "Remove 9X" }));
  expect(screen.queryByRole("textbox", { name: "Name, row 1" })).toBeNull();
});

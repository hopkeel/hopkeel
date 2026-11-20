import { act, fireEvent, render, screen } from "@testing-library/react";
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
  ed = e;
  const { reset } = e;
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- loads once, like an editor's fetch
  useEffect(() => reset(env), []);
  return (
    <EnvSection
      ed={e}
      owner={{ type: "Host", value: "h1" }}
      where="host"
      inherited={[{ name: "LANG", value: "en_US.UTF-8", sealed: false, from: "prod" }]}
    />
  );
}
const PW = { PGPASSWORD: { value: null, sealed: true, keep: "s1" } };

beforeEach(() => vi.clearAllMocks());

it("shows inherited variables dimmed and read-only, with their folder", () => {
  render(<Harness env={{}} />);
  expect(screen.getByRole("row", { name: /LANG/ })).toHaveTextContent("from prod");
  expect(screen.queryByRole("textbox", { name: /LANG/ })).toBeNull();
});

it("pasting lines into a Name cell adds one row each and seals what looks secret", async () => {
  render(<Harness env={{}} />);
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  const name = screen.getByRole("textbox", { name: "Name, row 1" });
  fireEvent.paste(name, { clipboardData: { getData: () => "PGHOST=127.0.0.1\nPGUSER=ro\nPGPASSWORD=pw" } });
  expect(screen.getByRole("status")).toHaveTextContent(
    "Added 3 variables from pasted text · Sealed 1 value that looks secret",
  );
  expect(screen.getByRole("textbox", { name: "Name, row 1" })).toHaveValue("PGHOST");
  expect(screen.getByLabelText("Value of PGPASSWORD, sealed")).toHaveValue("pw");
  expect(screen.getByRole("button", { name: "Unseal PGPASSWORD" })).toHaveAttribute("aria-pressed", "true");
  expect(ed.saved()).toEqual({
    env: {
      PGHOST: { value: "127.0.0.1", sealed: false, keep: null },
      PGUSER: { value: "ro", sealed: false, keep: null },
      PGPASSWORD: { value: "pw", sealed: true, keep: null },
    },
  });
});

it("Source view masks an unsaved sealed value too, and keeps it on the way back", async () => {
  render(<Harness env={{}} />);
  await userEvent.click(screen.getByRole("button", { name: "Add variable" }));
  fireEvent.paste(screen.getByRole("textbox", { name: "Name, row 1" }), {
    clipboardData: { getData: () => "A=1\nPGPASSWORD=pw" },
  });
  await userEvent.click(screen.getByRole("button", { name: "Source" }));
  expect(screen.getByRole("textbox", { name: "Environment variables as .env text" })).toHaveValue(
    "A=1\nPGPASSWORD=•••• (sealed)",
  );
  await userEvent.click(screen.getByRole("button", { name: "Table" }));
  expect(ed.saved()).toEqual({
    env: { A: { value: "1", sealed: false, keep: null }, PGPASSWORD: { value: "pw", sealed: true, keep: null } },
  });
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
  expect(await screen.findByRole("status")).toHaveTextContent("Copied PGPASSWORD · clears in 30 s");
  expect(ed.saved()).toEqual({ env: PW });
  await userEvent.type(field, "new");
  expect(ed.saved()).toEqual({ env: { PGPASSWORD: { value: "new", sealed: true, keep: "s1" } } });
  // A typed value isn't stored yet: nothing for the backend to copy.
  expect(screen.queryByRole("button", { name: "Copy PGPASSWORD" })).toBeNull();
  await userEvent.clear(field);
  expect(ed.saved()).toEqual({ env: PW });
});

it("unsealing a stored value starts an empty plain value; nothing is fetched", async () => {
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Unseal PGPASSWORD" }));
  expect(screen.getByRole("textbox", { name: "Value of PGPASSWORD" })).toHaveValue("");
  await userEvent.type(screen.getByRole("textbox", { name: "Value of PGPASSWORD" }), "plain");
  expect(ed.saved()).toEqual({ env: { PGPASSWORD: { value: "plain", sealed: false, keep: "s1" } } });
});

it("Source view shows sealed values as the mark and keeps them on the way back", async () => {
  render(<Harness env={{ A: { value: "1", sealed: false, keep: null }, ...PW }} />);
  await userEvent.click(screen.getByRole("button", { name: "Source" }));
  const src = screen.getByRole("textbox", { name: "Environment variables as .env text" });
  expect(src).toHaveValue("A=1\nPGPASSWORD=•••• (sealed)");
  expect(screen.getByText(/Inherited from prod, not part of this text: LANG/)).toBeInTheDocument();
  fireEvent.change(src, { target: { value: "A=2\nPGPASSWORD=•••• (sealed)\nnot a line" } });
  await userEvent.click(screen.getByRole("button", { name: "Table" }));
  expect(screen.getByRole("textbox", { name: "Value of A" })).toHaveValue("2");
  expect(screen.getByRole("textbox", { name: "Unreadable line 3" })).toHaveAttribute("aria-invalid", "true");
  expect(screen.getByText("Not NAME=value")).toBeInTheDocument();
  let r: unknown;
  act(() => {
    r = ed.saved();
  });
  expect(r).toEqual({ error: expect.stringContaining("Fix the variables") });
  await userEvent.click(screen.getByRole("button", { name: "Remove line 3" }));
  expect(ed.saved()).toEqual({
    env: { A: { value: "2", sealed: false, keep: null }, PGPASSWORD: PW.PGPASSWORD },
  });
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

it("I2: unseal then seal again without typing keeps the stored secret", async () => {
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Unseal PGPASSWORD" }));
  await userEvent.click(screen.getByRole("button", { name: "Seal PGPASSWORD" }));
  expect(ed.saved()).toEqual({ env: PW });
});

it("10: unseal then Save with nothing typed asks for a value", async () => {
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Unseal PGPASSWORD" }));
  let r: unknown;
  act(() => {
    r = ed.saved();
  });
  expect(r).toEqual({ error: expect.stringContaining("Fix the variables") });
  expect(screen.getByRole("textbox", { name: "Name, row 1" })).toHaveAccessibleDescription(
    "Enter a value or remove the variable",
  );
});

it("8: sealing a variable stored plain warns that the vault's history keeps the old value", async () => {
  render(<Harness env={{ DB_PASS: { value: "old", sealed: false, keep: null } }} />);
  await userEvent.click(screen.getByRole("button", { name: "Seal DB_PASS" }));
  expect(screen.getByRole("status")).toHaveTextContent(
    "Earlier versions in the vault's history still contain the old value.",
  );
});

it("I1: the whole Source → unreadable → fixed in Table path saves sealed", async () => {
  render(<Harness env={PW} />);
  await userEvent.click(screen.getByRole("button", { name: "Source" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Environment variables as .env text" }), {
    target: { value: 'PGPASSWORD="new' },
  });
  await userEvent.click(screen.getByRole("button", { name: "Table" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Unreadable line 1" }), {
    target: { value: 'PGPASSWORD="new"' },
  });
  expect(ed.saved()).toEqual({ env: { PGPASSWORD: { value: "new", sealed: true, keep: "s1" } } });
});

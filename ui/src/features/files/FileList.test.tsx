import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { RemoteEntryDto } from "../../bindings";
import { Breadcrumbs } from "./Breadcrumbs";
import { ChmodDialog, modeText } from "./ChmodDialog";
import { modified, shown } from "./FileList";

const e = (name: string, type: "File" | "Dir"): RemoteEntryDto => ({
  name,
  path: `/x/${name}`,
  kind: { type },
  size: 1,
  mtime: null,
  mode: 0o644,
});

it("sorts dirs first, then by name, and filters by name", () => {
  const list = [e("b", "File"), e("Z", "Dir"), e("a", "Dir"), e(".h", "Dir")];
  expect(shown(list, false, "").map((x) => x.name)).toEqual(["a", "Z", "b"]);
  expect(shown(list, true, "").map((x) => x.name)).toEqual([".h", "a", "Z", "b"]);
  expect(shown(list, false, "Z").map((x) => x.name)).toEqual(["Z"]);
});

it("modified dates read like the board", () => {
  const now = new Date(2026, 10, 19, 12, 0).getTime();
  const at = (d: Date) => d.getTime() / 1000;
  expect(modified(at(new Date(2026, 10, 19, 9, 41)), now)).toBe("Today 09:41");
  expect(modified(at(new Date(2026, 10, 15, 16, 2)), now)).toBe("Sun 16:02");
  expect(modified(at(new Date(2026, 9, 30, 8, 0)), now)).toBe("Oct 30");
  expect(modified(at(new Date(2024, 9, 30, 8, 0)), now)).toBe("Oct 30 2024");
  expect(modified(null, now)).toBe("—");
});

it("chmod grid and octal stay in sync", async () => {
  const apply = vi.fn().mockResolvedValue(null);
  render(<ChmodDialog name="deploy.sh" mode={0o644} onApply={apply} onClose={() => {}} />);
  const octal = screen.getByRole("textbox", { name: "Octal" });
  expect(octal).toHaveValue("644");
  await userEvent.click(screen.getByRole("checkbox", { name: "Group write" }));
  expect(octal).toHaveValue("664");
  await userEvent.clear(octal);
  await userEvent.type(octal, "755");
  expect(screen.getByRole("checkbox", { name: "Owner execute" })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: "Group write" })).not.toBeChecked();
  expect(screen.getByRole("checkbox", { name: "Other read" })).toBeChecked();
  expect(modeText(0o755)).toBe("rwxr-xr-x");
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(apply).toHaveBeenCalledWith(0o755);
});

it("chmod keeps the special bits it does not show", async () => {
  const apply = vi.fn().mockResolvedValue(null);
  render(<ChmodDialog name="tmp" mode={0o1777} onApply={apply} onClose={() => {}} />);
  expect(screen.getByRole("textbox", { name: "Octal" })).toHaveValue("1777");
  await userEvent.click(screen.getByRole("checkbox", { name: "Other write" }));
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(apply).toHaveBeenCalledWith(0o1775);
});

it.each([
  ["000", 0o000],
  ["044", 0o044],
  ["070", 0o070],
])("chmod %s from the grid can be applied", async (octal, mode) => {
  const apply = vi.fn().mockResolvedValue(null);
  render(<ChmodDialog name="f" mode={0o777} onApply={apply} onClose={() => {}} />);
  for (const who of ["Owner", "Group", "Other"])
    for (const [what, bit] of [
      ["read", 4],
      ["write", 2],
      ["execute", 1],
    ] as const) {
      const shift = who === "Owner" ? 6 : who === "Group" ? 3 : 0;
      if (!(mode & (bit << shift))) await userEvent.click(screen.getByRole("checkbox", { name: `${who} ${what}` }));
    }
  expect(screen.getByRole("textbox", { name: "Octal" })).toHaveValue(octal);
  expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled();
  await userEvent.click(screen.getByRole("button", { name: "Apply" }));
  expect(apply).toHaveBeenCalledWith(mode);
});

it("breadcrumbs show remote folder names escaped and go to the raw path (ui-a I5)", async () => {
  const go = vi.fn();
  render(<Breadcrumbs path={"/srv/a‮b"} onGo={go} />);
  await userEvent.click(screen.getByRole("button", { name: "a\\u202eb" }));
  expect(go).toHaveBeenCalledWith("/srv/a‮b");
});

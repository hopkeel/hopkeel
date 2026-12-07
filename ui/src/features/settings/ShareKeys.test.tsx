import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type * as Common from "../hosts/common";

const dlg = vi.hoisted(() => ({ saveFile: vi.fn(async (): Promise<string | null> => "/home/m/Marco.hopkeel-keys") }));
vi.mock("../hosts/common", async (orig) => ({
  ...(await orig<typeof Common>()),
  saveFile: dlg.saveFile,
}));
vi.mock("../../bindings", () => ({
  commands: {
    // Nearby off (its default): the screens call nothing that opens a socket.
    getNearbySetting: vi.fn(async () => false),
    myKeys: vi.fn(async () => ({
      name: "Marco",
      devices: [
        { name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r" },
        { name: "marco-desktop", fingerprint: "SHA256:Lk2P 0vNa 8sGe qW5c" },
      ],
      fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r",
      recovery: "SHA256:Rc1",
    })),
    exportMyKeys: vi.fn(async () => null),
    listDevices: vi.fn(async () => [
      { id: "d1", name: "marco-laptop", fingerprint: "SHA256:Pq6s Jd0w 3nLx Bv7r", this: true, added: 0, missing: [] },
    ]),
    pendingRecoveryUpdates: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { useUi } from "../../state/ui";
import { Devices } from "./Devices";
import { ShareKeys } from "./ShareKeys";

beforeEach(() => vi.clearAllMocks());

it("devices_page_offers_share_my_keys", async () => {
  const user = userEvent.setup();
  useUi.setState({ editor: null });
  render(<Devices />);
  expect(await screen.findByRole("table", { name: "Devices" })).toHaveTextContent("marco-laptopThis device");
  await user.click(screen.getByRole("button", { name: "Share my keys…" }));
  expect(useUi.getState().editor).toEqual({ kind: "share" });
});

it("share_my_keys_saves_a_hopkeel_keys_file_under_the_name_typed", async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  render(<ShareKeys onClose={onClose} />);
  const fly = screen.getByRole("dialog", { name: "Share my keys" });
  const name = within(fly).getByRole("textbox", { name: "Your name" });
  await within(fly).findByText("SHA256:Lk2P 0vNa 8sGe qW5c");
  expect(name).toHaveValue("Marco");
  await user.clear(name);
  await user.type(name, "Marco R");
  await user.click(within(fly).getByRole("button", { name: "Save key file…" }));
  expect(dlg.saveFile).toHaveBeenCalledWith("Save your key file", "Marco-R.hopkeel-keys");
  expect(commands.exportMyKeys).toHaveBeenCalledWith("/home/m/Marco.hopkeel-keys", "Marco R");
  expect(onClose).toHaveBeenCalled();
});

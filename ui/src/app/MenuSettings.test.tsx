import { render } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

const handlers: Array<() => void> = [];
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_: string, f: () => void) => {
    handlers.push(f);
    return () => undefined;
  }),
}));
vi.mock("../bindings", () => ({ commands: {}, MENU_SETTINGS_EVENT: "menu-settings" }));
import { useUi } from "../state/ui";
import { MenuSettings } from "./MenuSettings";

const openTool = vi.fn();
beforeEach(() => {
  handlers.length = 0;
  document.body.innerHTML = "";
  openTool.mockClear();
  useUi.setState({ openTool });
});

const fire = async () => {
  render(<MenuSettings />);
  await vi.waitFor(() => expect(handlers).toHaveLength(1));
  handlers[0]?.();
};

it("the_menus_settings_opens_settings", async () => {
  await fire();
  expect(openTool).toHaveBeenCalledWith("tool:settings");
});

it("the_menus_settings_leaves_a_modal_a_menu_or_the_flyover_alone", async () => {
  for (const html of [
    '<div role="dialog" data-open></div>',
    '<div role="menu" data-open></div>',
    '<div class="flyover"><input id="f"></div>',
  ]) {
    handlers.length = 0;
    document.body.innerHTML = html;
    document.getElementById("f")?.focus();
    await fire();
    expect(openTool, html).not.toHaveBeenCalled();
  }
});

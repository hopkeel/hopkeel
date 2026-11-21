import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({ RECOVERY_EVENT: "recovery-changed", commands: {} }));
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { useNotices } from "../notify/store";
import { onRecoveryChanged } from "./recoveryNotice";

const EV = {
  key: "c1",
  vault_id: "v1",
  device_name: "old-laptop",
  fingerprint: "SHA256:Zr7B",
  message:
    "Your recovery key was changed by old-laptop · SHA256:Zr7B. If that wasn't you, revoke that device and make a new recovery key.",
};

beforeEach(() => {
  useNotices.setState({ items: [] });
  useHosts.setState({ vaults: [{ id: "v1", name: "Personal" }] as never }); // why: the notice reads the name only
  useUi.setState({ settingsFocus: null, openTool: vi.fn() });
});

it("a_recovery_key_changed_elsewhere_is_an_action_item_with_text_buttons", () => {
  onRecoveryChanged(EV);
  onRecoveryChanged(EV); // the same change once
  const items = useNotices.getState().items;
  expect(items).toHaveLength(1);
  const n = items[0];
  expect(n?.kind).toBe("action");
  expect(n?.title).toBe(EV.message);
  expect(n?.source).toBe("Personal");
  expect(n?.actions.map((a) => a.label)).toEqual(["Review devices", "Make new key…"]);
  n?.actions[1]?.run();
  expect(useUi.getState().settingsFocus).toBe("regenerate");
  expect(useUi.getState().openTool).toHaveBeenCalledWith("tool:settings");
  // Answered: the item leaves.
  expect(useNotices.getState().items.filter((x) => !x.read && x.kind === "action")).toHaveLength(0);
});

// Owner ruling S(c), board UsabilityTokenFollows: tokens moved over are said once; two devices' tokens become an
// action item whose dialog keeps one for every device.
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { useNotices } from "../notify/store";
import { checkTokenMoves, TokenChoice, useTokenChoice } from "./TokenChoice";

vi.mock("../../bindings", () => ({
  commands: { tokenMoves: vi.fn(), chooseToken: vi.fn(async () => null) },
}));

beforeEach(() => {
  useNotices.setState({ items: [] });
  useTokenChoice.setState({ open: null });
  vi.mocked(commands.chooseToken).mockClear();
});

it("moved_tokens_are_said_once_and_two_tokens_ask_which_one", async () => {
  vi.mocked(commands.tokenMoves).mockResolvedValue({
    moved: ["Platform team"],
    choose: [{ vault_id: "t2", name: "Infra", tokens: ["s-mine", "s-theirs"], this_computer: "s-mine" }],
  });
  await act(() => checkTokenMoves());
  const items = useNotices.getState().items;
  const moved = items.find((n) => n.title === "Your access tokens now follow you");
  expect(moved?.kind).toBe("notice");
  expect(moved?.meta).toEqual(["Platform team"]);
  const ask = items.find((n) => n.title === "Which account should Infra use?");
  expect(ask?.kind).toBe("action");

  render(<TokenChoice />);
  act(() => ask?.actions[0]?.run());
  const dlg = await screen.findByRole("dialog", { name: "Which account should Infra use?" });
  expect(dlg).toHaveTextContent("This computer and another of your devices each have their own access token for Infra");
  expect(screen.getByRole("radio", { name: "This computer's token" })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: "Another device's token" }));
  await userEvent.click(screen.getByRole("button", { name: "Use this one everywhere" }));
  expect(commands.chooseToken).toHaveBeenCalledWith("t2", "s-theirs");
  expect(useNotices.getState().items.some((n) => n.title === "Which account should Infra use?")).toBe(false);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("later_keeps_the_question_waiting", async () => {
  vi.mocked(commands.tokenMoves).mockResolvedValue({
    moved: [],
    choose: [{ vault_id: "t2", name: "Infra", tokens: ["s-mine", "s-theirs"], this_computer: "s-mine" }],
  });
  await act(() => checkTokenMoves());
  render(<TokenChoice />);
  act(() => useNotices.getState().items[0]?.actions[0]?.run());
  await userEvent.click(await screen.findByRole("button", { name: "Later" }));
  expect(commands.chooseToken).not.toHaveBeenCalled();
  expect(useNotices.getState().items.map((n) => n.title)).toEqual(["Which account should Infra use?"]);
});

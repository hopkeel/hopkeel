import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { Callout } from "./Callout";

it("leads with the icon and keeps the text beside it, phrasing-only inside a paragraph", () => {
  render(
    <Callout tone="warn" icon="alert" role="alert">
      Send it privately.
    </Callout>,
  );
  const note = screen.getByRole("alert");
  expect(note.tagName).toBe("P");
  expect(note.dataset.tone).toBe("warn");
  expect(note.firstElementChild?.getAttribute("data-icon")).toBe("alert");
  expect(note.querySelector(".callout-b")?.tagName).toBe("SPAN");
  expect(note).toHaveTextContent("Send it privately.");
});

it("holds blocks as a div, and defaults to the info tone with no icon", () => {
  render(
    <Callout as="div" className="v-fail" role="status">
      <ul>
        <li>one</li>
      </ul>
    </Callout>,
  );
  const note = screen.getByRole("status");
  expect(note.tagName).toBe("DIV");
  expect(note.dataset.tone).toBe("info");
  expect(note).toHaveClass("callout", "v-fail");
  expect(note).not.toHaveClass("callout-i");
  expect(note.querySelector("svg")).toBeNull();
});

import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { Notes, parseNotes } from "./Notes";

it("notes_draw_headings_bullets_and_bold_only", () => {
  const { container } = render(
    <Notes md={"### Fixed\n\n- **Pairing files open.** A file was\n  refused.\n- Plain **half"} />,
  );
  expect(container.querySelector("h4")?.textContent).toBe("Fixed");
  const items = [...container.querySelectorAll("li")].map((li) => li.textContent);
  // A wrapped line joins its bullet; an unpaired ** stays as typed.
  expect(items).toEqual(["Pairing files open. A file was refused.", "Plain **half"]);
  expect(container.querySelector("li b")?.textContent).toBe("Pairing files open.");
});

it("notes_refuse_html_script_and_links", () => {
  const md = [
    "### <img src=x onerror=alert(1)>",
    "- <script>alert(1)</script>",
    '- **<a href="https://example.com">bold link</a>**',
    "- [a link](https://example.com) and <b>tags</b>",
    "",
    '<iframe src="https://example.com"></iframe>',
  ].join("\n");
  const { container } = render(<Notes md={md} />);
  for (const tag of ["script", "img", "a", "iframe"]) expect(container.querySelector(tag)).toBeNull();
  // Only the renderer's own bold: the typed <b> is text.
  expect(container.querySelectorAll("b")).toHaveLength(1);
  expect(container.textContent).toContain("<script>alert(1)</script>");
  expect(container.textContent).toContain("[a link](https://example.com) and <b>tags</b>");
  expect(container.querySelector("h4")?.textContent).toBe("<img src=x onerror=alert(1)>");
  expect(container.querySelector("p")?.textContent).toBe('<iframe src="https://example.com"></iframe>');
});

it("a_paragraph_and_nested_bullets_read_as_blocks", () => {
  expect(parseNotes("Intro line\nmore.\n\n  - nested")).toEqual([
    { kind: "p", text: "Intro line more." },
    { kind: "li", text: "nested" },
  ]);
});

import type { ReactNode } from "react";
import { Icon, type IconName } from "./icons";

/** A note set apart from the text around it: a fill, never an outline. `warn` is for what may be lost or must be
 * acted on; `info` for the rest. With an icon, the icon leads and the text wraps beside it. */
export function Callout({
  tone = "info",
  icon,
  as: Tag = "p",
  className,
  children,
  ...rest
}: Readonly<{
  tone?: "info" | "warn";
  icon?: IconName;
  /** `div` or `section` when the note holds blocks (a list, buttons in a column). */
  as?: "p" | "div" | "section";
  className?: string;
  id?: string;
  role?: "alert" | "status" | "note";
  "aria-label"?: string;
  children: ReactNode;
}>) {
  // A <p> may only hold phrasing content.
  const Body = Tag === "p" ? "span" : "div";
  const cls = ["callout", icon && "callout-i", className].filter(Boolean).join(" ");
  return (
    <Tag {...rest} className={cls} data-tone={tone}>
      {icon ? (
        <>
          <Icon name={icon} />
          <Body className="callout-b">{children}</Body>
        </>
      ) : (
        children
      )}
    </Tag>
  );
}

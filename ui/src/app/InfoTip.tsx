import { Tooltip } from "@base-ui/react/tooltip";
import { useId, type ReactNode } from "react";
import { Icon, type IconName } from "./icons";

/**
 * More info (A-08, P89): an "i" icon button whose tooltip holds a note, opening on hover and on focus. The note also
 * describes the button (hidden text), so a screen reader gets it without the tooltip. No `title`: one tooltip only.
 * `icon` and `className` let a status mark use the same pattern (the host row's unverified-change shield).
 */
export function InfoTip({
  label,
  children,
  icon = "info",
  className = "info-tip",
}: Readonly<{ label: string; children: ReactNode; icon?: IconName; className?: string }>) {
  const noteId = useId();
  return (
    <Tooltip.Root>
      <Tooltip.Trigger
        delay={300}
        render={<button type="button" className={`ibtn ${className}`} aria-label={label} aria-describedby={noteId} />}
      >
        <Icon name={icon} />
      </Tooltip.Trigger>
      <span id={noteId} className="sr">
        {children}
      </span>
      <Tooltip.Portal>
        <Tooltip.Positioner className="tip-pos" side="bottom" align="start" sideOffset={4}>
          <Tooltip.Popup className="tip" role="tooltip">
            <div className="tip-h">{label}</div>
            {children}
          </Tooltip.Popup>
        </Tooltip.Positioner>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

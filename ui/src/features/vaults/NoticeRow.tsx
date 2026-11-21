import type { ReactNode } from "react";
import { Icon } from "../../app/icons";

/** A warning row under a page's header (M3Recovery 3, 7): a shape and the text (A-07), then text buttons (A-08). */
export function NoticeRow({ children, actions }: Readonly<{ children: ReactNode; actions?: ReactNode }>) {
  return (
    <div className="v-nrow" role="status">
      <Icon name="alert" />
      <span className="v-nrow-t">{children}</span>
      {actions && <span className="v-nrow-a">{actions}</span>}
    </div>
  );
}

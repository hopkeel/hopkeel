import "./vaults.css";
import type { Dot as Shape } from "./syncRow";

/** The status mark: a shape per state (A-07), never colour alone; the text beside it says the same. */
export function Dot({ dot }: Readonly<{ dot: Shape }>) {
  if (dot === "paused")
    return (
      <svg
        className="sdot paused"
        width="12"
        height="12"
        viewBox="0 0 12 12"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <rect x=".8" y=".8" width="10.4" height="10.4" rx="1.4" />
        <path d="M4.4 3.6v4.8M7.6 3.6v4.8" strokeWidth="1.6" />
      </svg>
    );
  return <span className={`sdot ${dot}`} aria-hidden="true" />;
}

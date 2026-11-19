import { remoteText } from "../../app/remoteText";

/** The current path as buttons, one per folder; the root is "/". */
export function Breadcrumbs({ path, onGo }: { path: string; onGo: (path: string) => void }) {
  const parts = path.split("/").filter(Boolean);
  const at = (i: number) => `/${parts.slice(0, i + 1).join("/")}`;
  return (
    <nav aria-label="Path" className="fv-crumbs">
      <button
        className="fv-crumb"
        aria-label="Root"
        aria-current={parts.length === 0 || undefined}
        onClick={() => onGo("/")}
      >
        /
      </button>
      {parts.map((p, i) => (
        <span key={at(i)} className="fv-crumbpart">
          {i > 0 && <span aria-hidden="true">/</span>}
          <button className="fv-crumb" aria-current={i === parts.length - 1 || undefined} onClick={() => onGo(at(i))}>
            {remoteText(p)}
          </button>
        </span>
      ))}
    </nav>
  );
}

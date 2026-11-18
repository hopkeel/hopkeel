import { useHosts } from "../../state/hosts";

/** Files in the vault that could not be read; the rest of the vault still works. */
export function LoadErrorsBanner() {
  const errors = useHosts((s) => s.loadErrors);
  if (!errors.length) return null;
  return (
    <section className="banner" role="alert" aria-label="Vault load errors">
      <b>
        {errors.length} {errors.length === 1 ? "file" : "files"} in your vault could not be read and{" "}
        {errors.length === 1 ? "is" : "are"} skipped.
      </b>
      <ul>
        {errors.map((e) => (
          <li key={e.path}>
            <span className="mono">{e.path}</span> — {e.reason}
          </li>
        ))}
      </ul>
    </section>
  );
}

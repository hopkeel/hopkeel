import type { ReactNode } from "react";

/** The first-run boards' 20 px route glyphs (FirstRunStart, FirstRunVaultFound, FirstRunNotMember, RestoreFromRepo). */
const GLYPHS = {
  plus: <path d="M10 4v12M4 10h12" strokeWidth="1.6" />,
  devices: (
    <>
      <rect x="2" y="4" width="11" height="8" rx="1.2" />
      <path d="M1 15h13" />
      <rect x="14.5" y="7" width="4.5" height="9" rx="1" />
    </>
  ),
  restore: (
    <>
      <path d="M4 4.5h12v11H4z" />
      <path d="M4 8h12M7 11.5h3" />
      <path d="M10 2v4.5M8 4.5 10 6.5 12 4.5" transform="rotate(180 10 4.25)" />
    </>
  ),
  mail: (
    <>
      <rect x="2.5" y="4.5" width="15" height="11" rx="1.5" />
      <path d="m3 5.5 7 5.5 7-5.5" />
    </>
  ),
  people: (
    <>
      <circle cx="7.5" cy="7" r="3" />
      <path d="M2 16.5c.6-3 2.8-4.5 5.5-4.5s4.9 1.5 5.5 4.5" />
      <circle cx="14" cy="6" r="2.3" />
      <path d="M14.5 11c1.9.3 3.1 1.6 3.5 3.8" />
    </>
  ),
  hosts: (
    <>
      <path d="M2.5 5h5.5l1.7 2h7.8v9h-15z" />
      <path d="M10 10v4M8 12h4" />
    </>
  ),
} satisfies Record<string, ReactNode>;

export type RouteGlyph = keyof typeof GLYPHS;

export function RouteIcon({ name }: Readonly<{ name: RouteGlyph }>) {
  return (
    <span className="fr-ic" aria-hidden="true">
      <svg
        width="20"
        height="20"
        viewBox="0 0 20 20"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        {GLYPHS[name]}
      </svg>
    </span>
  );
}

/** A big route button: glyph, bold title, one-line reason, chevron (board `.choice` / `.route`). */
export function Choice({
  icon,
  title,
  children,
  onClick,
  small,
}: Readonly<{ icon: RouteGlyph; title: string; children: ReactNode; onClick: () => void; small?: boolean }>) {
  return (
    <button type="button" className={small ? "fr-choice fr-route" : "fr-choice"} onClick={onClick}>
      <RouteIcon name={icon} />
      <span>
        <b>{title}</b>
        <span className="fr-s">{children}</span>
      </span>
      <svg
        className="fr-go"
        width="14"
        height="14"
        viewBox="0 0 14 14"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <path d="M5 2.5 9.5 7 5 11.5" />
      </svg>
    </button>
  );
}

/** The repository named for people: the host of a vault's repository address ("gitlab.example.com"), else "the
 * repository" (no address, or a local path). */
export function serverName(address: string | null | undefined): string {
  const a = address?.trim() ?? "";
  if (!a || /^([a-z]:)?[\\/.~]/i.test(a)) return "the repository";
  const m = /^(?:[a-z][a-z+.-]*:\/\/)?(?:[^@/]+@)?(\[[^\]]+\]|[^/:@\s]+)/i.exec(a);
  return m?.[1] ?? "the repository";
}

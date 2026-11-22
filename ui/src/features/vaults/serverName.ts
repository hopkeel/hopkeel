/** The sync server named for people: the host of a vault's sync address ("gitlab.example.com"), else "the sync
 * server" (no address, or a local path). */
export function serverName(address: string | null | undefined): string {
  const a = address?.trim() ?? "";
  if (!a || /^([a-z]:)?[\\/.~]/i.test(a)) return "the sync server";
  const m = /^(?:[a-z][a-z+.-]*:\/\/)?(?:[^@/]+@)?(\[[^\]]+\]|[^/:@\s]+)/i.exec(a);
  return m?.[1] ?? "the sync server";
}

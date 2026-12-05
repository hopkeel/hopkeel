/** What a team vault's sync address reveals and what stays encrypted (owner 2026-11-22; board M3SimpleTeam 5): in Add
 * team vault, Members & access and Vault settings. */
export function WhoCanSee() {
  return (
    <section className="v-who" aria-labelledby="v-who-h">
      <h3 id="v-who-h">Who can see what</h3>
      <p>
        Every member can see and change everything in this vault. Anyone with access to the sync address can see host
        names, addresses, usernames and who is on the team; passwords, keys and one-time code secrets stay encrypted to
        members' devices. If someone leaves, they keep what they could read until then, so Hopkeel lists those
        credentials to change.
      </p>
    </section>
  );
}

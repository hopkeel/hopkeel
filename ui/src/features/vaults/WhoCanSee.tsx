/** What a team vault's sync address reveals and what stays encrypted (owner 2026-11-22, M3Rotation "Saying it plainly
 * at setup"): in Add team vault and in Members & access. */
export function WhoCanSee() {
  return (
    <section className="v-who" aria-labelledby="v-who-h">
      <h3 id="v-who-h">Who can see what</h3>
      <p>
        Anyone with access to this sync address can see host names, addresses, usernames and who is on the team.
        Passwords, keys and one-time code secrets are encrypted, and only the people you give access can open them.
      </p>
      <p>If someone leaves, they keep what they could read until then, so Hopkeel lists those credentials to change.</p>
    </section>
  );
}

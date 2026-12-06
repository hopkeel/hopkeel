// Remote desktop servers (M3b): the device-local list from Settings › Remote desktop, each server's sign-in method
// and state, and the connections of the signed-in ones. No token ever reaches this store (M3b-R1): Rust holds it.
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import {
  commands,
  GUAC_EVENT,
  type GuacAnswer,
  type GuacClipboard,
  type GuacConnection,
  type GuacEvent,
  type GuacField,
  type GuacMethod,
  type GuacServer,
  type GuacSignIn,
  type GuacSignInState,
} from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText } from "../../state/hosts";
import { requestEditor } from "../../state/ui";
import { isPool } from "./words";

export type Conns =
  { status: "loading" } | { status: "loaded"; list: readonly GuacConnection[] } | { status: "error"; message: string };
/** How a server signs in, or why the app couldn't ask it. */
export type Method = GuacMethod | { kind: "Unknown"; error: string };

/** Per-server values, by server id. `signInError`: the last sign-in's error in plain words (cleared by the next try). */
type PerServer = { conns: Conns; methods: Method; signInError: string | null };
/** A connection, a pool, or (`view`) one of a connection's shared views. */
export type Picked = { server: string; c: GuacConnection; view: string | null };
type Store = {
  servers: readonly GuacServer[];
  loaded: boolean;
  error: string | null;
  /** The connection the Hosts list is on, for the details card (M3b G8). */
  picked: Picked | null;
} & Maps;
type Maps = { [K in keyof PerServer]: Readonly<Record<string, PerServer[K]>> };

export const useRemote = create<Store>(() => ({
  servers: [],
  loaded: false,
  error: null,
  picked: null,
  conns: {},
  methods: {},
  signInError: {},
}));

const patchServer = (id: string, f: (s: GuacServer) => Partial<GuacServer>) =>
  useRemote.setState((st) => ({ servers: st.servers.map((s) => (s.id === id ? { ...s, ...f(s) } : s)) }));
function setIn<K extends keyof PerServer>(key: K, id: string, v: PerServer[K] | undefined) {
  useRemote.setState((st) => {
    const maps: Maps = st;
    const next: Record<string, PerServer[K]> = { ...maps[key] };
    if (v === undefined) delete next[id];
    else next[id] = v;
    return { [key]: next };
  });
}

/** The Hosts list moved to connection `c` of `server`, or off every connection (a group, a shared view). */
export function pick(server: string, c: GuacConnection | null, view: string | null = null) {
  const p = useRemote.getState().picked;
  const same = c
    ? p?.server === server &&
      p.c.id === c.id &&
      p.c.data_source === c.data_source &&
      isPool(p.c) === isPool(c) &&
      p.view === view
    : p === null;
  // Called again for the same row as the list re-renders: no change, no re-render.
  if (!same) useRemote.setState({ picked: c ? { server, c, view } : null });
}

export const serverOf = (id: string) => useRemote.getState().servers.find((s) => s.id === id);
export const isSignedIn = (st: GuacSignInState): st is Extract<GuacSignInState, { kind: "SignedIn" }> =>
  st.kind === "SignedIn";

/** The words for how a server signs in (Settings and the signed-out folder). */
/**
 * What a sign-in under way waits on. Only a password round is short and in the app's own form; anything else (single
 * sign-on, or a probe that failed) is the window, whatever the probe found (review M6).
 */
export const waitWords = (m: Method | undefined) =>
  m?.kind === "Password" ? "Signing in…" : "Finish signing in in the window that opened";

export function methodWords(m: Method | undefined): string | null {
  if (!m) return null;
  switch (m.kind) {
    case "Password":
      return "Username and password";
    case "SingleSignOn":
      return /(^|\.)(microsoftonline\.com|login\.microsoft\.com|login\.live\.com)$/i.test(m.idp_host)
        ? "Signs in with Microsoft"
        : `Signs in at ${m.idp_host}`;
    case "Open":
      return "No sign-in needed";
    case "Unknown":
      return null;
  }
}

/** The list (and each signed-in server's connections). */
export async function loadServers(): Promise<void> {
  try {
    const servers = await commands.guacServers();
    useRemote.setState({ servers, loaded: true, error: null });
    for (const s of servers) {
      if (!useRemote.getState().methods[s.id]) void probeMethod(s.id);
      if (isSignedIn(s.state)) void loadConnections(s.id);
    }
  } catch (e) {
    useRemote.setState({ loaded: true, error: errText(e) });
  }
}

/** Asks the server how it signs in (no window opens, nothing changes). */
export async function probeMethod(id: string): Promise<void> {
  try {
    setIn("methods", id, await commands.guacSignInMethod(id));
  } catch (e) {
    setIn("methods", id, { kind: "Unknown", error: errText(e) });
  }
}

/** Adds a server and asks it how it signs in (the first request to it, over verified TLS); resolves the new server
 * (or the one already listed at that address, `existed`: Rust says so, whether or not the list here has loaded), or
 * the reason it couldn't be added in plain words. */
export async function addServer(
  name: string,
  url: string,
): Promise<{ ok: GuacServer; existed: boolean } | { error: string }> {
  try {
    const { server: s, added } = await commands.guacAddServer(name.trim(), url.trim());
    const existed = !added;
    if (!useRemote.getState().servers.some((x) => x.id === s.id))
      useRemote.setState((st) => ({ servers: [...st.servers, s] }));
    await probeMethod(s.id);
    return { ok: s, existed };
  } catch (e) {
    return { error: errText(e) };
  }
}

export async function removeServer(id: string): Promise<string | null> {
  try {
    await commands.guacRemoveServer(id);
    useRemote.setState((st) => ({
      servers: st.servers.filter((s) => s.id !== id),
      picked: st.picked?.server === id ? null : st.picked,
    }));
    setIn("conns", id, undefined);
    setIn("methods", id, undefined);
    return null;
  } catch (e) {
    return errText(e);
  }
}

export async function setOptions(
  id: string,
  o: { staySignedIn?: boolean; clipboard?: GuacClipboard },
): Promise<string | null> {
  try {
    await commands.guacSetServerOptions(id, o.staySignedIn ?? null, o.clipboard ?? null);
    patchServer(id, () => ({
      ...(o.staySignedIn !== undefined ? { stay_signed_in: o.staySignedIn } : {}),
      ...(o.clipboard !== undefined ? { clipboard: o.clipboard } : {}),
    }));
    return null;
  } catch (e) {
    return errText(e);
  }
}

/** Errors a sign-in shows; closing the window or cancelling is no error, and an open window is still signing in. */
const quiet = (e: unknown) => isAppError(e) && (e.kind === "Cancelled" || e.kind === "SignInOpen");

/**
 * Starts signing in to server `id`: single sign-on opens the sign-in window and resolves when it is done; a password
 * server opens the app's form (the flyover), which answers through `answerSignIn`.
 */
export async function signIn(id: string): Promise<void> {
  setIn("signInError", id, null);
  try {
    const r = await commands.guacSignIn(id, []);
    if (r.kind === "Needs") requestEditor({ kind: "guac-signin", serverId: id, fields: r.fields });
    else signedIn(id, r.username);
  } catch (e) {
    if (!quiet(e)) setIn("signInError", id, errText(e));
  }
}

/** One round of the password form; the form keeps the answers (never this store) and clears them itself. */
export async function answerSignIn(id: string, answers: readonly GuacAnswer[]): Promise<GuacSignIn> {
  const r = await commands.guacSignIn(id, [...answers]);
  if (r.kind === "SignedIn") signedIn(id, r.username);
  return r;
}

function signedIn(id: string, username: string) {
  patchServer(id, () => ({ state: { kind: "SignedIn", username } }));
  setIn("signInError", id, null);
  void loadConnections(id);
}

/** Closes the sign-in window: the sign-in ends as cancelled. */
export async function cancelSignIn(id: string): Promise<void> {
  await commands.guacCancelSignIn(id).catch(() => {});
}

export async function signOut(id: string): Promise<string | null> {
  try {
    await commands.guacSignOut(id);
    patchServer(id, () => ({ state: { kind: "SignedOut" } }));
    setIn("conns", id, undefined);
    useRemote.setState((st) => (st.picked?.server === id ? { picked: null } : {}));
    return null;
  } catch (e) {
    return errText(e);
  }
}

// A newer load of a server's connections wins over an older one still on its way (R-07).
const gen: Record<string, number> = {};
export async function loadConnections(id: string): Promise<void> {
  const g = (gen[id] = (gen[id] ?? 0) + 1);
  setIn("conns", id, { status: "loading" });
  try {
    const list = await commands.guacConnections(id);
    if (gen[id] === g) setIn("conns", id, { status: "loaded", list });
  } catch (e) {
    if (gen[id] !== g) return;
    if (isAppError(e) && e.kind === "SignInNeeded") {
      patchServer(id, () => ({ state: { kind: "SignInNeeded" } }));
      setIn("conns", id, undefined);
    } else setIn("conns", id, { status: "error", message: errText(e) });
  }
}

const STATES: Record<GuacSignInState["kind"], true> = {
  SignedOut: true,
  SigningIn: true,
  SignedIn: true,
  SignInNeeded: true,
};
function isGuacEvent(x: unknown): x is GuacEvent {
  if (typeof x !== "object" || x === null || !("server_id" in x) || !("state" in x)) return false;
  const st = x.state;
  return (
    typeof x.server_id === "string" &&
    typeof st === "object" &&
    st !== null &&
    "kind" in st &&
    typeof st.kind === "string" &&
    Object.prototype.hasOwnProperty.call(STATES, st.kind) &&
    (st.kind !== "SignedIn" || ("username" in st && typeof st.username === "string"))
  );
}

/** A server's sign-in changed (here, in a tunnel, or on another screen of the app). */
export function onGuacEvent(ev: GuacEvent): void {
  const before = serverOf(ev.server_id)?.state.kind;
  patchServer(ev.server_id, () => ({ state: ev.state }));
  if (ev.state.kind === "SignedIn" && before !== "SignedIn") void loadConnections(ev.server_id);
  if (ev.state.kind === "SignedOut" || ev.state.kind === "SignInNeeded") setIn("conns", ev.server_id, undefined);
}

/** Loads the list and follows sign-in changes while unlocked; returns the stop. */
export function watchRemote(): () => void {
  void loadServers();
  const un = listen<unknown>(GUAC_EVENT, ({ payload }) => void (isGuacEvent(payload) && onGuacEvent(payload))).catch(
    () => null,
  );
  return () => void un.then((f) => f?.());
}

export type { GuacField };

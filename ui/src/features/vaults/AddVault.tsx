import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import {
  VAULT_EVENT,
  VAULT_SETUP_STEPS,
  commands,
  type FirstUseDto,
  type FoundVaultDto,
  type VaultProgress,
} from "../../bindings";
import { isAppError } from "../../app/guards";
import { errText, useHosts } from "../../state/hosts";
import { BlockedHint, Flyover, SecCard } from "../hosts/common";
import { SignIn, effectiveChoice, isHttps, signInGap, toAuth, type SignInValue } from "./SignIn";
import { openVault, setSetup } from "./store";
import "./vaults.css";
import { WhoCanSee } from "./WhoCanSee";
import { Segmented } from "../../app/Segmented";
import { Callout } from "../../app/Callout";
import { MemberRoutes } from "../onboarding/MemberRoutes";
import { openJoin } from "./join/JoinVault";

type Mode = "clone" | "create";
/** `found`: Create new was refused because the address holds a team vault, which this names (FirstRunVaultFound). */
type Failure = { msg: string; notEmpty: boolean; found?: FoundVaultDto | null };

const isProgress = (x: unknown): x is VaultProgress =>
  typeof x === "object" &&
  x !== null &&
  "step" in x &&
  typeof x.step === "number" &&
  "label" in x &&
  typeof x.label === "string";

const orList = (names: readonly string[]) =>
  names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} or ${names[names.length - 1]}`;

const lastSegment = (url: string) =>
  url
    .trim()
    .replace(/\.git$/, "")
    .split(/[/:]/)
    .pop();

/** "Add team vault": clone an existing repository, or create a vault in an empty one (the board's two modes, one
 * flyover). A clone stops at the first-sync stepper for trust on first use; nothing it holds is listed before then. */
export function AddVault({ mode: first, onClose }: Readonly<{ mode: Mode; onClose: () => void }>) {
  const [mode, setMode] = useState<Mode>(first);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [signin, setSignin] = useState<SignInValue>({ choice: "agent", identity: "", token: "" });
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<VaultProgress | null>(null);
  const [fail, setFail] = useState<Failure | null>(null);
  const [pending, setPending] = useState<FirstUseDto | null>(null);
  const [added, setAdded] = useState<FirstUseDto | null>(null);
  const [trustErr, setTrustErr] = useState<string | null>(null);
  const waiting = useRef<string | null>(null);
  const live = useRef(true);
  const refresh = useHosts((s) => s.refresh);
  // Owner ruling S(c): vaults the personal vault lists with a token named for every device.
  const [namedUrls, setNamedUrls] = useState<readonly string[]>([]);
  useEffect(() => {
    let on = true;
    commands.listedTeamVaults().then(
      (l) => on && setNamedUrls(l.filter((v) => v.token_named).map((v) => v.url)),
      () => {},
    );
    return () => {
      on = false;
    };
  }, []);
  const named = mode === "clone" && namedUrls.includes(url.trim());

  // Progress of the clone or create in flight; the backend names one step at a time.
  useEffect(() => {
    live.current = true;
    const un = listen<unknown>(VAULT_EVENT, ({ payload }) => {
      if (isProgress(payload)) setProgress(payload);
    }).catch(() => null);
    return () => {
      live.current = false;
      // Closed while a clone or create ran: the nav's "Setting up…" row goes with it.
      setSetup(null);
      void un.then((f) => f?.());
      // Closed some other way (another editor opened) while a clone waited for trust: nothing of it stays.
      if (waiting.current) void commands.cancelVaultSetup(waiting.current).catch(() => {});
    };
  }, []);

  const https = isHttps(url);
  const gap =
    (mode === "create" && !name.trim() ? "Enter a vault name" : null) ??
    (!url.trim() ? "Enter the repository address" : null) ??
    signInGap(url, signin, named);
  const label = mode === "clone" ? "Clone vault" : "Create vault";

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    setProgress(null);
    const { auth, token } = toAuth(url, signin, named);
    const form = { url: url.trim(), auth, ca_pem: null, token };
    setSetup({ label: mode === "create" ? name.trim() : (lastSegment(url) ?? "New vault") });
    try {
      if (mode === "clone") {
        const out = await commands.addTeamVault(form);
        // The admins match what another of this person's devices trusted: added without asking.
        if (out.type === "Added") {
          setSetup(null);
          await refresh();
          if (live.current) setAdded(out.data.steps);
          return;
        }
        const dto = out.data;
        if (!live.current) {
          setSetup(null);
          return void commands.cancelVaultSetup(dto.vault_id).catch(() => {});
        }
        waiting.current = dto.vault_id;
        setSetup({ label: dto.name || (lastSegment(url) ?? "New vault") });
        setPending(dto);
      } else {
        const v = await commands.createTeamVault(name.trim(), form);
        setSetup(null);
        await refresh();
        onClose();
        openVault(v.id);
      }
    } catch (e) {
      setSetup(null);
      const m = isAppError(e) ? e.message : errText(e);
      const notEmpty = isAppError(e) && e.kind === "NotEmpty";
      // A team vault there (not someone's personal one): name it and who to ask. Unreadable: the plain refusal.
      const found =
        notEmpty && mode === "create"
          ? await commands.foundTeamVault(form).then(
              (f) => (f.name && f.name !== "personal" ? f : null),
              () => null,
            )
          : null;
      setFail({ msg: m.replace(/^that address isn't empty.*/, "that address isn't empty"), notEmpty, found });
    } finally {
      if (live.current) setBusy(false);
    }
  }

  async function cancelSetup() {
    const id = waiting.current;
    waiting.current = null;
    setSetup(null);
    if (id) await commands.cancelVaultSetup(id).catch(() => {});
    onClose();
  }

  async function trust() {
    if (!pending) return;
    setBusy(true);
    setTrustErr(null);
    try {
      await commands.trustFirstUse(pending.vault_id);
      waiting.current = null;
      setSetup(null);
      await refresh();
      onClose();
    } catch (e) {
      setTrustErr(errText(e));
    } finally {
      if (live.current) setBusy(false);
    }
  }

  const repoLine = url
    .trim()
    .replace(/^[a-z+]+:\/\//i, "")
    .replace(/^[^@/]*@/, "")
    .replace(/\.git$/, "");

  if (added) return <AddedQuietly dto={added} subtitle={repoLine} onClose={onClose} />;

  if (pending)
    return (
      <Flyover
        title="Add team vault"
        subtitle={repoLine}
        onClose={() => void cancelSetup()}
        footer={
          <>
            <button type="button" className="btn" onClick={() => void cancelSetup()}>
              Cancel setup
            </button>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void trust()}>
              Trust and finish
            </button>
          </>
        }
      >
        <FirstSync dto={pending} error={trustErr} />
      </Flyover>
    );

  return (
    <Flyover
      title="Add team vault"
      subtitle={mode === "clone" ? "clone from a URL" : "create a new one"}
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={gap} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="add-vault"
            className="btn btn-primary"
            disabled={busy || !!gap}
            title={gap ?? undefined}
          >
            {fail && mode === "clone" ? "Try again" : label}
          </button>
        </>
      }
    >
      <form
        id="add-vault"
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {fail?.found && <VaultFound found={fail.found} onInvite={() => (onClose(), openJoin())} />}
        {fail && !fail.found && (
          <Callout as="div" tone="warn" className="v-fail" role="alert">
            <b>
              Couldn't {mode === "clone" ? "clone" : "create"}: {fail.msg}.
            </b>{" "}
            {fail.notEmpty
              ? "Choose an empty address, or clone it instead."
              : "Check the repository address, your sign-in, and that you have read and write access, then try again. Nothing was saved."}
            {fail.notEmpty && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  setMode("clone");
                  setFail(null);
                }}
              >
                Clone it instead
              </button>
            )}
          </Callout>
        )}
        <Segmented
          mode="radio"
          aria-label="Team vault"
          options={[
            { value: "clone", label: "Clone existing" },
            { value: "create", label: "Create new" },
          ]}
          value={mode}
          disabled={busy}
          onChange={(m) => {
            setMode(m);
            setFail(null);
          }}
        />
        <p>
          {mode === "clone"
            ? "A team vault lives in a repository your team shares. Hopkeel downloads it, checks who signed every change, and only then shows its hosts."
            : "Start a team vault in an empty repository. Hopkeel sets it up and signs the first version."}
        </p>
        {mode === "create" && (
          <SecCard title="Vault">
            <label>
              Vault name
              <input value={name} onChange={(e) => setName(e.target.value)} />
            </label>
          </SecCard>
        )}
        <SecCard title={`Repository${url.trim() ? (https ? " · HTTPS" : " · SSH") : ""}`}>
          <label>
            Repository address
            <input
              className="mono"
              value={url}
              spellCheck={false}
              aria-invalid={fail?.notEmpty ? true : undefined}
              aria-describedby="add-url-help"
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          {fail?.notEmpty && <span className="err small">This address already holds changes.</span>}
          <span className="hint dim small" id="add-url-help">
            {mode === "clone"
              ? "ssh (git@… or ssh://) or https://. Hopkeel needs read and write access."
              : "ssh or https. The address must be empty."}
          </span>
        </SecCard>
        <SecCard title="Sign in to the repository">
          <SignIn
            url={url}
            value={{ ...signin, choice: effectiveChoice(url, signin.choice) }}
            onChange={setSignin}
            named={named}
          />
        </SecCard>
        <WhoCanSee />
        {mode === "create" && (
          <Callout className="dim small">
            You'll be the first admin. Add people from Members &amp; access after it's created.
          </Callout>
        )}
        {busy && (
          <p role="status" className="dim small">
            {progress
              ? `step ${progress.step} of ${VAULT_SETUP_STEPS} · ${progress.label}`
              : mode === "clone"
                ? "Cloning…"
                : "Creating…"}
          </p>
        )}
      </form>
    </Flyover>
  );
}

/** The first-sync stepper (trust on first use): the admin fingerprints show before anything is trusted. */
function FirstSync({ dto, error }: Readonly<{ dto: FirstUseDto; error: string | null }>) {
  const at = dto.steps.findIndex((s) => s.state === "Current");
  const n = at < 0 ? dto.steps.length : at + 1;
  return (
    <>
      <p>
        First sync of <b>{dto.name}</b>.{at >= 0 && " Nothing is shown in Hosts until the access list is trusted."}
      </p>
      <section className="sec-card" aria-labelledby="first-sync" aria-live="polite">
        <div className="sec-head">
          <h3 id="first-sync">First sync</h3>
          <span className="dim small">
            step {n} of {VAULT_SETUP_STEPS}
          </span>
        </div>
        <ol className="v-steps">
          {dto.steps.map((s) => (
            <li key={s.label} data-state={s.state}>
              <span className="v-mark" aria-hidden="true" />
              <div>
                <div className="v-st">
                  {s.label}
                  <span className="v-sronly"> ({s.state.toLowerCase()})</span>
                </div>
                {s.detail && <div className="dim small">{s.detail}</div>}
                {s.state === "Current" && <TrustAdmins dto={dto} />}
              </div>
            </li>
          ))}
        </ol>
      </section>
      {error && (
        <p role="alert" className="err">
          {error}
        </p>
      )}
    </>
  );
}

/** "Compare Sam's fingerprint with Sam": the admins new since the vault was recorded, or every owner when none is. */
function compareLine(names: readonly string[]): string {
  if (names.length === 0) return "Compare the fingerprints with their owners, in person or on a call.";
  if (names.length === 1) return `Compare ${names[0]}'s fingerprint with ${names[0]}, in person or on a call.`;
  const owners = names.map((n) => `${n}'s`);
  const list = `${owners.slice(0, -1).join(", ")} and ${owners[owners.length - 1]}`;
  return `Compare ${list} fingerprints with them, in person or on a call.`;
}

/** The trust step's admins. When they changed since the vault was recorded, the new ones are marked and named. */
function TrustAdmins({ dto }: Readonly<{ dto: FirstUseDto }>) {
  const changed = dto.recorded.type === "Changed" ? dto.recorded : null;
  const isNew = (fp: string) => changed?.new_admins.includes(fp) ?? false;
  const newNames = [...new Set(dto.admins.filter((a) => isNew(a.fingerprint)).map((a) => a.name))];
  return (
    <>
      <p className="dim small">
        From now on Hopkeel only accepts changes these admin devices allow. {compareLine(newNames)}
      </p>
      {changed && (
        <p className="v-msg">
          This vault's admins have changed since it was added on {changed.added_on}. Its admins now:
        </p>
      )}
      <ul className="v-admins">
        {dto.admins.map((a) => (
          <li key={a.fingerprint} data-new={isNew(a.fingerprint) || undefined}>
            <span>
              <span className="v-admin-name">{a.name}</span> · {a.device}
              {a.signed_anchor && <span className="v-anchor">signed the first version</span>}
            </span>
            <span className="mono">{a.fingerprint}</span>
            {isNew(a.fingerprint) && <span className="v-new">New</span>}
          </li>
        ))}
      </ul>
    </>
  );
}

/** How long the ticked-through stepper of a vault added without asking stays before it closes. */
export const ADDED_CLOSE_MS = 1600;

/** A vault whose admins match the record: the stepper ticked through, no question and no button, then it closes. */
function AddedQuietly({
  dto,
  subtitle,
  onClose,
}: Readonly<{ dto: FirstUseDto; subtitle: string; onClose: () => void }>) {
  useEffect(() => {
    const t = window.setTimeout(onClose, ADDED_CLOSE_MS);
    return () => window.clearTimeout(t);
  }, [onClose]);
  return (
    <Flyover title="Add team vault" subtitle={subtitle} onClose={onClose}>
      <FirstSync dto={dto} error={null} />
    </Flyover>
  );
}

/** Board FirstRunVaultFound: Create new found a team vault at the address. Its name, the two ways in, and who to ask. */
function VaultFound({ found, onInvite }: Readonly<{ found: FoundVaultDto; onInvite: () => void }>) {
  return (
    <section className="fr-guide" role="alert" aria-labelledby="fr-vf-h">
      <h3 id="fr-vf-h">This address already holds a team vault: {found.name}</h3>
      <p className="dim">Only its members can open it, and this computer isn't one yet. Choose what fits you:</p>
      <MemberRoutes
        pairText={`Pair this computer with that device. ${found.name} comes across with your other vaults.`}
        inviteText="Paste it to ask to join. An admin approves, then Hopkeel finishes joining on its own."
        onInvite={onInvite}
      />
      <p className="fr-small dim">
        <b>Neither</b>
        <br />
        {`Ask an admin of ${found.name}${found.admins.length > 0 ? ` (${orList(found.admins)})` : ""} for an invite.`}
      </p>
    </section>
  );
}

import type { AppError, KiPrompt, MismatchDetails, PinSource, PromptRequest } from "../bindings";

// Guards for data arriving over IPC (TS-10). Records keyed by a union make the compiler flag a new variant.

type Obj = Record<string, unknown>;
const isObj = (x: unknown): x is Obj => typeof x === "object" && x !== null && !Array.isArray(x);
const isStr = (x: unknown): x is string => typeof x === "string";
const isPort = (x: unknown) => typeof x === "number" && Number.isInteger(x) && x >= 0 && x <= 65535;
const allStr = (x: unknown): x is string[] => Array.isArray(x) && x.every(isStr);
const has = (o: object, k: string) => Object.prototype.hasOwnProperty.call(o, k);

const PIN_SOURCES: Record<PinSource, true> = { Vault: true, UserFile: true, Revoked: true };
const isPinSource = (x: unknown): x is PinSource => isStr(x) && has(PIN_SOURCES, x);

function isMismatchDetails(x: unknown): x is MismatchDetails {
  return (
    isObj(x) &&
    isStr(x.hop) &&
    isStr(x.host) &&
    isPort(x.port) &&
    isStr(x.presented) &&
    allStr(x.expected) &&
    Array.isArray(x.sources) &&
    x.sources.every(isPinSource)
  );
}

/** A command rejection (TB-01): `{ kind, message, details }`, with `details` null or host-key mismatch fields. */
export function isAppError(x: unknown): x is AppError {
  return isObj(x) && isStr(x.kind) && isStr(x.message) && (x.details === null || isMismatchDetails(x.details));
}

/** Anything a command rejected with, as an AppError; a malformed rejection keeps its text under kind "Error". */
export const toAppError = (x: unknown): AppError =>
  isAppError(x) ? x : { kind: "Error", message: isObj(x) && isStr(x.message) ? x.message : String(x), details: null };

const isKiPrompt = (x: unknown): x is KiPrompt =>
  isObj(x) &&
  isStr(x.text) &&
  typeof x.echo === "boolean" &&
  (x.vault_code === null || isStr(x.vault_code)) &&
  (x.rejected_note === null || isStr(x.rejected_note));

const KIND_CHECKS: Record<PromptRequest["kind"]["type"], (k: Obj) => boolean> = {
  HostKey: (k) => isStr(k.hop) && isStr(k.host) && isPort(k.port) && isStr(k.fingerprint) && isStr(k.randomart),
  KeyboardInteractive: (k) =>
    isStr(k.hop) && isStr(k.name) && isStr(k.instructions) && Array.isArray(k.prompts) && k.prompts.every(isKiPrompt),
  Passphrase: (k) => isStr(k.hop),
};

const isKindType = (t: unknown): t is keyof typeof KIND_CHECKS => isStr(t) && has(KIND_CHECKS, t);

/** A `prompt` event payload: a non-empty `prompt_id` and a known `kind` with its fields. */
export function isPromptRequest(x: unknown): x is PromptRequest {
  if (!isObj(x) || !isStr(x.prompt_id) || x.prompt_id === "" || !isObj(x.kind)) return false;
  if (x.attempt != null && !isStr(x.attempt)) return false;
  const t = x.kind.type;
  return isKindType(t) && KIND_CHECKS[t](x.kind);
}

// The local terminal's device-local settings (in hopline.settings.v1): their shape and checks. The backend re-validates
// all of it, so these checks only catch mistakes early and keep a damaged store from being sent.
export const MAX_ARGS = 16;
export const MAX_ARG_CHARS = 256;
const MAX_PATH = 4096;

/** Empty shell or folder (and no args) means the detected default. */
export type LocalSettings = { readonly shell: string; readonly args: readonly string[]; readonly cwd: string };
export const LOCAL_DEFAULTS: LocalSettings = { shell: "", args: [], cwd: "" };

/** `/…` on Unix; `C:\…` or `\\server\…` on Windows. */
const isAbsolute = (p: string) => p.startsWith("/") || /^[A-Za-z]:[\\/]/.test(p) || p.startsWith("\\\\");

/** The inline error for a shell or folder path, or null when it is fine (empty is the default). */
export function pathError(p: string, what: "shell" | "folder"): string | null {
  if (!p) return null;
  if ([...p].length > MAX_PATH || p.includes("\0")) return "That path is too long.";
  if (!isAbsolute(p))
    return what === "shell" ? "Use a full path, such as /bin/zsh." : "Use a full path, such as /home/me.";
  return null;
}

export function argsError(args: readonly string[]): string | null {
  if (args.length > MAX_ARGS) return `At most ${MAX_ARGS} arguments.`;
  if (args.some((a) => [...a].length > MAX_ARG_CHARS || a.includes("\0")))
    return `Each argument is at most ${MAX_ARG_CHARS} characters.`;
  return null;
}

// shortcut: arguments are split on whitespace, so one argument cannot contain a space; add quoting if anyone needs it.
export const splitArgs = (text: string): string[] => text.split(/\s+/).filter(Boolean);

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

/** A stored value read back: each field that fails its check falls back to its default. */
export function toLocalSettings(v: unknown): LocalSettings {
  if (!isRecord(v)) return LOCAL_DEFAULTS;
  const { shell, args, cwd } = v;
  const okArgs = Array.isArray(args) && args.every((a): a is string => typeof a === "string") && !argsError(args);
  return {
    shell: typeof shell === "string" && !pathError(shell, "shell") ? shell : "",
    args: okArgs ? args : [],
    cwd: typeof cwd === "string" && !pathError(cwd, "folder") ? cwd : "",
  };
}

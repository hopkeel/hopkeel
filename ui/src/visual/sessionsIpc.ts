// Task 20: the mocked backend for the M3Sessions scenes (visual/sessions.tsx): Run on connect in prod-db's editor,
// inherited from its prod folder, and Save output's commands.
import type { FolderSettingsForm, HostForm, SnippetDto } from "../bindings";
import { NONE } from "./devicesIpc";

const SCENE = new URLSearchParams(location.search).get("s") ?? "";
export const SESSIONS = SCENE.startsWith("sess-");

export const SESSION_SNIPPETS: SnippetDto[] = [
  { id: "sn-env", vault_id: "v", label: "Load GPU env", body: "source /opt/rocm/env.sh\n" },
  { id: "sn-tail", vault_id: "v", label: "Tail training log", body: "tail -f /var/log/train/{{run_name}}.log\n" },
  { id: "sn-disk", vault_id: "v", label: "Check disk", body: "df -h\n" },
];

const HOST: HostForm = {
  id: "h-prod-db",
  vault_id: "v",
  label: "prod-db",
  hostname: "10.0.4.12",
  port: null,
  username: "deploy",
  folder: ["prod", "databases"],
  identity: null,
  no_identity: false,
  jump: null,
  env: {},
  startup_snippet: null,
  tags: ["postgres", "prod"],
  terminal: null,
  detect_os: null,
  agent_forward: null,
  proxy: null,
  no_proxy: false,
};

const folder = (startup_snippet: string | null): FolderSettingsForm => ({
  identity: null,
  no_identity: false,
  jump: null,
  env: null,
  startup_snippet,
  terminal: null,
  detect_os: null,
  agent_forward: null,
  proxy: null,
  no_proxy: false,
});

export function sessionsResult(cmd: string, args: unknown): unknown {
  if (!SESSIONS) return NONE;
  if (cmd === "list_snippets") return SESSION_SNIPPETS;
  if (cmd === "get_host") return HOST;
  if (cmd === "get_folder_settings") {
    const path = args && typeof args === "object" && "folder" in args ? args.folder : null;
    return folder(Array.isArray(path) && path.length === 1 && path[0] === "prod" ? "sn-env" : null);
  }
  if (cmd === "start_output_save" || cmd === "stop_output_save") return null;
  return NONE;
}

import { beforeEach, describe, expect, it } from "vitest";
import type { EditRefDto, IdentitySummary, KeySummary, VaultSummaryDto } from "../bindings";
import { host } from "../extensions/testManifest";
import { useHosts } from "../state/hosts";
import { useUi } from "../state/ui";
import { refItems, sessionEditItems } from "./editTargets";

const vault = (id: string, p: Partial<VaultSummaryDto> = {}) =>
  // why: only id, role and read_only matter to these predicates
  ({
    id,
    name: id,
    role: "owner",
    read_only: false,
    state: { type: "UpToDate" },
    joining: null,
    ...p,
  }) as VaultSummaryDto;
const ident = (id: string, vault_id = "v"): IdentitySummary => ({
  id,
  label: id,
  username: "ops",
  auth_type: "agent",
  vault_id,
});
const key = (id: string, vault_id = "v") =>
  // why: only id and vault_id matter here
  ({ id, label: id, vault_id }) as KeySummary;

beforeEach(() => {
  useHosts.setState({
    hosts: [
      host({ id: "h1", folder: ["prod", "db"], identity: "ops", identity_id: "i1" }),
      host({ id: "top", folder: [] }),
      host({ id: "t1", vault_id: "team", folder: ["gpu"] }),
      host({ id: "ro", vault_id: "old" }),
      host({ id: "jump", label: "bastion" }),
    ],
    identities: [ident("i1")],
    keys: [key("k1"), key("k2", "team")],
    vaults: [vault("v"), vault("team", { role: "admin" }), vault("old", { role: "member", read_only: true })],
    vault: { id: "v", name: "Personal" } as never, // why: only the id is read
    navVault: null,
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null, editorGone: null, itemFocus: null });
});

const ids = (xs: readonly { id: string }[]) => xs.map((x) => x.id);

describe("sessionEditItems", () => {
  it("offers host, identity and folder settings for a saved host, opening each editor", () => {
    const items = sessionEditItems("h1");
    expect(items.map((i) => i.label)).toEqual(["Edit host…", "Edit identity…", "Edit folder settings…"]);
    items[0]?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [] });
    items[1]?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
    items[2]?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "folder", folder: ["prod", "db"] });
  });

  it("leaves out what doesn't exist: no identity, the top level, a local or deleted host", () => {
    expect(ids(sessionEditItems("top"))).toEqual(["edit-host"]);
    expect(sessionEditItems(null)).toEqual([]);
    expect(sessionEditItems("gone")).toEqual([]);
    // An identity id the list no longer has (deleted) is left out.
    useHosts.setState({ identities: [] });
    expect(ids(sessionEditItems("h1"))).toEqual(["edit-host", "edit-folder"]);
  });

  it("tells jump hosts that share a name apart by their address (review M5)", () => {
    useHosts.setState((st) => ({
      hosts: [
        ...st.hosts.map((x) =>
          x.id === "top" ? { ...x, chain_labels: ["bastion", "bastion"], chain_ids: ["jump", "jump2"] } : x,
        ),
        host({ id: "jump2", label: "bastion", hostname: "10.9.9.9" }),
      ],
    }));
    const labels = sessionEditItems("top").map((i) => i.label);
    const first = useHosts.getState().hosts.find((x) => x.id === "jump")?.hostname;
    expect(labels).toEqual(["Edit host…", `Edit bastion (${first})…`, "Edit bastion (10.9.9.9)…"]);
  });

  it("hides everything in a read-only vault", () => {
    expect(sessionEditItems("ro")).toEqual([]);
  });

  it("opens a team host's folder in its own vault without switching the open vault", () => {
    const items = sessionEditItems("t1");
    items.find((i) => i.id === "edit-folder")?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "folder", folder: ["gpu"], vaultId: "team" });
    items.find((i) => i.id === "edit-host")?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "host", id: "t1", folder: [] });
    expect(useHosts.getState().navVault).toBeNull();
  });

  it("asks before discarding a dirty editor", () => {
    useUi.setState({ editor: { kind: "identity", id: "i1" }, editorDirty: "ops" });
    sessionEditItems("h1")[0]?.onClick();
    expect(useUi.getState().discardAsk).toEqual({ next: { kind: "host", id: "h1", folder: [] } });
    expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
  });
});

describe("refItems", () => {
  const refs: EditRefDto[] = [
    { kind: "host", id: "h1", label: "prod-db" },
    { kind: "identity", id: "i1", label: "ops" },
    { kind: "folder", folder: ["prod"] },
    { kind: "snippet", id: "s1", label: "uptime" },
    { kind: "key", id: "k1", label: "deploy" },
    { kind: "tunnel", id: "t", label: "pg", host: "h1", folder: null },
  ];

  it("names each thing and opens its editor", () => {
    const items = refItems(refs, "v");
    expect(items.map((i) => i.label)).toEqual([
      "Edit host prod-db…",
      "Edit identity ops…",
      "Edit folder settings… (prod)",
      "Edit snippet uptime…",
      "Edit key deploy…",
      "Edit tunnel pg…",
    ]);
    items[5]?.onClick();
    expect(useUi.getState().editor).toEqual({ kind: "host", id: "h1", folder: [], section: "tunnels" });
    items[3]?.onClick();
    expect(useUi.getState().itemFocus).toEqual({ kind: "snippet", id: "s1" });
    items[4]?.onClick();
    expect(useUi.getState().itemFocus).toEqual({ kind: "key", id: "k1" });
  });

  it("a tunnel at the top level opens no folder settings (review M10)", () => {
    expect(refItems([{ kind: "tunnel", id: "t", label: "pg", host: null, folder: [] }], "v")).toEqual([]);
  });

  it("offers nothing in a read-only vault, and no key outside the vault in view", () => {
    expect(refItems(refs, "old")).toEqual([]);
    expect(ids(refItems([{ kind: "key", id: "k2", label: "x" }], "team"))).toEqual([]);
  });
});

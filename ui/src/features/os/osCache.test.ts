import { beforeEach, expect, it } from "vitest";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { OS_KEY, readOs, rememberOs, useOsCache } from "./osCache";

const good = {
  id: "ubuntu",
  idLike: ["debian"],
  pretty: "Ubuntu 24.04 LTS",
  kernel: "Linux 6.8",
  arch: "x86_64",
  detectedAt: 1,
};
const host = (id: string) => ({ id }) as HostSummary; // why: only the id matters to the prune

beforeEach(() => {
  localStorage.clear();
  useOsCache.setState({ entries: {} });
  useHosts.setState({ hosts: [], loaded: false });
});

it("reads valid entries and drops malformed ones one by one", () => {
  localStorage.setItem(
    OS_KEY,
    JSON.stringify({
      h1: good,
      h2: { ...good, id: "Bad Id" },
      h3: { ...good, idLike: "debian" },
      h4: { ...good, pretty: "x".repeat(81) },
      h5: { ...good, kernel: 3 },
      h6: { ...good, detectedAt: "today" },
      h7: null,
      h8: { ...good, kernel: null, arch: null, idLike: [] },
      h9: { ...good, pretty: "😀".repeat(80) },
    }),
  );
  expect(readOs()).toEqual({
    h1: {
      id: "ubuntu",
      id_like: ["debian"],
      pretty: "Ubuntu 24.04 LTS",
      kernel: "Linux 6.8",
      arch: "x86_64",
      detectedAt: 1,
    },
    h8: { id: "ubuntu", id_like: [], pretty: "Ubuntu 24.04 LTS", kernel: null, arch: null, detectedAt: 1 },
    h9: {
      id: "ubuntu",
      id_like: ["debian"],
      pretty: "😀".repeat(80),
      kernel: "Linux 6.8",
      arch: "x86_64",
      detectedAt: 1,
    },
  });
});

it("re-sanitises stored text on read, as the core cleaned it", () => {
  localStorage.setItem(
    OS_KEY,
    JSON.stringify({
      h1: { ...good, pretty: "Ubuntu\u202e 24.04\u0007\nLTS ", kernel: "\u200b", arch: " x86_64\u2066" },
    }),
  );
  expect(readOs().h1).toMatchObject({ pretty: "Ubuntu 24.04 LTS", kernel: null, arch: "x86_64" });
});

it("an unreadable or wrong-shaped store reads as empty", () => {
  localStorage.setItem(OS_KEY, "{not json");
  expect(readOs()).toEqual({});
  localStorage.setItem(OS_KEY, JSON.stringify([good]));
  expect(readOs()).toEqual({});
});

it("remembers per host and round-trips through storage", () => {
  rememberOs("h1", { id: "alpine", id_like: [], pretty: "Alpine Linux v3.20", kernel: "Linux 6.6", arch: null }, 42);
  expect(JSON.parse(localStorage.getItem(OS_KEY) ?? "")).toEqual({
    h1: { id: "alpine", idLike: [], pretty: "Alpine Linux v3.20", kernel: "Linux 6.6", arch: null, detectedAt: 42 },
  });
  expect(readOs()).toEqual(useOsCache.getState().entries);
});

it("prunes deleted hosts only once the host list has loaded", () => {
  rememberOs("h1", { id: "alpine", id_like: [], pretty: "", kernel: null, arch: null }, 1);
  rememberOs("h2", { id: "arch", id_like: [], pretty: "", kernel: null, arch: null }, 1);
  useHosts.setState({ hosts: [] }); // not loaded yet (or locked): kept
  expect(Object.keys(useOsCache.getState().entries)).toEqual(["h1", "h2"]);
  useHosts.setState({ hosts: [host("h2")], loaded: true });
  expect(Object.keys(useOsCache.getState().entries)).toEqual(["h2"]);
  expect(Object.keys(readOs())).toEqual(["h2"]);
});

import { expect, it } from "vitest";
import { serverName } from "./serverName";

it("names the server from the vault's sync address, else 'the sync server'", () => {
  expect(serverName("git@gitlab.example.com:team/vault.git")).toBe("gitlab.example.com");
  expect(serverName("ssh://git@code.example.org:2222/team/vault.git")).toBe("code.example.org");
  expect(serverName("https://priya@forge.example.net/team/vault.git")).toBe("forge.example.net");
  expect(serverName("https://[2001:db8::1]/v.git")).toBe("[2001:db8::1]");
  for (const none of [null, undefined, "", "  ", "/srv/vault.git", "./vault.git", "C:/vaults/v.git", "~/v.git"]) {
    expect(serverName(none)).toBe("the sync server");
  }
});

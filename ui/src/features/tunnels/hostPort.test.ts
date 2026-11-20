import { describe, expect, it } from "vitest";
import { formatHostPort, parseHostPort } from "./hostPort";

describe("parseHostPort", () => {
  it.each([
    ["127.0.0.1:8080", "127.0.0.1", 8080],
    ["  db.internal:5432  ", "db.internal", 5432],
    ["[::1]:8080", "::1", 8080],
    ["[fe80::1%eth0]:22", "fe80::1%eth0", 22],
    ["localhost:65535", "localhost", 65535],
  ])("reads %s", (t, host, port) => expect(parseHostPort(t, 1)).toEqual({ ok: true, host, port }));

  it.each([
    ["", "Enter a host"],
    [":80", "Enter a host"],
    ["[]:80", "Enter a host"],
    ["db.internal", "Add a port: host:port"],
    ["db.internal:", "Port must be 1–65535"],
    ["db.internal:70000", "Port must be 1–65535"],
    ["db.internal:0", "Port must be 1–65535"],
    ["db.internal:8a", "Port must be 1–65535"],
    ["::1:8080", "IPv6 in brackets: [::1]:8080"],
    ["[::1]8080", "Add a port: host:port"],
    ["my host:80", "No spaces in the host"],
  ])("refuses %j", (t, error) => expect(parseHostPort(t, 1)).toEqual({ ok: false, error }));

  it("allows port 0 where asked (pick a free port)", () => {
    expect(parseHostPort("127.0.0.1:0", 0)).toEqual({ ok: true, host: "127.0.0.1", port: 0 });
    // And then says so when the port is out of range.
    expect(parseHostPort("127.0.0.1:70000", 0)).toEqual({ ok: false, error: "Port must be 0–65535" });
  });
});

it("formats with brackets for IPv6", () => {
  expect(formatHostPort("::1", 8080)).toBe("[::1]:8080");
  expect(formatHostPort("127.0.0.1", 15432)).toBe("127.0.0.1:15432");
});

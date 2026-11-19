import { expect, it } from "vitest";
import { isAppError, isPromptRequest, toAppError } from "./guards";

const mismatch = {
  hop: "db",
  host: "10.0.0.5",
  port: 22,
  presented: "SHA256:new",
  expected: ["SHA256:old"],
  sources: ["Vault", "UserFile"],
};

it("isAppError accepts command rejections and refuses anything else", () => {
  expect(isAppError({ kind: "Io", message: "disk gone", details: null })).toBe(true);
  expect(isAppError({ kind: "HostKeyMismatch", message: "m", details: mismatch })).toBe(true);
  for (const bad of [
    null,
    "boom",
    new Error("boom"),
    { kind: "Io" },
    { kind: 1, message: "m", details: null },
    { kind: "Io", message: "m" }, // details is always present, null when unused
    { kind: "HostKeyMismatch", message: "m", details: { ...mismatch, port: "22" } },
    { kind: "HostKeyMismatch", message: "m", details: { ...mismatch, sources: ["Elsewhere"] } },
  ])
    expect(isAppError(bad), JSON.stringify(bad)).toBe(false);
});

it("toAppError keeps a valid error and wraps anything else", () => {
  const e = { kind: "Io", message: "disk gone", details: null };
  expect(toAppError(e)).toBe(e);
  expect(toAppError(new Error("boom"))).toEqual({ kind: "Error", message: "boom", details: null });
  expect(toAppError("nope")).toEqual({ kind: "Error", message: "nope", details: null });
  expect(toAppError({ kind: "Io", message: "near miss" }).message).toBe("near miss");
});

it("isPromptRequest checks the id and every field of the kind", () => {
  const hk = { type: "HostKey", hop: "h", host: "x", port: 22, fingerprint: "SHA256:a", randomart: "+--+" };
  const ki = {
    type: "KeyboardInteractive",
    hop: "h",
    name: "",
    instructions: "",
    prompts: [{ text: "OTP", echo: false, vault_code: "482913", rejected_note: null }],
  };
  expect(isPromptRequest({ prompt_id: "p1", kind: hk })).toBe(true);
  expect(isPromptRequest({ prompt_id: "p2", kind: ki })).toBe(true);
  expect(isPromptRequest({ prompt_id: "p3", kind: { type: "Passphrase", hop: "h" } })).toBe(true);
  expect(isPromptRequest({ prompt_id: "p4", kind: { type: "Passphrase", hop: "h" }, attempt: "a" })).toBe(true);
  for (const bad of [
    null,
    { kind: hk },
    { prompt_id: "", kind: hk },
    { prompt_id: "p", kind: { ...hk, port: 70000 } },
    { prompt_id: "p", kind: { ...ki, prompts: [{ text: "OTP" }] } },
    {
      prompt_id: "p",
      kind: { ...ki, prompts: [{ text: "OTP", echo: false, vault_code: 482913, rejected_note: null }] },
    },
    { prompt_id: "p", kind: { ...ki, prompts: [{ text: "OTP", echo: false, vault_code: null }] } },
    {
      prompt_id: "p",
      kind: { ...ki, prompts: [{ text: "OTP", echo: false, vault_code: null, rejected_note: true }] },
    },
    { prompt_id: "p", kind: { type: "Passphrase" } },
    { prompt_id: "p", kind: { type: "Passphrase", hop: "h" }, attempt: 7 },
    { prompt_id: "p", kind: { type: "toString", hop: "h" } },
    { prompt_id: "p", kind: { type: "Shell", hop: "h" } },
  ])
    expect(isPromptRequest(bad), JSON.stringify(bad)).toBe(false);
});

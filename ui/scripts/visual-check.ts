// App visual check (Task V): renders each harness scene (visual.html?s=<scene>) in headless Chrome at its size, saves
// a PNG to .superpowers/tools/vqa/app-shots/, runs the board checker (.superpowers/tools/vqa/check.js) on the live
// page and prints its findings. Exit 1 on any finding. Usage: bun scripts/visual-check.ts [scene...]
// Drives Chrome over the DevTools protocol with Bun's own WebSocket, so it needs no dependency.
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createServer } from "vite";

const UI = resolve(import.meta.dir, "..");
const VQA = resolve(UI, "../.superpowers/tools/vqa");
const OUT = join(VQA, "app-shots");
const CHROME = process.env.CHROME ?? "/usr/bin/google-chrome";

/** Scene name (the `?s=` value), window size, and an element to hold in :hover (forced through DevTools). */
const SCENES: [string, number, number, string?][] = [
  ["flyover-new", 1400, 820],
  ["flyover-new-min", 1400, 820],
  ["flyover-tunnels", 1400, 820],
  ["flyover-gone", 1400, 820],
  ["flyover-discard", 1400, 820],
  ["connect-lost", 1400, 820],
  ["connect-retry", 1400, 820],
  ["connect-gaveup", 1400, 820],
  ["connect-lost-split", 1400, 820],
  ["connect-retry-split", 1400, 820],
  ["connect-gaveup-split", 1400, 820],
  ["xfer", 1400, 820],
  ["xfer-strip", 1400, 820],
  ["xfer-done", 1400, 820],
  ["xfer-cancel", 1400, 820],
  ["keys-rename", 1400, 820],
  ["keys-rename-hover", 1400, 820, ".rn"],
  ["keys-rename-edit", 1400, 820],
  ["keys-rename-error", 1400, 820],
  ["keys-menu", 1400, 820],
  ["clip-folder", 1400, 820],
  ["clip-host", 1400, 820],
  ["clip-blank", 1400, 820],
  ["clip-status", 1400, 820],
  ["clip-refused", 1400, 820],
  ["status-run", 1400, 820],
  ["status-keys", 1400, 820],
  ["docker-logs", 1400, 820],
];

/** Findings looked at and kept on purpose (Task V report): printed, but they do not fail the run. */
const ACCEPTED: [RegExp, string][] = [
  [/^WRAP: span\.irow-label /, "the flyover's label column is 100 px by design (hosts.css .flyover .irow)"],
  [/^WRAP: td\.mono ".*›/, "a route wraps at its hop separators when the flyover narrows the list"],
];

const want = process.argv.slice(2);
// Named scenes keep their size; any other harness scene runs at 1400x820.
const scenes = want.length
  ? want.map((w): [string, number, number, string?] => SCENES.find(([s]) => s === w) ?? [w, 1400, 820])
  : SCENES;
const CHECK = readFileSync(join(VQA, "check.js"), "utf8");
mkdirSync(OUT, { recursive: true });

const vite = await createServer({ root: UI, logLevel: "error", server: { port: 1430, strictPort: false } });
await vite.listen();
const base = vite.resolvedUrls?.local[0] ?? "http://localhost:1430/";

const profile = mkdtempSync(join(tmpdir(), "hopline-vqa-"));
const chrome = Bun.spawn(
  [
    CHROME,
    "--headless=new",
    "--disable-gpu",
    "--hide-scrollbars",
    "--no-first-run",
    "--no-default-browser-check",
  ].concat([`--user-data-dir=${profile}`, "--remote-debugging-port=0", "about:blank"]),
  { stdout: "ignore", stderr: "ignore" },
);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let port = "";
for (let i = 0; i < 100 && !port; i++) {
  await sleep(100);
  try {
    port = readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0] ?? "";
  } catch {
    // not written yet
  }
}
const targets = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()) as {
  type: string;
  webSocketDebuggerUrl: string;
}[];
const page = targets.find((t) => t.type === "page");
if (!page) throw new Error("no Chrome page target");
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r, { once: true }));
let seq = 0;
const waiting = new Map<number, (v: { result?: Record<string, unknown>; error?: { message: string } }) => void>();
// Uncaught page errors of the current scene: a crashed panel can otherwise look clean.
let thrown: string[] = [];
ws.addEventListener("message", (e) => {
  const m = JSON.parse(String(e.data)) as {
    id?: number;
    method?: string;
    params?: { exceptionDetails?: { text?: string; exception?: { description?: string } } };
    result?: Record<string, unknown>;
    error?: { message: string };
  };
  if (m.id !== undefined) waiting.get(m.id)?.(m);
  const x = m.method === "Runtime.exceptionThrown" ? m.params?.exceptionDetails : undefined;
  if (x) thrown.push(`${x.text ?? ""} ${x.exception?.description?.split("\n")[0] ?? ""}`.trim());
});
const send = async (method: string, params: Record<string, unknown> = {}) => {
  const id = ++seq;
  ws.send(JSON.stringify({ id, method, params }));
  const m = await new Promise<{ result?: Record<string, unknown>; error?: { message: string } }>((r) =>
    waiting.set(id, r),
  );
  if (m.error) throw new Error(`${method}: ${m.error.message}`);
  return m.result ?? {};
};
const evaluate = async (expression: string) => {
  const r = await send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  return (r.result as { value?: unknown } | undefined)?.value;
};
const until = async (expression: string, ms: number) => {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) if (await evaluate(expression)) return true;
  return false;
};

await send("Runtime.enable");
let failed = 0;
await send("DOM.enable");
await send("CSS.enable");
for (const [scene, width, height, hover] of scenes) {
  await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  // Each scene starts from empty storage: saved tabs and settings from the scene before would be restored. Leave the
  // page first, since it saves its tabs as it unloads.
  await send("Page.navigate", { url: "about:blank" });
  await until("location.href === 'about:blank' && document.readyState === 'complete'", 5000);
  await send("Storage.clearDataForOrigin", { origin: new URL(base).origin, storageTypes: "all" });
  await send("Page.navigate", { url: `${base}visual.html?s=${scene}` });
  thrown = [];
  const ready = await until("document.documentElement.dataset.visualReady === '1'", 20_000);
  if (hover) {
    const { root } = (await send("DOM.getDocument")) as { root: { nodeId: number } };
    const { nodeId } = (await send("DOM.querySelector", { nodeId: root.nodeId, selector: hover })) as {
      nodeId: number;
    };
    if (nodeId) await send("CSS.forcePseudoState", { nodeId, forcedPseudoClasses: ["hover"] });
  }
  await sleep(600); // transitions and the docker poll settle
  // The checker's root is #root by default; portaled dialogs and menus live beside it, so check the whole body.
  // An open modal marks the rest of the page aria-hidden, which the checker reads as decoration and skips: unmark
  // what holds controls (decoration never does; no visual change) so the page under a dialog is checked too.
  await evaluate(
    "document.body.dataset.vqaRoot = ''; document.getElementById('vqa')?.remove();" +
      "document.querySelectorAll('[aria-hidden=true]').forEach((e) => " +
      "e.querySelector('button,input,select,textarea,a[href],[tabindex]') && e.removeAttribute('aria-hidden'))",
  );
  await evaluate(CHECK);
  await until("!!document.getElementById('vqa')", 5000);
  const res = String(await evaluate("document.getElementById('vqa').textContent"))
    .split("\n")
    .slice(1);
  if (process.env.VQA_EVAL) console.log(await evaluate(process.env.VQA_EVAL)); // debugging aid: inspect a scene
  const shot = await send("Page.captureScreenshot", { format: "png" });
  const png = join(OUT, `${scene}.png`);
  await Bun.write(png, Buffer.from(String(shot.data), "base64"));
  const crashed = Number(await evaluate("document.querySelectorAll('.panel-error').length"));
  const lines = [
    ...(ready ? [] : ["NOT READY: the scene never set data-visual-ready"]),
    ...thrown.map((t) => `THROWN: ${t}`),
    ...(crashed ? [`CRASHED: ${crashed} panel error boundary shown`] : []),
  ];
  const kept = res
    .filter((l) => l !== "CLEAN")
    .map((l) => {
      const why = ACCEPTED.find(([re]) => re.test(l))?.[1];
      return why ? `accepted (${why}): ${l}` : l;
    });
  lines.push(...kept);
  const clean = lines.every((l) => l.startsWith("accepted "));
  if (!lines.length) lines.push("CLEAN");
  if (!clean) failed++;
  console.log(`== ${scene} (${width}x${height})\n${lines.map((l) => `  ${l}`).join("\n")}\n  png: ${png}`);
}

ws.close();
chrome.kill();
await vite.close();
rmSync(profile, { recursive: true, force: true });
console.log(failed ? `${failed} of ${scenes.length} scenes have findings` : `all ${scenes.length} scenes clean`);
process.exit(failed ? 1 : 0);

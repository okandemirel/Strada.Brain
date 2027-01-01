// Setups over HTTP against the original that no other fixture holds: each case has a home, an
// environment, a portal, programs and a provider sink of its own, and a run of raw requests. Kept
// are the answers, the provider calls, the lines printed and the `.env` left behind.
import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { dirname, join } from "node:path";
import { Duplex } from "node:stream";
import { fileURLToPath, pathToFileURL } from "node:url";
import { format } from "node:util";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { TOKEN, cases, type Case, type Step } from "./heldout-wizard-cases.js";
import { inJson, lay, windows } from "./windows.js";

const outer = process.env.HOME!;
const fixture = process.env.SB_REPLAY_OUT!;
pin({ now: 1_700_000_000_000 });
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => TOKEN;
syncBuiltinESMExports();

// The original runs from a copy, so that a case can say what portal lies beside it.
const repository = fileURLToPath(new URL("../../../../", import.meta.url));
const tree = join(outer, "tree");
cpSync(join(repository, "src"), join(tree, "src"), {
  recursive: true,
  filter: (path) => statSync(path).isDirectory() ? !path.endsWith("/web/static") : /\.(ts|json)$/.test(path) && !path.endsWith(".test.ts"),
});
cpSync(join(repository, "tsconfig.json"), join(tree, "tsconfig.json"));
cpSync(join(repository, "package.json"), join(tree, "package.json"));
symlinkSync(join(repository, "node_modules"), join(tree, "node_modules"));

let home = "";
const mask = (text: string) =>
  text.split(inJson(home)).join("<HOME>").split(home).join("<HOME>").split(encodeURIComponent(home)).join("<HOME_IN_URL>")
    .split(inJson(tree)).join("<TREE>").split(tree).join("<TREE>");
// `<x*3>` stands for `xxx`.
const long = (text: string) => text.replace(/<(.)\*(\d+)>/g, (_, letter: string, count: string) => letter.repeat(Number(count)));
const raw = (text: string) =>
  text.replaceAll("<HOME_IN_URL>", encodeURIComponent(home)).replaceAll("<HOME>", home);
// A body of JSON holds the folder as JSON writes it.
const here = (text: string) => {
  const sent = long(text);
  const end = sent.indexOf("\r\n\r\n");
  if (end < 0 || sent[end + 4] !== "{") return raw(sent);
  return raw(sent.slice(0, end + 4)) + sent.slice(end + 4).replaceAll("<HOME>", inJson(home));
};

let sink: { url: string; method: string; key: string }[] = [];
let answers: Case["sink"] = [];
globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
  const url = String((input as Request).url ?? input);
  const headers = new Headers(init?.headers ?? (input as Request).headers);
  sink.push({ url: mask(url), method: init?.method ?? "GET", key: headers.get("authorization") ?? headers.get("x-api-key") ?? "" });
  const found = (answers ?? []).find((a) => url.includes(a.match));
  if (!found) return new Response("{}", { status: 404 });
  return new Response(found.body, { status: found.status, headers: { "content-type": "application/json" } });
}) as typeof fetch;

let printed: string[] = [];
const real = console.log;
console.log = (...parts: unknown[]) => printed.push(mask(format(...parts)));
console.warn = () => {};
console.error = () => {};

let server: http.Server;
http.Server.prototype.listen = function (this: http.Server, ...args: unknown[]) {
  server = this;
  (args.at(-1) as () => void)();
  return this;
} as typeof server.listen;

/** Everything the server says to `request` until it closes or falls silent. */
function exchange(request: Buffer): Promise<string> {
  return new Promise((done) => {
    const got: Buffer[] = [];
    let finished = false;
    const end = () => {
      if (finished) return;
      finished = true;
      clearTimeout(never);
      socket.destroy();
      done(mask(Buffer.concat(got).toString("utf8").replace(/^Date: .*\r\n/gm, "")));
    };
    const never = setTimeout(end, 9000);
    let quiet: NodeJS.Timeout | undefined;
    const socket = new Duplex({
      read() {},
      write(chunk, _encoding, callback) {
        got.push(Buffer.from(chunk));
        clearTimeout(quiet);
        quiet = setTimeout(end, 120);
        callback();
      },
      final(callback) {
        callback();
        end();
      },
    });
    Object.assign(socket, { setTimeout() {}, setNoDelay() {}, setKeepAlive() {}, remoteAddress: "127.0.0.1" });
    socket.on("close", end);
    socket.on("error", end);
    server.emit("connection", socket);
    socket.push(request);
  });
}

const write = (path: string, text: string) => {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
};

async function main() {
  const { SetupWizard } = await import(pathToFileURL(join(tree, "src/core/setup-wizard.ts")).href);
  const clean = { PATH: process.env.PATH!, TMPDIR: process.env.TMPDIR!, TZ: "UTC", LANG: process.env.LANG! };
  const out = [];
  for (const [at, c] of cases.entries()) {
    home = join(outer, `h${at}`);
    mkdirSync(join(home, ".strada"), { recursive: true });
    mkdirSync(join(home, "bin"), { recursive: true });
    for (const program of ["claude", "codex", "npm", "git", "gh", "which"]) {
      write(join(home, "bin", program), `#!/bin/sh\n${c.programs?.[program] ?? "exit 1"}\n`);
      chmodSync(join(home, "bin", program), 0o755);
      lay(join(home, "bin", program));
    }
    for (const dir of c.dirs ?? []) mkdirSync(join(home, dir), { recursive: true });
    for (const [path, text] of Object.entries(c.files ?? {})) write(join(home, path), here(text));
    for (const [path, target] of Object.entries(c.links ?? {})) symlinkSync(here(target), join(home, path));
    for (const place of ["src/channels/web/static", "dist", "web-portal"]) rmSync(join(tree, place), { recursive: true, force: true });
    for (const [path, text] of Object.entries(c.tree ?? {})) write(join(tree, path), text);
    const env: Record<string, string> = {
      ...clean,
      PATH: windows ? join(home, "bin") : `${join(home, "bin")}:/usr/bin:/bin`,
      HOME: home,
      // `os.homedir()` there, and what starting a program takes.
      ...(windows ? { USERPROFILE: home, SystemRoot: process.env.SystemRoot!, ComSpec: process.env.ComSpec!, PATHEXT: process.env.PATHEXT! } : {}),
      STRADA_SOURCE_CHECKOUT: "false",
      STRADA_HOME: join(home, ".strada"),
      STRADA_INSTALL_ROOT: join(home, "install"),
    };
    for (const [key, value] of Object.entries(c.env ?? {})) env[key] = here(value);
    for (const key of Object.keys(process.env)) if (!(key in env)) delete process.env[key];
    Object.assign(process.env, env);
    sink = [];
    printed = [];
    answers = c.sink ?? [];

    const wizard = new SetupWizard({ port: 3999, allowedHosts: c.allowedHosts });
    await wizard.listen();
    const steps = [];
    for (const step of c.steps) {
      const mark = step.mark;
      if (mark) {
        if (mark[0] === "starting") wizard.markBootstrapStarting(mark[1]);
        if (mark[0] === "ready") wizard.markBootstrapReady(mark[1], mark[2]);
        if (mark[0] === "failed") wizard.markBootstrapFailed(here(mark[1]!));
        steps.push({ ...step });
        continue;
      }
      // A length stated as `#` is that of the body.
      const sent = here(step.request!);
      const body = sent.slice(sent.indexOf("\r\n\r\n") + 4);
      const bytes = Buffer.from(sent.replace("Content-Length: #", `Content-Length: ${Buffer.byteLength(body, step.latin1 ? "latin1" : "utf8")}`), step.latin1 ? "latin1" : "utf8");
      const recorded: Step & { response: string } = { ...step, response: await exchange(bytes) };
      steps.push(recorded);
    }
    const envPath = join(home, ".strada", ".env");
    const kept = existsSync(envPath) && statSync(envPath).isFile() ? mask(readFileSync(envPath, "utf8")) : null;
    const left: Record<string, string | null> = {};
    for (const path of c.keep ?? []) left[path] = existsSync(join(home, path)) ? mask(readFileSync(join(home, path), "utf8")) : null;
    out.push({ ...c, steps, dotenv: kept, left, removed: wizard.getRemovedEnvKeys(), pending: wizard.getPendingPostSetupBootstrap() ?? null, called: sink, printed });
  }
  // Most answers have one of a few heads: each is written once.
  const heads: string[] = [];
  for (const step of out.flatMap((c) => c.steps) as (Step & { response?: string; head?: number })[]) {
    if (step.response === undefined || step.raw) continue;
    const end = step.response.indexOf("\r\n\r\n");
    const head = step.response.slice(0, end);
    if (!heads.includes(head)) heads.push(head);
    step.head = heads.indexOf(head);
    step.response = step.response.slice(end + 4);
  }
  const text = JSON.stringify({ heads, cases: out }, null, 1);
  if (text.includes(outer) || text.includes(repository)) throw new Error("a folder of this machine is in the recording");
  writeFileSync(fixture, text + "\n");
  real(`${out.length} cases`);
  process.exit(0);
}

void main();

// A whole setup over HTTP against the original: the transcript, the provider calls it makes, the
// lines it prints and the `.env` it leaves. The server never listens: each request is fed to it
// through a stream of its own.
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { join } from "node:path";
import { Duplex } from "node:stream";
import { format } from "node:util";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson, lay, windows } from "./windows.js";

const home = process.env.HOME!;
process.env.STRADA_SOURCE_CHECKOUT = "false";
process.env.STRADA_HOME = join(home, ".strada");
process.env.STRADA_INSTALL_ROOT = join(home, "install");
pin({ now: 1_700_000_000_000 });
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => "11111111-2222-4333-8444-555555555555";
syncBuiltinESMExports();

// No external program that signs in is ever started: these stand first on PATH.
const bin = join(home, "bin");
mkdirSync(bin, { recursive: true });
for (const name of ["claude", "codex", "npm", "git", "gh"]) {
  writeFileSync(join(bin, name), "#!/bin/sh\nexit 1\n");
  chmodSync(join(bin, name), 0o755);
  lay(join(bin, name));
}
process.env.PATH = windows ? bin : `${bin}:${process.env.PATH}`;

const mask = (text: string) => text.split(inJson(home)).join("<HOME>").split(home).join("<HOME>").split(encodeURIComponent(home)).join("<HOME_IN_URL>");

// The local sink.
const sink: { url: string; method: string }[] = [];
globalThis.fetch = (async (input: unknown, init?: { method?: string }) => {
  const url = String(input);
  sink.push({ url, method: init?.method ?? "GET" });
  if (url.includes("deepseek")) return new Response('{"error":{"message":"bad key"}}', { status: 401 });
  return new Response('{"data":[{"id":"kimi-for-coding"},{"id":"live-only-model"}]}', {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}) as typeof fetch;

const printed: string[] = [];
console.log = (...parts: unknown[]) => printed.push(mask(format(...parts)));
console.warn = () => {};
console.error = () => {};

const project = join(home, "proj");
for (const dir of ["Assets", "ProjectSettings", "Packages"]) mkdirSync(join(project, dir), { recursive: true });
writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");
writeFileSync(join(project, "Packages", "manifest.json"), '{"dependencies":{}}\n');
mkdirSync(join(home, "plain", "Beta"), { recursive: true });
mkdirSync(join(home, "plain", "alpha"));
mkdirSync(join(home, "plain", ".hidden"));
writeFileSync(join(home, "plain", "file.txt"), "x");

const existing = [
  "# kept by hand",
  "MY_OWN_KEY='a # b'",
  'KIMI_API_KEY="old"',
  "OPENAI_API_KEY=stale",
  "STRADA_DAEMON_ENABLED=false",
  "STRADA_BUDGET_DAILY_USD=0",
  "export OTHER=1",
  "DASHBOARD_PORT=4545",
  "",
].join("\n");
mkdirSync(process.env.STRADA_HOME, { recursive: true });
writeFileSync(join(process.env.STRADA_HOME, ".env"), existing);

let server: http.Server;
http.Server.prototype.listen = function (this: http.Server, ...args: unknown[]) {
  server = this;
  (args.at(-1) as () => void)();
  return this;
} as typeof server.listen;

interface Exchange {
  name: string;
  request: string;
  response: string;
  closed: boolean;
}
const exchanges: Exchange[] = [];

function exchange(name: string, request: string): Promise<string> {
  return new Promise((done) => {
    const got: Buffer[] = [];
    let finished = false;
    const end = (closed: boolean) => {
      if (finished) return;
      finished = true;
      const response = mask(Buffer.concat(got).toString("utf8").replace(/^Date: .*\r\n/m, ""));
      exchanges.push({ name, request: mask(request), response, closed });
      socket.destroy();
      done(response);
    };
    let quiet: NodeJS.Timeout | undefined;
    const socket = new Duplex({
      read() {},
      write(chunk, _encoding, callback) {
        got.push(Buffer.from(chunk));
        clearTimeout(quiet);
        quiet = setTimeout(() => end(false), 150);
        callback();
      },
      final(callback) {
        callback();
        end(true);
      },
    });
    Object.assign(socket, { setTimeout() {}, setNoDelay() {}, setKeepAlive() {}, remoteAddress: "127.0.0.1" });
    socket.on("close", () => end(true));
    server.emit("connection", socket);
    socket.push(Buffer.from(request));
  });
}

const TOKEN = "11111111-2222-4333-8444-555555555555";

function request(method: string, url: string, options: { body?: string; token?: string | null; host?: string | null; headers?: string[] } = {}) {
  const lines = [`${method} ${url} HTTP/1.1`];
  if (options.host !== null) lines.push(`Host: ${options.host ?? "127.0.0.1:3999"}`);
  if (options.token !== null) lines.push(`X-CSRF-Token: ${options.token ?? TOKEN}`);
  lines.push(...(options.headers ?? []));
  const body = options.body;
  if (body !== undefined) lines.push("Content-Type: application/json", `Content-Length: ${Buffer.byteLength(body)}`);
  return `${lines.join("\r\n")}\r\n\r\n${body ?? ""}`;
}

async function main() {
  const { SetupWizard } = await import("../../../../src/core/setup-wizard.js");
  const wizard = new SetupWizard({ port: 3999 });
  await wizard.listen();
  const send = (name: string, method: string, url: string, options: Parameters<typeof request>[2] = {}) =>
    exchange(name, request(method, url, options));
  const q = encodeURIComponent;
  const post = (name: string, url: string, body: unknown) =>
    send(name, "POST", url, { body: typeof body === "string" ? body : JSON.stringify(body) });

  await send("foreign host", "GET", "/api/setup/csrf", { host: "evil.example" });
  await send("no host", "GET", "/health", { host: null });
  await send("csrf", "GET", "/api/setup/csrf", { token: null });
  await send("health", "GET", "/health");
  await send("status", "GET", "/api/setup/status");
  await send("existing without token", "GET", "/api/setup/existing", { token: null });
  await send("existing with wrong token", "GET", "/api/setup/existing", { token: "nope" });
  await send("existing", "GET", "/api/setup/existing");
  await send("providers unavailable", "GET", "/api/providers/available");
  await send("models from environment", "GET", "/api/providers/models");
  await post("models probe", "/api/providers/models", { provider: "kimi", apiKey: "sk-" + "kimi-invented" });
  await post("models probe without key", "/api/providers/models", { provider: "kimi" });
  await post("models probe unknown", "/api/providers/models", { provider: "nobody", apiKey: "x" });
  await post("models probe bad json", "/api/providers/models", "{");
  await post("models probe null", "/api/providers/models", "null");
  for (const [name, path] of [
    ["a project", project],
    ["a plain folder", join(home, "plain")],
    ["a file", join(home, "plain", "file.txt")],
    ["a missing folder", join(home, "nowhere")],
    ["traversal", `${home}/plain/../proj`],
    ["relative", "proj"],
    ["empty", ""],
  ]) {
    await send(`validate ${name}`, "GET", `/api/setup/validate-path?path=${q(path)}`);
  }
  await send("validate without parameter", "GET", "/api/setup/validate-path");
  await send("browse a folder", "GET", `/api/setup/browse?path=${q(join(home, "plain"))}`);
  await send("browse a file", "GET", `/api/setup/browse?path=${q(join(home, "plain", "file.txt"))}`);
  await send("browse traversal", "GET", `/api/setup/browse?path=${q("../x")}`);
  await send("openai status", "GET", "/api/setup/openai/status");
  await send("claude status", "GET", "/api/setup/claude/status");
  await send("unknown api", "GET", "/api/nothing");
  await send("unknown method", "DELETE", "/api/setup");
  await post("install dep bad package", "/api/setup/install-dep", { package: "left-pad", projectPath: project });
  await post("install mcp bad target", "/api/setup/install-mcp", { target: "elsewhere", projectPath: project });
  await post("install dep null body", "/api/setup/install-dep", "null");

  const good = {
    UNITY_PROJECT_PATH: project,
    PROVIDER_CHAIN: "kimi",
    KIMI_API_KEY: "sk-" + "kimi-invented",
    RAG_ENABLED: "false",
  };
  await post("save bad json", "/api/setup", "{");
  await post("save null", "/api/setup", "null");
  await post("save string", "/api/setup", '"text"');
  await post("save array", "/api/setup", "[1]");
  await post("save without project", "/api/setup", {});
  await post("save numeric project", "/api/setup", { UNITY_PROJECT_PATH: 5 });
  await post("save without provider", "/api/setup", { UNITY_PROJECT_PATH: project });
  await post("save numeric chain", "/api/setup", { UNITY_PROJECT_PATH: project, PROVIDER_CHAIN: 5 });
  await post("save unusable budget", "/api/setup", { ...good, STRADA_BUDGET_DAILY_USD: "0x" });
  await post("save unsupported model", "/api/setup", { ...good, KIMI_MODEL: "nope" });
  await post("save all fail", "/api/setup", { UNITY_PROJECT_PATH: project, PROVIDER_CHAIN: "deepseek", DEEPSEEK_API_KEY: "sk-" + "deep", RAG_ENABLED: "false" });
  await post("save", "/api/setup", { ...good, PROVIDER_CHAIN: "kimi,deepseek", DEEPSEEK_API_KEY: "sk-" + "deep", KIMI_DEFAULT_MODEL: "live-only-model", LANGUAGE_PREFERENCE: "tr" });
  await post("save again", "/api/setup", good);
  await send("csrf after save", "GET", "/api/setup/csrf");
  await send("status after save", "GET", "/api/setup/status");
  await send("health after save", "GET", "/health");
  await send("page after save", "GET", "/");
  await send("head", "HEAD", "/health");
  await send("asked to close", "GET", "/health", { headers: ["Connection: close"] });
  await exchange("an old client", "GET /health HTTP/1.0\r\nHost: 127.0.0.1:3999\r\n\r\n");

  writeFileSync(
    process.env.SB_REPLAY_OUT!,
    JSON.stringify(
      {
        existing,
        env: mask(readFileSync(join(process.env.STRADA_HOME!, ".env"), "utf8")),
        sink,
        printed,
        exchanges,
      },
      null,
      1,
    ) + "\n",
  );
  process.exit(0);
}

void main();

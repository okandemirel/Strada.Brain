// Boots the original with a temporary home, an invented project and a provider answered by a
// local sink, then records the boot log in order, one chat message, and the shutdown.
// The fixture's name picks the run: boot-cli, boot-daemon, boot-delegation, or boot-failure.
import { chmodSync, copyFileSync, mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { basename, delimiter, join } from "node:path";
import { PassThrough } from "node:stream";
import Transport from "winston-transport";

const home = realpathSync(process.env["HOME"]!);
const project = join(home, "InventedGame");
mkdirSync(join(project, "Assets"), { recursive: true });
mkdirSync(join(project, "ProjectSettings"), { recursive: true });
writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");

const run = basename(process.env["SB_REPLAY_OUT"]!, ".json").replace(/^boot-/, "");
// No program that signs in, installs or publishes is ever the real one.
const fakes = join(home, "fakes");
mkdirSync(fakes);
for (const name of ["claude", "codex", "gh", "npm", "dotnet"]) {
  writeFileSync(join(fakes, name), "#!/bin/sh\nexit 1\n");
  chmodSync(join(fakes, name), 0o755);
}
// Nor does the framework sync clone from the network.
copyFileSync(join(import.meta.dirname, "fake-git.sh"), join(fakes, "git"));
chmodSync(join(fakes, "git"), 0o755);
process.env["PATH"] = `${fakes}${delimiter}${process.env["PATH"]}`;

// The CLI channel reads its lines from here and writes to the console kept below.
const input = new PassThrough();
Object.defineProperty(process, "stdin", { configurable: true, value: input });
const printed: string[] = [];
process.stdout.write = ((chunk: unknown, ...rest: unknown[]) => {
  printed.push(String(chunk));
  const done = rest.find((r) => typeof r === "function") as (() => void) | undefined;
  done?.();
  return true;
}) as typeof process.stdout.write;

const calls: string[] = [];
// The sandbox refuses sockets, so the sink answers `fetch` itself.
globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  const at = new URL(String(input instanceof Request ? input.url : input));
  calls.push(`${init?.method ?? "GET"} ${at.pathname}`);
  const message = { role: "assistant", content: "Recorded reply." };
  const usage = { prompt_tokens: 10, completion_tokens: 3, total_tokens: 13 };
  const body = at.pathname.includes("chat")
    ? { id: "c1", object: "chat.completion", model: "invented-model", choices: [{ index: 0, message, finish_reason: "stop" }], usage, message, done: true }
    : { models: [{ name: "invented-model" }], data: [{ id: "invented-model" }] };
  return new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
}) as typeof fetch;
const url = "http://127.0.0.1:11434";
Object.assign(process.env, {
  UNITY_PROJECT_PATH: project,
  PROVIDER_CHAIN: "ollama",
  OLLAMA_BASE_URL: url,
  OLLAMA_MODEL: "invented-model",
  EMBEDDING_PROVIDER: "ollama",
  RAG_ENABLED: "false",
  DASHBOARD_ENABLED: "false",
  LOG_LEVEL: "info",
  MEMORY_DB_PATH: join(home, "memory"),
  // The self vault indexes the checkout, whose content is not the recording's.
  STRADA_VAULT_SELF_ENABLED: "false",
  // The least it takes: the invented package is longer.
  FRAMEWORK_PROMPT_MAX_CHARS: "2000",
});
if (run === "delegation") Object.assign(process.env, { MULTI_AGENT_ENABLED: "true", TASK_DELEGATION_ENABLED: "true" });
// A folder where a database belongs: the session stage cannot open it.
if (run === "failure") mkdirSync(join(home, "memory", "tasks.db"), { recursive: true });

const lines: unknown[] = [];
const { createLogger } = await import("../../../../src/utils/logger.js");
const logger = createLogger("info", join(home, "record.log"));
for (const t of logger.transports) t.silent = true;
class Keep extends Transport {
  override log(info: Record<string, unknown>, done: () => void): void {
    // Vault ids carry a hash of the folder they index.
    const text = String(info["message"]).replace(/(generic|knowledge):[0-9a-f]{8}/g, "$1:<hash>");
    // Of the delegation tiers, also what the line carries: an absent key is not a null one.
    const { tier, spec, source, reason } = info;
    lines.push(text.startsWith("Delegation tier ") ? [info["level"], text, { reason, source, spec, tier }] : [info["level"], text]);
    done();
  }
}
logger.add(new Keep());
const { loadConfig } = await import("../../../../src/config/config.js");
const { bootstrap } = await import("../../../../src/core/bootstrap.js");
const config = loadConfig();
const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));
const until = async (done: () => boolean) => {
  for (let waited = 0; !done() && waited < 60_000; waited += 20) await pause(20);
};
const finish = (error?: string) => {
  const text = JSON.stringify({ lines, calls, printed: printed.join(""), error }, null, 1);
  writeFileSync(process.env["SB_REPLAY_OUT"]!, text.replaceAll(home, "<home>"));
  process.exit(0);
};
let app;
try {
  app = await bootstrap({ channelType: "cli", config, daemonMode: run === "daemon" || run === "delegation" });
} catch (error) {
  await pause(1000);
  finish(error instanceof Error ? error.message : String(error));
}
// The last line the detached start-up work writes.
const settled = () => lines.some((l) => (l as string[])[1] === "Framework knowledge section trimmed to fit the prompt budget");
await until(settled);
await pause(1000);
lines.push(["mark", "message"]);
input.write("What does this project hold?\n");
await until(() => printed.join("").includes("Recorded reply."));
// Until the turn's after-work has written its last line.
for (let count = -1; count !== lines.length; ) {
  count = lines.length;
  await pause(2000);
}
lines.push(["mark", "shutdown"]);
await app!.shutdown();
finish();

// Boots the original with a temporary home, an invented project and a provider answered by a
// local sink, then records the boot log in order, one chat message, and the shutdown.
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import Transport from "winston-transport";

const home = realpathSync(process.env["HOME"]!);
const project = join(home, "InventedGame");
mkdirSync(join(project, "Assets"), { recursive: true });
mkdirSync(join(project, "ProjectSettings"), { recursive: true });
writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");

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
});

const lines: unknown[] = [];
const { createLogger } = await import("../../../../src/utils/logger.js");
const logger = createLogger("info", join(home, "record.log"));
for (const t of logger.transports) t.silent = true;
class Keep extends Transport {
  override log(info: Record<string, unknown>, done: () => void): void {
    // Vault ids carry a hash of the folder they index.
    const text = String(info["message"]).replace(/(generic|knowledge):[0-9a-f]{8}/g, "$1:<hash>");
    lines.push([info["level"], text]);
    done();
  }
}
logger.add(new Keep());
const { loadConfig } = await import("../../../../src/config/config.js");
const { bootstrap } = await import("../../../../src/core/bootstrap.js");
const config = loadConfig();
const app = await bootstrap({ channelType: process.env["SB_CHANNEL"] ?? "cli", config, daemonMode: process.env["SB_DAEMON"] === "1" });
// The last line the detached start-up work writes.
const settled = () => lines.some((l) => (l as string[])[1] === "Framework knowledge section trimmed to fit the prompt budget");
for (let waited = 0; !settled() && waited < 60_000; waited += 20) await new Promise((done) => setTimeout(done, 20));
await new Promise((done) => setTimeout(done, 1000));
lines.push(["mark", "shutdown"]);
await app.shutdown();
writeFileSync(process.env["SB_REPLAY_OUT"]!, JSON.stringify({ lines, calls }, null, 1));
process.exit(0);

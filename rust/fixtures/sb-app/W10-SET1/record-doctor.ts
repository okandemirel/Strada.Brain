// `strada doctor` over invented homes: the lines it prints, its exit code and the provider calls.
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { format } from "node:util";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { lay, windows } from "./windows.js";

const home = process.env.HOME!;
process.env.STRADA_SOURCE_CHECKOUT = "false";
process.env.STRADA_HOME = join(home, ".strada");
process.env.STRADA_INSTALL_ROOT = join(home, "install");
pin({ now: 1_700_000_000_000 });

const bin = join(home, "bin");
mkdirSync(bin, { recursive: true });
for (const name of ["claude", "codex", "npm", "git", "gh", "which"]) {
  writeFileSync(join(bin, name), "#!/bin/sh\nexit 1\n");
  chmodSync(join(bin, name), 0o755);
  lay(join(bin, name));
}
process.env.PATH = windows ? bin : `${bin}:/usr/bin:/bin`;

const mask = (text: string) => text.split(home).join("<HOME>");
const sink: string[] = [];
globalThis.fetch = (async (input: unknown) => {
  sink.push(String(input));
  if (String(input).includes("deepseek")) return new Response("{}", { status: 401 });
  return new Response('{"data":[{"id":"kimi-for-coding"}]}', { status: 200 });
}) as typeof fetch;

const printed: string[] = [];
console.log = (...parts: unknown[]) => printed.push(mask(format(...parts)));
console.warn = () => {};
console.error = () => {};

const write = (path: string, text: string) => {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
};
const project = join(home, "proj");
write(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");
write(join(project, "Packages", "manifest.json"), '{"dependencies":{}}\n');
mkdirSync(join(project, "Assets"), { recursive: true });
write(join(home, "old", "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 2022.3.1f1\n");
mkdirSync(join(home, "old", "Assets"), { recursive: true });

const base = { UNITY_PROJECT_PATH: "<HOME>/proj", KIMI_API_KEY: "sk-" + "kimi-invented", PROVIDER_CHAIN: "kimi" };
interface Case { name: string; env: Record<string, string> | null; built?: boolean }
const cases: Case[] = [
  { name: "no .env", env: null },
  { name: "invalid configuration", env: { ...base, LOG_LEVEL: "loud" } },
  { name: "one worker, rag off, built", env: { ...base, RAG_ENABLED: "false" }, built: true },
  { name: "degraded chain", env: { ...base, PROVIDER_CHAIN: "kimi, deepseek", DEEPSEEK_API_KEY: "sk-" + "deep", RAG_ENABLED: "false" } },
  { name: "no worker passes", env: { UNITY_PROJECT_PATH: "<HOME>/old", PROVIDER_CHAIN: "deepseek", DEEPSEEK_API_KEY: "sk-" + "deep" } },
  {
    name: "subscriptions without sessions",
    env: { ...base, PROVIDER_CHAIN: "claude,openai,kimi", ANTHROPIC_AUTH_MODE: "claude-subscription", ANTHROPIC_AUTH_TOKEN: "tok-" + "invented", OPENAI_AUTH_MODE: "chatgpt-subscription" },
  },
  { name: "embeddings resolve", env: { ...base, PROVIDER_CHAIN: "kimi,gemini", GEMINI_API_KEY: "gem-" + "invented" } },
];

async function main() {
  const { runDoctorCommand } = await import("../../../../src/core/setup-doctor.js");
  const { resetConfigCache } = await import("../../../../src/config/config.js");
  const out = [];
  const clean = { ...process.env };
  for (const c of cases) {
    for (const key of Object.keys(process.env)) if (!(key in clean)) delete process.env[key];
    rmSync(join(home, ".strada"), { recursive: true, force: true });
    rmSync(join(home, "install"), { recursive: true, force: true });
    mkdirSync(join(home, ".strada"), { recursive: true });
    mkdirSync(join(home, "install"), { recursive: true });
    if (c.built) {
      write(join(home, "install", "dist", "index.js"), "");
      write(join(home, "install", "dist", "channels", "web", "static", "index.html"), "");
    }
    if (c.env) {
      const entries = Object.entries(c.env).map(([k, v]) => [k, v.replace("<HOME>", home)]);
      write(join(home, ".strada", ".env"), entries.map(([k, v]) => `${k}=${v}\n`).join(""));
      Object.assign(process.env, Object.fromEntries(entries));
    }
    resetConfigCache();
    printed.length = 0;
    sink.length = 0;
    const code = await runDoctorCommand();
    out.push({ ...c, built: c.built ?? false, code, printed: [...printed], sink: [...sink] });
  }
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify({ node: process.versions.node, cases: out }, null, 1) + "\n");
  process.exit(0);
}

void main();

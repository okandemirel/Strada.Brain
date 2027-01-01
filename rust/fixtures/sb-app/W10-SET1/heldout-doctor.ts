// The doctor's report over odd installs, versions, platforms, chains and sessions.
import { chmodSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson, lay, windows } from "./windows.js";

const home = process.env.HOME!;
process.env.STRADA_SOURCE_CHECKOUT = "false";
process.env.STRADA_HOME = join(home, ".strada");
process.env.STRADA_INSTALL_ROOT = join(home, "install");
const NOW = 1_700_000_000_000;
pin({ now: NOW });
const bin = join(home, "bin");
process.env.PATH = windows ? bin : `${bin}:/usr/bin:/bin`;

const mask = (text: string) => text.split(inJson(home)).join("<HOME>").split(home).join("<HOME>");
const sink: string[] = [];
globalThis.fetch = (async (input: unknown) => {
  sink.push(String(input));
  if (String(input).includes("deepseek")) return new Response("{}", { status: 401 });
  return new Response('{"data":[{"id":"kimi-for-coding"}]}', { status: 200, headers: { "content-type": "application/json" } });
}) as typeof fetch;
console.log = console.warn = console.error = () => {};

const write = (path: string, text: string) => {
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
};

const base = { UNITY_PROJECT_PATH: "<HOME>/proj", KIMI_API_KEY: "kimi-" + "invented", PROVIDER_CHAIN: "kimi", RAG_ENABLED: "false" };
const jwt = (exp: unknown) => ["e30", Buffer.from(JSON.stringify({ exp })).toString("base64url"), "sig"].join(".");
const claude = { ...base, ANTHROPIC_AUTH_MODE: "claude-subscription" };
const token = { ANTHROPIC_AUTH_TOKEN: "tok-" + "invented" };
const chatgpt = { ...base, OPENAI_AUTH_MODE: "chatgpt-subscription" };
const session = (tokens: unknown) => ({ ".codex/auth.json": JSON.stringify({ tokens }) });
const unity = { "proj/Assets/a.txt": "", "proj/Packages/manifest.json": '{"dependencies":{}}' };

interface Case {
  name: string;
  env?: Record<string, string>;
  options?: { nodeVersion?: string; platform?: string; installRoot?: string; configRoot?: string };
  files?: Record<string, string>;
  dirs?: string[];
  programs?: Record<string, string>;
}
const cases: Case[] = [
  ...["19.9.9", "20", "20.", "v22.1.0", "", ".5", "20abc", " 21.0", "0x20.1", "1e3", "-20", "20\n.1", "\u0660"].map((nodeVersion) => ({ name: `node ${JSON.stringify(nodeVersion)}`, options: { nodeVersion } })),
  ...["win32", "darwin", "linux", "cygwin", ""].map((platform) => ({ name: `platform ${platform}, no configuration`, options: { platform } })),
  ...["win32", "darwin"].map((platform) => ({ name: `platform ${platform}, a failing chain`, env: { ...base, PROVIDER_CHAIN: "deepseek", DEEPSEEK_API_KEY: "deep-1" }, options: { platform } })),
  { name: "platform win32, a source checkout", options: { platform: "win32" }, files: { "install/.git/HEAD": "ref: refs/heads/main\n", "install/package.json": "{}", "install/src/index.ts": "", "install/node_modules/x": "" } },
  { name: "platform win32, invalid configuration", options: { platform: "win32" }, env: { ...base, LOG_LEVEL: "loud" } },
  { name: "a checkout without its modules", files: { "install/.git/HEAD": "ref: refs/heads/main\n", "install/package.json": "{}", "install/src/index.ts": "" } },
  { name: "a worktree checkout", files: { "install/.git": "gitdir: /nowhere\n", "install/package.json": "{}", "install/src/index.ts": "", "install/node_modules/x": "" } },
  { name: "sources without git", files: { "install/package.json": "{}", "install/src/index.ts": "", "install/node_modules/x": "" } },
  { name: "half built", files: { "install/dist/index.js": "" } },
  { name: "built as folders", dirs: ["install/dist/index.js", "install/dist/channels/web/static/index.html"] },
  { name: "an install of nothing", options: { installRoot: "<HOME>/none", configRoot: "<HOME>/none" } },
  { name: "a root with a quote and a trailing slash", options: { installRoot: '<HOME>/a "b"/', configRoot: "<HOME>/.strada/" }, env: base },
  { name: "the settings are a folder", dirs: [".strada/.env"] },
  { name: "several errors", env: { ...base, LOG_LEVEL: "loud", WEB_CHANNEL_PORT: "x", LANGUAGE_PREFERENCE: "xx", STRADA_BUDGET_DAILY_USD: "-1" } },
  { name: "no project", env: { KIMI_API_KEY: "kimi-1" } },
  { name: "a project of nothing", env: { ...base, UNITY_PROJECT_PATH: "<HOME>/gone" } },
  { name: "a project that is a file", env: { ...base, UNITY_PROJECT_PATH: "<HOME>/file" }, files: { file: "" } },
  { name: "a project without a version", env: base, files: unity },
  { name: "a project of an odd version", env: base, files: { ...unity, "proj/ProjectSettings/ProjectVersion.txt": "m_EditorVersion: six\n" } },
  { name: "a project of a new version", env: { ...base, LANGUAGE_PREFERENCE: "tr", WEB_CHANNEL_PORT: "3777" }, files: { ...unity, "proj/ProjectSettings/ProjectVersion.txt": "m_EditorVersion: 6000.3.2f1\r\nmore\r\n" } },
  { name: "an unreadable manifest", env: base, files: { ...unity, "proj/Packages/manifest.json": "{", "proj/ProjectSettings/ProjectVersion.txt": "m_EditorVersion: 6000.0.1f1\n" } },
  { name: "packages and a bridge", env: { ...base, STRADA_UNITY_BIN: "<HOME>/Unity" }, files: { ...unity, Unity: "", "proj/ProjectSettings/ProjectVersion.txt": "m_EditorVersion: 6000.0.1f1\n", "proj/Packages/com.strada.core/package.json": '{"name":"com.strada.core","version":"1.2.3"}', "proj/Packages/com.strada.modules/package.json": '{"name":"com.strada.modules"}', "proj/Packages/com.strada.mcp/package.json": '{"name":"com.strada.mcp","version":[1,2]}' } },
  { name: "an editor that is gone", env: { ...base, STRADA_UNITY_BIN: "<HOME>/no-unity" } },
  ...[" , ,", "KIMI , kimi,,Kimi", "claude", "nonsense", "kimi,nonsense", "constructor", "ollama", "deepseek,kimi", "anthropic,kimi", "Claude", "openai", "opencode"].map((chain) => ({ name: `chain ${chain}`, env: { ...base, PROVIDER_CHAIN: chain, DEEPSEEK_API_KEY: "deep-1" } })),
  { name: "no chain", env: { UNITY_PROJECT_PATH: "<HOME>/proj", KIMI_API_KEY: "kimi-1", GROQ_API_KEY: "groq-1", RAG_ENABLED: "false" } },
  { name: "no chain and no key", env: { UNITY_PROJECT_PATH: "<HOME>/proj" } },
  { name: "opencode's endpoint and model", env: { ...base, PROVIDER_CHAIN: "opencode", OPENCODE_API_KEY: "open-1", OPENCODE_BASE_URL: "https://zen.example/v1/", OPENCODE_DEFAULT_MODEL: "some-model" } },
  { name: "claude by token", env: { ...claude, ...token, PROVIDER_CHAIN: "claude" } },
  { name: "claude by token after another", env: { ...claude, ...token, PROVIDER_CHAIN: "kimi,anthropic" } },
  { name: "claude in capitals", env: { ...claude, ...token, PROVIDER_CHAIN: "CLAUDE,kimi" } },
  { name: "claude without a token", env: { ...claude, PROVIDER_CHAIN: "claude" } },
  { name: "claude without a token, not alone", env: { ...claude, PROVIDER_CHAIN: "claude,kimi" }, programs: { claude: `echo '{"loggedIn":true,"authMethod":"claude.ai"}'` } },
  { name: "claude signed out", env: { ...claude, PROVIDER_CHAIN: "claude,kimi" }, programs: { claude: `echo '{"loggedIn":false}'; exit 1` } },
  { name: "claude in no chain", env: { UNITY_PROJECT_PATH: "<HOME>/proj", ANTHROPIC_AUTH_MODE: "claude-subscription", ...token, RAG_ENABLED: "false" } },
  { name: "chatgpt without a session", env: { ...chatgpt, PROVIDER_CHAIN: "openai" } },
  { name: "chatgpt with a session", env: { ...chatgpt, PROVIDER_CHAIN: "openai" }, files: session({ access_token: jwt(4_000_000_000), account_id: "acc" }) },
  { name: "chatgpt with a spent session", env: { ...chatgpt, PROVIDER_CHAIN: "openai,kimi" }, files: session({ access_token: jwt(1_000_000_000), account_id: "acc" }) },
  { name: "chatgpt with half a session", env: { ...chatgpt, PROVIDER_CHAIN: "openai,kimi" }, files: session({ access_token: "opaque" }) },
  { name: "chatgpt with an unreadable session", env: { ...chatgpt, PROVIDER_CHAIN: "openai,kimi" }, files: { ".codex/auth.json": "{" } },
  { name: "chatgpt session elsewhere", env: { ...chatgpt, PROVIDER_CHAIN: "openai", OPENAI_CHATGPT_AUTH_FILE: "~/else.json" }, files: { "else.json": '{"tokens":{"access_token":"opaque","account_id":"acc"}}' } },
  { name: "chatgpt not in the chain", env: { ...chatgpt } },
  { name: "chatgpt in no chain", env: { UNITY_PROJECT_PATH: "<HOME>/proj", OPENAI_AUTH_MODE: "chatgpt-subscription", RAG_ENABLED: "false" } },
  ...["auto", "gemini", "openai", "ollama", "kimi", "nonsense"].map((provider) => ({ name: `embeddings by ${provider}`, env: { ...base, RAG_ENABLED: "true", EMBEDDING_PROVIDER: provider } })),
  { name: "embeddings of an openai key", env: { ...base, RAG_ENABLED: "true", EMBEDDING_PROVIDER: "openai", OPENAI_API_KEY: "open-1" } },
];

async function main() {
  const { collectDoctorReport } = await import("../../../../src/core/setup-doctor.js");
  const { resetConfigCache } = await import("../../../../src/config/config.js");
  const here = (text: string) => text.replaceAll("<HOME>", home);
  const out = [];
  const clean = { ...process.env };
  for (const c of cases) {
    for (const key of Object.keys(process.env)) if (!(key in clean)) delete process.env[key];
    for (const name of ["bin", ".strada", ".codex", "install", "proj", "Unity", "file", "else.json"]) rmSync(join(home, name), { recursive: true, force: true });
    for (const name of [".strada", "install", "proj", "bin"]) mkdirSync(join(home, name));
    for (const name of ["claude", "codex", "npm", "git", "gh", "which"]) {
      write(join(bin, name), `#!/bin/sh\n${c.programs?.[name] ?? "exit 1"}\n`);
      chmodSync(join(bin, name), 0o755);
      lay(join(bin, name));
    }
    for (const name of c.dirs ?? []) mkdirSync(join(home, name), { recursive: true });
    for (const [name, text] of Object.entries(c.files ?? {})) write(join(home, name), text);
    if (c.env) {
      const entries = Object.entries(c.env).map(([k, v]) => [k, here(v)]);
      write(join(home, ".strada", ".env"), entries.map(([k, v]) => `${k}=${v}\n`).join(""));
      Object.assign(process.env, Object.fromEntries(entries));
    }
    resetConfigCache();
    sink.length = 0;
    const options = Object.fromEntries(Object.entries(c.options ?? {}).map(([k, v]) => [k, here(v)]));
    let report: unknown;
    let error: string | undefined;
    try {
      const { status, checks } = await collectDoctorReport(options as never);
      report = { status, checks: checks.map(({ fix, readiness, matrix, ...check }) => ({ ...check, fix, readiness, matrix: matrix?.rows.map((row) => row.id) })) };
    } catch (thrown) {
      error = (thrown as Error).message;
    }
    out.push(JSON.parse(mask(JSON.stringify({ ...c, report, error, sink: [...sink] }))));
  }
  writeFileSync(process.env.SB_REPLAY_OUT!, JSON.stringify({ node: process.versions.node, cases: out }, null, 1) + "\n");
  process.exit(0);
}

void main();

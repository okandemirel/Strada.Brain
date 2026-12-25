// Records `config/config.ts` and its neighbours at their public surface.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-config/W2-CFG1/record.ts \
//     rust/fixtures/sb-config/W2-CFG1/cases.json
//
// SB_SEED draws other random environments than the fixture holds.
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

import { parseScopeGateMode } from "../../../../src/config/scope-gate-mode.js";
import { findRetiredSettings, describeRetiredSetting } from "../../../../src/config/retired-settings.js";
import { resolveBindHost } from "../../../../src/config/bind-host.js";
import {
  loadConfig,
  validateConfig,
  resolveMemoryDbPath,
  resolveMcpConfigPath,
  validateProjectPath,
  getProviderCredentialMap,
  getAvailableProviderNames,
} from "../../../../src/config/config.js";
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";

const source = (name: string) =>
  readFileSync(new URL(`../../../../src/config/${name}`, import.meta.url), "utf8");
const texts = [source("config.ts"), source("campaign-settings.ts"), source("model-selection-settings.ts")];
const NAMES = [
  ...new Set(
    texts.flatMap((text) => [
      ...[...text.matchAll(/env\["([A-Z][A-Z0-9_]*)"\]/g)].map((m) => m[1]!),
      ...[...text.matchAll(/env\.([A-Z][A-Z0-9_]*)/g)].map((m) => m[1]!),
      ...[...text.matchAll(/:\s*"((?:CAMPAIGN|MODEL)_[A-Z0-9_]+)"/g)].map((m) => m[1]!),
    ]),
  ),
].sort();

const SEED = Number(process.env["SB_SEED"] ?? 20261225);
const rng = random(SEED);
const pick = <T>(list: T[]): T => list[Math.floor(rng() * list.length)]!;

const rec = recorder("W2-CFG1 config");
const root = realpathSync(mkdtempSync(join(tmpdir(), "w2cfg1-")));
process.env["HOME"] = join(root, "home");

const warnings: string[] = [];
console.warn = (...args: unknown[]) => void warnings.push(args.map(String).join(" "));

/** Puts the temp root in for `<tmp>`, or takes it out. */
const fill = <T>(value: T): T => walk(value, (s) => s.split("<tmp>").join(root)) as T;
const unfill = <T>(value: T): T => walk(value, (s) => s.split(root).join("<tmp>")) as T;
function walk(value: unknown, f: (s: string) => string): unknown {
  if (typeof value === "string") return f(value);
  if (Array.isArray(value)) return value.map((v) => walk(v, f));
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [f(k), walk(v, f)]));
  }
  return value;
}

type Files = Record<string, string>;
/** A folder with a project, a file, a home, a working directory and what the case adds. */
function layout(files: Files): void {
  rmSync(root, { recursive: true, force: true });
  for (const dir of ["project", "home", "work"]) mkdirSync(join(root, dir), { recursive: true });
  writeFileSync(join(root, "afile"), "x");
  for (const [path, content] of Object.entries(files)) {
    const full = join(root, path);
    mkdirSync(dirname(full), { recursive: true });
    if (content === "<dir>") mkdirSync(full, { recursive: true });
    else if (content.startsWith("-> ")) symlinkSync(content.slice(3), full);
    else writeFileSync(full, content);
  }
  process.chdir(join(root, "work"));
}

const thrown = (e: unknown) => ({ name: (e as Error).name, message: (e as Error).message });

/** The leaves of a dump by dotted path; arrays and empty objects are leaves. */
function leaves(value: unknown, at: string, out: Map<string, unknown>): Map<string, unknown> {
  if (value && typeof value === "object" && !Array.isArray(value) && Object.keys(value).length > 0) {
    for (const [k, v] of Object.entries(value)) leaves(v, at ? `${at}.${k}` : k, out);
  } else {
    out.set(at, value);
  }
  return out;
}

const BASE = { UNITY_PROJECT_PATH: "<tmp>/project", ANTHROPIC_API_KEY: "test-key" };
layout({});
const baseLeaves = leaves(unfill(loadConfig(fill(BASE))), "", new Map());

/** What differs from the dump of BASE; a leaf that is gone is listed by name. */
function changed(config: unknown): { set: Record<string, unknown>; gone: string[] } {
  const now = leaves(unfill(config), "", new Map());
  const set: Record<string, unknown> = {};
  for (const [k, v] of now) {
    if (!baseLeaves.has(k) || JSON.stringify(baseLeaves.get(k)) !== JSON.stringify(v) ||
      (baseLeaves.get(k) === undefined) !== (v === undefined)) set[k] = v;
  }
  return { set, gone: [...baseLeaves.keys()].filter((k) => !now.has(k)) };
}

function load(env: Record<string, string>) {
  warnings.length = 0;
  try {
    const config = loadConfig(fill(env));
    const credentials = Object.entries(getProviderCredentialMap(config)).filter(([, v]) => v !== undefined);
    return {
      warnings: unfill([...warnings]),
      ...changed(config),
      credentials,
      available: getAvailableProviderNames(config),
    };
  } catch (error) {
    return { warnings: unfill([...warnings]), error: unfill(thrown(error)) };
  }
}

function loadCase(name: string, env: Record<string, string>, files: Files = {}, merge = true) {
  layout(files);
  const input = { env: merge ? { ...BASE, ...env } : env, files };
  rec.case(name, "load", input, () => load(input.env));
}

// ── Full dumps ──────────────────────────────────────────────────────────────
function dump(name: string, env: Record<string, string>) {
  layout({});
  rec.case(name, "dump", { env }, () => unfill(loadConfig(fill(env))));
}
dump("dump: minimal", BASE);
dump("dump: every conditional key", {
  ...BASE,
  TELEGRAM_OWNER_USER_IDS: "1,2",
  DISCORD_OWNER_USER_IDS: "a",
  SLACK_OWNER_USER_IDS: "b",
  TEAMS_APP_TYPE: "SingleTenant",
  TEAMS_APP_TENANT_ID: "tenant",
  TEAMS_OWNER_USER_IDS: "c",
  OPENCODE_BASE_URL: "http://127.0.0.1:1/v1",
  SYSTEM_PRESET: "balanced",
  CAMPAIGN_ACCEPTANCE_WRITER: "Claude: opus ",
  CAMPAIGN_DEVICE_ID: " dev ",
  CAMPAIGN_ALLOW_PROVISIONING_UPDATES: "yes",
  MODEL_PINS: "claude:opus, openai:x:y",
  MODEL_EXCLUDE: "*mini*,claude:haiku",
  MODEL_PRICE_CEILING: "2.5",
  OBSIDIAN_CERT_PATH: "/c",
});

// ── Hand cases ──────────────────────────────────────────────────────────────
for (const preset of ["free", "budget", "balanced", "performance", "premium"]) {
  loadCase(`preset ${preset}`, { SYSTEM_PRESET: preset });
  loadCase(`preset ${preset} under own settings`, {
    SYSTEM_PRESET: preset,
    PROVIDER_CHAIN: "claude",
    EMBEDDING_PROVIDER: "ollama",
    DELEGATION_TIER_LOCAL: "a:b",
    DELEGATION_TIER_PREMIUM: "",
    OPENAI_MODEL: "m1",
    DEEPSEEK_MODEL: "",
  });
  loadCase(`preset ${preset} with an embedding model and url`, {
    SYSTEM_PRESET: preset,
    EMBEDDING_MODEL: "em",
    EMBEDDING_BASE_URL: "http://127.0.0.1:2",
  });
  loadCase(`preset ${preset} with no key`, { UNITY_PROJECT_PATH: "<tmp>/project", SYSTEM_PRESET: preset }, {}, false);
}
loadCase("unknown preset", { SYSTEM_PRESET: "huge" });
loadCase("prototype preset", { SYSTEM_PRESET: "__proto__" });
loadCase("empty preset", { SYSTEM_PRESET: "" });
loadCase("empty environment", {}, {}, false);
loadCase("no project", { ANTHROPIC_API_KEY: "k" }, {}, false);

loadCase("opencode seats share", { OPENCODE_DEFAULT_MODEL: "shared", OPENCODE3_DEFAULT_MODEL: "own" });
loadCase("opencode seats keep the preset", { SYSTEM_PRESET: "free", OPENCODE_DEFAULT_MODEL: "d" });
loadCase("opencode urls", { OPENCODE2_BASE_URL: "http://127.0.0.1:3", OPENCODE3_BASE_URL: "" });
loadCase("anthropic alias", { CLAUDE_MODEL: "", SYSTEM_PRESET: "premium" });
loadCase("claude model", { CLAUDE_MODEL: "c" });
loadCase("every model", Object.fromEntries(
  ["OPENAI", "DEEPSEEK", "QWEN", "KIMI", "MINIMAX", "GROQ", "MISTRAL", "TOGETHER", "FIREWORKS", "GEMINI",
    "OPENROUTER", "CLAUDE", "OLLAMA"].map((p) => [`${p}_MODEL`, p.toLowerCase()])));

const PROJECT: [string, string, Files][] = [
  ["missing", "<tmp>/nope", {}],
  ["missing deeper", "<tmp>/project/a/b", {}],
  ["a file", "<tmp>/afile", {}],
  ["under a file", "<tmp>/afile/x", {}],
  ["relative", "../project", {}],
  ["dots", "<tmp>/project/./../project/", {}],
  ["link", "<tmp>/link", { link: "-> project" }],
  ["link to link", "<tmp>/l2", { l1: "-> project", l2: "-> l1" }],
  ["dangling link", "<tmp>/dangling", { dangling: "-> gone" }],
  ["link loop", "<tmp>/loop", { loop: "-> loop" }],
  ["link to a file", "<tmp>/lf", { lf: "-> afile" }],
  ["spaces", "  ", {}],
  ["long name", "<tmp>/" + "n".repeat(300), {}],
];
for (const [name, path, files] of PROJECT) loadCase(`project ${name}`, { UNITY_PROJECT_PATH: path }, files);

loadCase("ports clash", { DASHBOARD_ENABLED: "true", WEBSOCKET_DASHBOARD_ENABLED: "true", DASHBOARD_PORT: "4000", WEBSOCKET_DASHBOARD_PORT: "4000" });
loadCase("ports clash, one off", { DASHBOARD_PORT: "4000", WEBSOCKET_DASHBOARD_PORT: "4000", WEBSOCKET_DASHBOARD_ENABLED: "true" });

const TYPE = { name: "scout", tier: "cheap", timeoutMs: 6000, maxIterations: 3 };
const DELEGATION: [string, string][] = [
  ["one", JSON.stringify([TYPE, { ...TYPE, name: "b_2", systemPrompt: "p", extra: 1 }])],
  ["empty", ""],
  ["empty list", "[]"],
  ["not json", "{oops"],
  ["long and not json", "x".repeat(99) + "😀".repeat(5)],
  ["not a list", "{}"],
  ["null", "null"],
  ["bad entry", JSON.stringify([{ name: "Bad", tier: "x", timeoutMs: 1.5, maxIterations: 99, systemPrompt: 1 }, 5])],
];
for (const [name, value] of DELEGATION) loadCase(`delegation types ${name}`, { DELEGATION_TYPES: value });
loadCase("delegation types after a bad port pair", { DELEGATION_TYPES: "{", DASHBOARD_ENABLED: "true", DASHBOARD_PORT: "3100", WEBSOCKET_DASHBOARD_PORT: "3100", WEBSOCKET_DASHBOARD_ENABLED: "true", CAMPAIGN_SCOPE_GATE: "maybe" });

loadCase("scope gate unknown", { CAMPAIGN_SCOPE_GATE: "maybe" });
loadCase("scope gate long", { CAMPAIGN_SCOPE_GATE: "q".repeat(39) + "😀😀" });
loadCase("scope gate with a bad setting", { CAMPAIGN_SCOPE_GATE: "maybe", DASHBOARD_PORT: "x" });
loadCase("retired", { RAG_TOP_K: "3", CONFIDENCE_BOOST: "1", SHELL_ENABLED: "false" });

loadCase("accounts", { OPENAI_API_KEY: "a", DEEPSEEK_API_KEY: "b", QWEN_API_KEY: "c", KIMI_API_KEY: "d", MINIMAX_API_KEY: "e", GROQ_API_KEY: "f", MISTRAL_API_KEY: "g" });
loadCase("two accounts", { GEMINI_API_KEY: "a" });
loadCase("claude subscription", { ANTHROPIC_API_KEY: "", ANTHROPIC_AUTH_MODE: "claude-subscription", ANTHROPIC_AUTH_TOKEN: "t", OPENAI_AUTH_MODE: "chatgpt-subscription", GEMINI_API_KEY: "g" });
loadCase("openai token pair", { OPENAI_SUBSCRIPTION_ACCESS_TOKEN: "a", OPENAI_SUBSCRIPTION_ACCOUNT_ID: "i", GROQ_API_KEY: "g", TOGETHER_API_KEY: "t" });
loadCase("openai auth file", { OPENAI_CHATGPT_AUTH_FILE: "/a", OPENCODE_API_KEY: "o", OPENCODE2_API_KEY: "p" });
loadCase("explicit width", { SUPERVISOR_MAX_PARALLEL_NODES: "2", AGENT_MAX_CONCURRENT_DELEGATIONS: "1" });
loadCase("blank width", { SUPERVISOR_MAX_PARALLEL_NODES: " ", AGENT_MAX_CONCURRENT_DELEGATIONS: "" });
loadCase("hard caps", { STRADA_LOOP_HARD_CAP_REPLAN: "20", STRADA_LOOP_HARD_CAP_BLOCK: "5" });
loadCase("budgets", { STRADA_BUDGET_DAILY_USD: "0" });
loadCase("daemon budget", { STRADA_DAEMON_DAILY_BUDGET: "3", STRADA_BUDGET_DAILY_USD: "10" });
loadCase("zone and quiet", { STRADA_DAEMON_TIMEZONE: "Europe/Istanbul", STRADA_QUIET_START: "0" });
loadCase("unity editor", { UNITY_PATH: "/u" });
loadCase("unity editor empty", { UNITY_EDITOR_PATH: "", UNITY_PATH: "/u" });

// Memory and MCP files.
for (const [name, env, files] of [
  ["named", { MEMORY_DB_PATH: "m", STRADA_HOME: "<tmp>/sh" }, {}],
  ["blank name", { MEMORY_DB_PATH: " " }, {}],
  ["home", { STRADA_HOME: "<tmp>/sh" }, {}],
  ["home with an older store", { STRADA_HOME: "<tmp>/sh" }, { "work/.strada-memory/a": "" }],
  ["home is the work folder", { STRADA_HOME: "<tmp>/work" }, {}],
  ["blank home", { STRADA_HOME: "  " }, {}],
  ["relative home", { STRADA_HOME: "rel", STRADA_LAUNCH_CWD: "<tmp>/launch" }, {}],
  ["preset and older store", { STRADA_HOME: "<tmp>/sh", SYSTEM_PRESET: "nope" }, { "work/.strada-memory/a": "" }],
] as [string, Record<string, string>, Files][]) {
  loadCase(`memory ${name}`, env, files);
}

const good = { name: "a", command: "c" };
const MCP: [string, string][] = [
  ["list", JSON.stringify([good, { ...good, name: "b", args: ["1"], env: { "2": "x", z: "y", "1": "w" }, startupTimeoutMs: "5", enabled: "false" }, { ...good, disabled: true }, { ...good, disabled: "true", enabled: true }, { ...good, extra: 1 }])],
  ["wrapped list", JSON.stringify({ mcpServers: [good] })],
  ["wrapped object", JSON.stringify({ mcpServers: { one: { command: "c" }, two: { command: "d", name: "renamed" }, "3": { command: "e" }, four: null, five: "ab", six: ["x"], seven: 5 } })],
  ["bad entries", JSON.stringify([5, "s", null, [], {}, { name: "", command: "" }, { name: 7 }, { name: null }, { name: { a: 1 } }, { name: ["x", ["y", null]] }, { name: "n", command: "c", env: { a: 1 }, args: [1], startupTimeoutMs: -1 }])],
  ["name that cannot be text", JSON.stringify([good, { name: { toString: 1 } }])],
  ["number", "5"],
  ["null", "null"],
  ["no servers", "{}"],
  ["servers string", '{"mcpServers":"x"}'],
  ["not json", "{oops"],
  ["byte order mark", "﻿[]"],
  ["empty file", ""],
];
for (const [name, content] of MCP) {
  loadCase(`mcp ${name}`, { MCP_CONFIG_PATH: "<tmp>/m.json" }, { "m.json": content });
}
loadCase("mcp is a folder", { MCP_CONFIG_PATH: "<tmp>/project" });
loadCase("mcp relative", { MCP_CONFIG_PATH: "m.json" }, { "work/m.json": "{oops" });
loadCase("mcp empty path", { MCP_CONFIG_PATH: "" });
loadCase("mcp under a file", { MCP_CONFIG_PATH: "<tmp>/afile/m.json" });
loadCase("mcp default", {}, { "home/.strada/mcp.json": JSON.stringify([good]) });
loadCase("mcp under strada home", { STRADA_HOME: "<tmp>/sh" }, { "sh/mcp.json": JSON.stringify([good]) });
loadCase("mcp at the old place", { STRADA_HOME: "<tmp>/sh" }, { "sh/.strada/mcp.json": JSON.stringify([good]) });
loadCase("mcp warns before the preset throws", { MCP_CONFIG_PATH: "<tmp>/m.json", SYSTEM_PRESET: "x", CAMPAIGN_SCOPE_GATE: "z" }, { "m.json": "{" });

// ── Every variable against every value ──────────────────────────────────────
const VALUES = [
  "", " ", "0", "1", "-1", "2", "5", "24", "100", "1000", "65536", "5000000000", "1.5", "0.5", "1e3",
  " 7 ", "2abc", "0x10", "Infinity", "NaN", "abc", "A b", "a,b", "1,2", "0.1,0.2,0.3,0.4", "é😀",
  "true", "TRUE", "false", "yes", "on", "off", "auto", "shadow", "info", "debug", "openai", "ollama",
  "api-key", "claude-subscription", "chatgpt-subscription", "file", "agentdb", "standard", "premium",
  "silent", "low", "medium", "high", "critical", "critical-only", "moderate", "always", "disabled",
  "balanced", "latest", "tr", "phase-driven", "silent-first", "hard-blockers-only", "project-only",
  "all", "verbose", "SingleTenant", "claude:opus", "chat,dashboard", "0.0.0.0", "::1", "localhost",
  "America/New_York", "10/minute", "0 9 * * *",
];
const usable = new Map<string, string[]>();
const SKIP = new Set(["UNITY_PROJECT_PATH", "MCP_CONFIG_PATH", "STRADA_HOME", "MEMORY_DB_PATH", "STRADA_LAUNCH_CWD"]);
layout({});
for (const name of NAMES) {
  if (SKIP.has(name)) continue;
  rec.case(`sweep ${name}`, "sweep", { env: BASE, name, values: VALUES }, () => {
    const groups = new Map<string, { outcome: unknown; at: number[] }>();
    VALUES.forEach((value, at) => {
      const outcome = load({ ...BASE, [name]: value });
      if (!("error" in outcome)) usable.set(name, [...(usable.get(name) ?? []), value]);
      const key = JSON.stringify(outcome, (_k, v) => (v === undefined ? "\u0000undefined" : v));
      const group = groups.get(key) ?? { outcome, at: [] };
      group.at.push(at);
      groups.set(key, group);
    });
    return [...groups.values()];
  });
}

// ── Random environments ─────────────────────────────────────────────────────
function draw(valid: boolean): Record<string, string> {
  const env: Record<string, string> = {};
  const count = 1 + Math.floor(rng() * (valid ? 60 : 12));
  for (let i = 0; i < count; i++) {
    const name = pick(NAMES.filter((n) => !SKIP.has(n)));
    const values = valid ? usable.get(name) : VALUES;
    if (values) env[name] = pick(values);
  }
  return env;
}
for (let i = 0; i < 150; i++) loadCase(`random usable ${i}`, draw(true));
for (let i = 0; i < 100; i++) loadCase(`random any ${i}`, draw(false));

// ── validateConfig on records of its own ────────────────────────────────────
const FIELDS = [...new Set(
  [...texts.join("\n").matchAll(/^\s{4}([a-zA-Z0-9]+): env/gm)].map((m) => m[1]!)
    .concat([...texts.join("\n").matchAll(/\["?([a-zA-Z0-9]+)"?, "(?:CAMPAIGN|MODEL)_/g)].map((m) => m[1]!)),
)];
const RAW_VALUES: unknown[] = [undefined, null, true, false, 0, 1, -1, 1.5, 70000, "", "x", "1", "true", [], ["a"], {}, { enabled: "x" }];
function validate(name: string, raw: unknown) {
  layout({});
  rec.case(name, "validate", { raw }, () => {
    warnings.length = 0;
    try {
      const result = validateConfig(raw);
      const out = result.kind === "valid" ? { kind: "valid", ...changed(result.value) } : result;
      return { warnings: [...warnings], result: unfill(out) };
    } catch (error) {
      return { warnings: [...warnings], error: thrown(error) };
    }
  });
}
for (const [name, raw] of [["null", null], ["number", 5], ["text", "x"], ["list", []], ["empty", {}]] as [string, unknown][]) {
  validate(`validate ${name}`, raw);
}
for (const value of RAW_VALUES) {
  const raw = Object.fromEntries(
    [...FIELDS, "vault", "obsidian", "mcpServers", "unityEditorPath"].map((f) => [f, value]),
  );
  validate(`validate every field ${JSON.stringify(value) ?? "undefined"}`, raw);
}
for (let i = 0; i < 100; i++) {
  const raw: Record<string, unknown> = { unityProjectPath: "p", anthropicApiKey: "k" };
  const count = 1 + Math.floor(rng() * 8);
  for (let n = 0; n < count; n++) raw[pick(FIELDS)] = pick(rng() < 0.5 ? RAW_VALUES : VALUES);
  validate(`validate random ${i}`, raw);
}
validate("validate nested", {
  unityProjectPath: "p",
  anthropicApiKey: "k",
  vault: { enabled: "true", writeHookBudgetMs: "0", debounceMs: -1, self: { enabled: 1 } },
  obsidian: { enabled: 1, apiUrl: 2 },
  mcpServers: [{ name: "" }, 3],
});
validate("validate bayesian order", {
  unityProjectPath: "p",
  bayesianDeprecatedThreshold: "0.9",
  bayesianActiveThreshold: "0.2",
  bayesianEvolutionThreshold: "0.1",
  bayesianAutoEvolveThreshold: "0.05",
});

// ── The small functions ─────────────────────────────────────────────────────
for (const value of [null, "", " ON ", "Shadow", "off", "of", "İ", "x".repeat(50), "a\"b\nc", "q".repeat(39) + "😀"]) {
  rec.case(`scope gate ${JSON.stringify(value)}`, "scopeGate", { value }, () => parseScopeGateMode(value ?? undefined));
}
for (const env of [{}, { RAG_TOP_K: "1" }, { RAG_TOP_K: "" }, Object.fromEntries(NAMES.map((n) => [n, "1"]))]) {
  rec.case(`retired ${Object.keys(env).length} ${JSON.stringify(env).slice(0, 30)}`, "retired", { env }, () =>
    findRetiredSettings(env).map((n) => [n, describeRetiredSetting(n)]));
}
rec.case("describe unknown retired", "describeRetired", { name: "NOPE" }, () => describeRetiredSetting("NOPE"));
for (const value of [null, "", " ", "0.0.0.0", " 127.0.0.1 ", "::", "::1", "localhost", "LOCALHOST", "example.com", "1.2.3.256", "[::1]", "a b", "http://x", "x".repeat(80), "fe80::1%eth0", "*", "😀".repeat(30)]) {
  rec.case(`bind host ${JSON.stringify(value)}`, "bindHost", { value }, () =>
    resolveBindHost(value === null ? {} : { BIND_HOST: value }));
}
for (const [name, configured, env, files] of [
  ["none", null, {}, {}],
  ["configured", "  x  ", {}, {}],
  ["blank", "  ", { STRADA_HOME: "<tmp>/sh" }, {}],
  ["legacy", null, { STRADA_HOME: "<tmp>/sh" }, { "other/.strada-memory/a": "" }],
  ["legacy file", null, { STRADA_HOME: "<tmp>/sh" }, { "other/.strada-memory": "f" }],
  ["same", null, { STRADA_HOME: "<tmp>/other" }, {}],
  ["tilde", null, { STRADA_HOME: "~/sh" }, {}],
] as [string, string | null, Record<string, string>, Files][]) {
  layout(files);
  rec.case(`memory path ${name}`, "memoryPath", { configured, env, files }, () =>
    unfill(resolveMemoryDbPath(configured ?? undefined, fill(env), fill("<tmp>/other"))));
}
for (const [name, env, files] of [
  ["explicit", { MCP_CONFIG_PATH: "x" }, {}],
  ["none", {}, {}],
  ["current", {}, { "home/.strada/mcp.json": "" }],
  ["strada home", { STRADA_HOME: "<tmp>/sh" }, {}],
  ["strada home old", { STRADA_HOME: "<tmp>/sh" }, { "sh/.strada/mcp.json": "" }],
  ["strada home both", { STRADA_HOME: "<tmp>/sh" }, { "sh/.strada/mcp.json": "", "sh/mcp.json": "" }],
  ["spaced strada home", { STRADA_HOME: " <tmp>/sh " }, { "sh/mcp.json": "" }],
  ["empty strada home", { STRADA_HOME: "" }, {}],
] as [string, Record<string, string>, Files][]) {
  layout(files);
  rec.case(`mcp path ${name}`, "mcpPath", { env, files }, () => unfill(resolveMcpConfigPath(fill(env))));
}
for (const [name, path, files] of PROJECT.concat([["empty", "", {}], ["root", "/", {}]])) {
  layout(files);
  rec.case(`validate project ${name}`, "projectPath", { path, files }, () =>
    unfill(validateProjectPath(fill(path))));
}

process.chdir(tmpdir());
rmSync(root, { recursive: true, force: true });
rec.write();

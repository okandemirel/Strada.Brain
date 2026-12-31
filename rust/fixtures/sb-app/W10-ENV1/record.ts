// Which value each reader of the original sees when a key is set in the process environment, in
// `.env`, in both, or empty. Each case runs the original in a process of its own: it imports
// `config.ts`, which loads the `.env`, and then asks.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ENV1/record.ts \
//     rust/fixtures/sb-app/W10-ENV1/env.json
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

/** `[name, value in the process, value in the .env]`. */
const KEYS: [string, string, string][] = [
  ["STRADA_AUTO_UPDATE_STASH", "true", "false"],
  ["STRADA_DAEMON", "1", "0"],
  ["STRADA_LAUNCHER_PATH", "/invented/p/strada", "/invented/d/strada"],
  ["SOUL_FILE", "p-soul.md", "d-soul.md"],
  ["SOUL_FILE_WEB", "p-web.md", "d-web.md"],
  ["AGENT_CORE_FLAG_SET", "p-flags", "d-flags"],
  ["HNSW_M", "17", "18"],
  ["HNSW_DISABLED", "true", "false"],
  ["STRADA_ASSETS_LOCAL_ROOT", "/invented/p/assets", "/invented/d/assets"],
  ["STRADA_UNITY_BIN", "/invented/p/Unity", "/invented/d/Unity"],
  ["LOG_FILE", "p.log", "d.log"],
  ["SETUP_WIZARD_PORT", "3101", "3102"],
  ["OPENAI_MODEL", "p-model", "d-model"],
  ["OPENCODE_API_KEY", "p-opencode", "d-opencode"],
  ["OPENCODE_BASE_URL", "http://127.0.0.1:1/p", "http://127.0.0.1:1/d"],
  ["MEMORY_DB_PATH", "/invented/p/memory", "/invented/d/memory"],
  ["GROQ_API_KEY", "p-groq", "d-groq"],
  ["OPENAI_API_KEY", "p-openai", "d-openai"],
  ["STT_PROVIDER", "groq", "openai"],
  ["STT_MODEL", "p-stt", "d-stt"],
  ["BROWSER_HEADLESS", "false", "true"],
  ["BROWSER_TIMEOUT_MS", "111", "222"],
  ["WEB_TRUSTED_ORIGINS", "http://p.invalid", "http://d.invalid"],
  ["STRADA_AGENT_NAME", "Pim", "Dot"],
  ["HTTPS_PROXY", "http://127.0.0.1:1", "http://127.0.0.1:2"],
  ["NO_PROXY", "p.invalid", "d.invalid"],
  ["NODE_USE_ENV_PROXY", "1", "1"],
  ["PROVIDER_MIN_REQUEST_INTERVAL_MS", "11", "22"],
  ["FRAMEWORK_PROMPT_MAX_CHARS", "3000", "4000"],
  ["VAULT_CONTEXT_BUDGET_TOKENS", "1234", "5678"],
  ["VAULT_WATCH_POLL_INTERVAL_MS", "300", "400"],
  ["CHOKIDAR_USEPOLLING", "1", "0"],
  ["CHOKIDAR_INTERVAL", "50", "60"],
  ["LOG_LEVEL", "debug", "warn"],
  ["FORCE_COLOR", "0", "1"],
  ["WORKSPACE_COPY_EXCLUDES", "p-dir", "d-dir"],
  ["HOME", "/invented/p/home", "/invented/d/home"],
  ["TMPDIR", "/invented/p/tmp/", "/invented/d/tmp"],
  ["TZ", "Asia/Tokyo", "America/Lima"],
  ["NODE_EXTRA_CA_CERTS", "<ca>/p.pem", "<ca>/d.pem"],
];

const repository = process.cwd();
const home = realpathSync(process.env["HOME"]!);
const ca = join(home, "ca");
mkdirSync(ca);
for (const name of ["p", "d"]) {
  execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "3650", "-subj",
    `/CN=invented-${name}`, "-keyout", join(ca, `${name}.key`), "-out", join(ca, `${name}.pem`)], { stdio: "ignore" });
}

const reader = join(home, "reader.mts");
const source = (path: string): string => JSON.stringify(join(repository, "src", path));
writeFileSync(
  reader,
  `import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { X509Certificate } from "node:crypto";
import tls from "node:tls";
await import(${source("config/config.ts")});
const keys = JSON.parse(process.argv[2]) as string[];
const { parsePositiveIntEnv } = await import(${source("vault/env-helpers.ts")});
const { workspaceCopyExcludes } = await import(${source("agents/multi/lease-copy-excludes.ts")});
const { vaultContextBudgetTokens } = await import(${source("agent-core/engine/setup.ts")});
const { FRAMEWORK_PROMPT_MAX_CHARS } = await import(${source("intelligence/framework/framework-prompt-generator.ts")});
const { envProxySettings } = await import(${source("common/env-proxy.ts")});
const { resolveProviderModelCatalogPath } = await import(${source("agents/providers/provider-model-catalog-store.ts")});
const values: Record<string, string | null> = {};
for (const key of keys) values[key] = process.env[key] ?? null;
const extra = tls.getCACertificates("extra").map((pem) => new X509Certificate(pem).subject);
const child = execFileSync("sh", ["-c", 'printf "%s|%s|%s" "\${OPENAI_MODEL-unset}" "\${SOUL_FILE-unset}" "\${TMPDIR-unset}"']).toString();
writeFileSync(process.argv[3], JSON.stringify({
  values,
  homedir: process.env["HOME"] === undefined ? null : homedir(),
  tmpdir: tmpdir(),
  zone: process.env["TZ"] ? Intl.DateTimeFormat().resolvedOptions().timeZone : null,
  startupCa: extra.map((subject) => subject.replace("CN=invented-", "")),
  child,
  positiveInt: parsePositiveIntEnv("HNSW_M", 7),
  excludes: workspaceCopyExcludes(),
  vaultBudget: vaultContextBudgetTokens(),
  promptMax: FRAMEWORK_PROMPT_MAX_CHARS,
  proxy: envProxySettings().kind,
  catalog: resolveProviderModelCatalogPath().replace(process.cwd(), "<cwd>"),
}));
`,
);

const names = KEYS.map(([name]) => name);
const fill = (value: string): string => value.replace("<ca>", ca);
const unfill = <T>(value: T): T => JSON.parse(JSON.stringify(value).split(ca).join("<ca>")) as T;

type Scenario = { env: Record<string, string>; dotenv: Record<string, string> };
const pick = (at: 1 | 2): Record<string, string> => Object.fromEntries(KEYS.map((row) => [row[0], row[at]]));
const empty = Object.fromEntries(names.map((name) => [name, ""]));
const SCENARIOS: [string, Scenario][] = [
  ["nothing set", { env: {}, dotenv: {} }],
  ["process only", { env: pick(1), dotenv: {} }],
  ["dotenv only", { env: {}, dotenv: pick(2) }],
  ["both, the process wins", { env: pick(1), dotenv: pick(2) }],
  ["empty in the process, set in dotenv", { env: empty, dotenv: pick(2) }],
  ["empty in dotenv", { env: {}, dotenv: empty }],
  ["empty in the process", { env: empty, dotenv: {} }],
  ["set in the process, empty in dotenv", { env: pick(1), dotenv: empty }],
];

const record = recorder("W10-ENV1");
for (const [name, scenario] of SCENARIOS) {
  const root = mkdtempSync(join(tmpdir(), "case-"));
  const out = join(root, "out.json");
  writeFileSync(join(root, ".env"), Object.entries(scenario.dotenv).map(([k, v]) => `${k}="${fill(v)}"\n`).join(""));
  const env: Record<string, string> = {
    PATH: process.env["PATH"]!,
    STRADA_HOME: root,
    STRADA_SOURCE_CHECKOUT: "false",
    ...Object.fromEntries(Object.entries(scenario.env).map(([k, v]) => [k, fill(v)])),
  };
  const run = spawnSync(process.execPath, ["--import", "tsx", reader, JSON.stringify(names), out], { cwd: repository, env, encoding: "utf8" });
  if (run.status !== 0) throw new Error(`${name}: ${run.stderr}`);
  const { readFileSync } = await import("node:fs");
  record.case(name, "readers", scenario, () => unfill(JSON.parse(readFileSync(out, "utf8"))));
}
// What a child of the process gets besides the environment. Node marks every descriptor above 2
// close-on-exec and raises the open-file limit when it starts. The shell below holds one
// descriptor and a low soft limit, starts Node, and asks Node's child about both.
const asked = `(: <&5) 2>/dev/null && printf "fd open, " || printf "fd closed, "; [ "$(ulimit -n)" -gt 100 ] && printf raised || printf same`;
const ask = `process.stdout.write(require("node:child_process").execFileSync("sh", ["-c", ${JSON.stringify(asked)}]))`;
const started = spawnSync("sh", ["-c", 'ulimit -S -n 100; exec 5</dev/null; exec "$0" -e "$1"', process.execPath, ask], { encoding: "utf8" });
record.case("what a child is left", "process", {}, () => started.stdout);
// The second load: the setup wizard saved a `.env` while the process ran.
const again = join(home, "again.mts");
writeFileSync(
  again,
  `import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
await import(${source("config/config.ts")});
const { reloadEnvAfterSetup } = await import(${source("core/setup-env-reload.ts")});
const { keys, next, removed } = JSON.parse(process.argv[2]);
const path = join(process.env.STRADA_HOME!, ".env");
writeFileSync(path, next);
reloadEnvAfterSetup({ path, removedKeys: removed });
const values: Record<string, string | null> = {};
for (const key of keys) values[key] = process.env[key] ?? null;
const child = execFileSync("sh", ["-c", 'printf "%s|%s" "\\\${OPENAI_MODEL-unset}" "\\\${GROQ_API_KEY-unset}"']).toString();
writeFileSync(process.argv[3], JSON.stringify({ values, child }));
`,
);
const RELOAD_KEYS = ["OPENAI_MODEL", "GROQ_API_KEY", "SOUL_FILE", "STRADA_DAEMON_ENABLED", "LOG_FILE"];
type Reload = { env: Record<string, string>; dotenv: Record<string, string>; next: Record<string, string>; removed: string[] };
const RELOADS: [string, Reload][] = [
  ["no .env at start, the setup writes one", { env: {}, dotenv: {}, next: { OPENAI_MODEL: "n-model", SOUL_FILE: "n-soul.md" }, removed: [] }],
  ["the new .env overrides, the process too", {
    env: { OPENAI_MODEL: "p-model", STRADA_DAEMON_ENABLED: "false", LOG_FILE: "p.log" },
    dotenv: { GROQ_API_KEY: "d-groq", SOUL_FILE: "d-soul.md" },
    next: { OPENAI_MODEL: "n-model", SOUL_FILE: "" },
    removed: [],
  }],
  ["removed keys are dropped, a named one comes back", {
    env: { GROQ_API_KEY: "p-groq", LOG_FILE: "p.log" },
    dotenv: { OPENAI_MODEL: "d-model", STRADA_DAEMON_ENABLED: "false" },
    next: { LOG_FILE: "n.log", STRADA_DAEMON_ENABLED: "true" },
    removed: ["GROQ_API_KEY", "OPENAI_MODEL", "LOG_FILE"],
  }],
];
const lines = (entries: Record<string, string>): string => Object.entries(entries).map(([k, v]) => `${k}="${v}"\n`).join("");
for (const [name, scenario] of RELOADS) {
  const root = mkdtempSync(join(tmpdir(), "again-"));
  const out = join(root, "out.json");
  writeFileSync(join(root, ".env"), lines(scenario.dotenv));
  const env = { PATH: process.env["PATH"]!, STRADA_HOME: root, STRADA_SOURCE_CHECKOUT: "false", ...scenario.env };
  const asked = JSON.stringify({ keys: RELOAD_KEYS, next: lines(scenario.next), removed: scenario.removed });
  const run = spawnSync(process.execPath, ["--import", "tsx", again, asked, out], { cwd: repository, env, encoding: "utf8" });
  if (run.status !== 0) throw new Error(`${name}: ${run.stderr}`);
  const { readFileSync } = await import("node:fs");
  record.case(name, "reload", scenario, () => JSON.parse(readFileSync(out, "utf8")));
}
record.write();

// Records the first-run rehearsal and the provider smoke of the original:
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-devtools/W11-COMPACT1/record.ts \
//     rust/fixtures/sb-devtools/W11-COMPACT1/cases.json
// Needs `npm ci` and `npm run build` (the smoke loads `dist/`). Each run is a copy of the script
// in an invented world: `npx` and `git` are fakes, and a provider is a local sink.
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../../..");
const out = process.env.SB_REPLAY_OUT!;
const route = pathToFileURL(path.join(here, "worlds/route.mjs")).href;
const nodeBin = process.execPath;
const tsx = path.join(repo, "node_modules/.bin/tsx");

interface Reply { status?: number; headers?: Record<string, string>; body?: string; hang?: boolean }
interface Case {
  name: string;
  argv?: string[];
  /** set (or, with null, removed) over the base environment */
  env?: Record<string, string | null>;
  files?: Record<string, string>;
  replies?: Reply[];
  /** dist files that are absent (smoke). */
  nodist?: string[];
  /** rehearsal: what the fake npx does for the two doctor runs (shell). */
  doctor?: [string, string];
  /** rehearsal: "real" persistence, or shell that stands for the child. */
  persist?: string;
  /** what the fake git does (shell), or null: no git on PATH. */
  git?: string | null;
  /** no npx on PATH */
  nonpx?: boolean;
  /** run without the right to pass over a file's mode, which root has. */
  plain?: boolean;
  /** paths of the world whose text is part of the result. */
  look?: string[];
}

function put(root: string, rel: string, text: string, mode?: number) {
  const at = path.join(root, rel);
  mkdirSync(path.dirname(at), { recursive: true });
  writeFileSync(at, text);
  if (mode) chmodSync(at, mode);
}

const q = (text: string) => `'${text.replaceAll("'", `'\\''`)}'`;

/** The fake npx: logs the call and runs what the case plans for it. */
function fakeNpx(root: string, recipe: Case): string {
  const persist = recipe.persist ?? "real";
  return [
    "#!/bin/sh",
    `W=${q(root)}`,
    'log() { printf "%s|%s|%s|%s|%s|%s|%s|%s\\n" "$1" "$(pwd -P)" "$HOME" "$STRADA_HOME" "$STRADA_SOURCE_CHECKOUT" "$UNITY_PROJECT_PATH" "$REHEARSAL_ENV_PATH" "$REHEARSAL_OWNED" >> "$W/calls"; }',
    'if [ "$2" = "--eval" ]; then',
    "  log persist",
    '  printf "%s\\n" "$REHEARSAL_LINES" >> "$W/lines"',
    persist === "real" ? `  exec ${q(nodeBin)} ${q(tsx)} --eval "$3"` : persist,
    "else",
    "  log doctor",
    '  n=1; [ -e "$W/ran" ] && n=2; : > "$W/ran"',
    `  if [ $n = 1 ]; then ${recipe.doctor?.[0] ?? ":"}`,
    `  else ${recipe.doctor?.[1] ?? ":"}`,
    "  fi",
    "fi",
    "",
  ].join("\n");
}

function makeWorld(recipe: Case, script: string): string {
  const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "compact1-")));
  put(root, "package.json", `${JSON.stringify({ name: "strada-brain", version: "1.2.3", type: "module" })}\n`);
  for (const dir of ["tmp", "home", "project", "bin"]) mkdirSync(path.join(root, dir));
  mkdirSync(path.dirname(path.join(root, "scripts", script)), { recursive: true });
  copyFileSync(path.join(repo, "scripts", script), path.join(root, "scripts", script));
  symlinkSync(path.join(repo, "node_modules"), path.join(root, "node_modules"), "dir");
  symlinkSync(path.join(repo, "src"), path.join(root, "src"), "dir");
  if (!recipe.nodist) symlinkSync(path.join(repo, "dist"), path.join(root, "dist"), "dir");
  else
    for (const rel of ["config/config.js", "core/provider-config.js", "agents/providers/provider-registry.js"])
      if (!recipe.nodist.includes(rel)) put(root, `dist/${rel}`, "");
  if (!recipe.nonpx) put(root, "bin/npx", fakeNpx(root, recipe), 0o755);
  if (recipe.git !== null)
    put(root, "bin/git", `#!/bin/sh\nprintf "git %s|%s|%s\\n" "$*" "$(pwd -P)" "$DEVELOPER_DIR" >> ${q(root)}/calls\n${recipe.git ?? "exit 0"}\n`, 0o755);
  // Nothing that signs in may be reached by a subscription path.
  for (const tool of ["claude", "codex", "security"]) put(root, `bin/${tool}`, `#!/bin/sh\necho "${tool} $*" >> ${q(root)}/calls\nexit 1\n`, 0o755);
  for (const [rel, text] of Object.entries(recipe.files ?? {})) put(root, rel, text.replaceAll("<ROOT>", root));
  return root;
}

const startSink = (root: string, replies: Reply[]) =>
  new Promise<{ port: string; stop: () => void }>((resolve, reject) => {
    put(root, "sink/plan.json", JSON.stringify(replies));
    const child = spawn(nodeBin, [path.join(here, "worlds/sink.mjs"), path.join(root, "sink")], { env: {}, stdio: ["ignore", "pipe", "inherit"] });
    child.stdout.once("data", (c) => resolve({ port: String(c).trim(), stop: () => child.kill("SIGKILL") }));
    child.once("error", reject);
  });

function run(root: string, script: string, argv: string[], env: Record<string, string>, plain: boolean): Promise<{ code: number | null; out: string; err: string }> {
  return new Promise((resolve) => {
    const capless = plain && process.getuid?.() === 0 ? ["setpriv", "--bounding-set", "-dac_override,-dac_read_search"] : [];
    const [program, ...rest] = [...capless, nodeBin, path.join(root, "scripts", script), ...argv];
    const child = spawn(program!, rest, { cwd: root, env, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (c) => { stdout += c; });
    child.stderr.setEncoding("utf8").on("data", (c) => { stderr += c; });
    child.on("close", (code) => resolve({ code, out: stdout, err: stderr }));
  });
}

function mask(text: string, root: string, port: string): string {
  let masked = text.replaceAll(root, "<ROOT>");
  if (port) masked = masked.replaceAll(`127.0.0.1:${port}`, "127.0.0.1:<SINK>");
  return masked
    .replace(/(strada-first-run-(?:home|project)-)[A-Za-z0-9]{6}/g, "$1XXXXXX")
    .replace(/\(\d+ ms\)/g, "(N ms)")
    .replace(/"ms": \d+/g, '"ms": N')
    .replace(/\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d{3}Z)?/g, "<TIME>");
}

/** What a script that did not catch an error prints of it, without the stack. */
const errorLine = (stderr: string) => stderr.split("\n").find((l) => /^\w*(Error\b.*)?: /.test(l) && /Error/.test(l));

const LEFT = /(^|\/)strada-first-run-[a-z]+-[A-Za-z0-9]{6}\//;

function tree(dir: string, prefix = ""): string[] {
  return readdirSync(dir).sort().flatMap((name) => {
    const full = path.join(dir, name);
    return statSync(full).isDirectory() ? [`${prefix}${name}/`, ...tree(full, `${prefix}${name}/`)] : [`${prefix}${name}`];
  });
}

/** What is in the folders a run left, `.git` apart, and whether others may read it. */
function kept(root: string): Record<string, string> {
  const tmp = path.join(root, "tmp");
  const files = tree(tmp).filter((p) => LEFT.test(p) && !p.endsWith("/"));
  return Object.fromEntries(files.map((p) => [p, `${(statSync(path.join(tmp, p)).mode & 0o077) === 0 ? "private" : "shared"} ${readFileSync(path.join(tmp, p), "utf8")}`]));
}

async function record(script: string, recipe: Case) {
  const root = makeWorld(recipe, script);
  let sink: { port: string; stop: () => void } | undefined;
  try {
    const smoke = script === "provider-smoke.mjs";
    if (smoke) sink = await startSink(root, recipe.replies ?? []);
    const port = sink?.port ?? "";
    const env: Record<string, string> = {
      PATH: `${root}/bin:/usr/bin:/bin`,
      HOME: `${root}/home`,
      STRADA_HOME: `${root}/home`,
      TMPDIR: `${root}/tmp`,
      TZ: "UTC",
      LANG: "en_US.UTF-8",
      NODE_OPTIONS: `--import=${route}`,
      ...(smoke ? { STRADA_SOURCE_CHECKOUT: "false", UNITY_PROJECT_PATH: `${root}/project`, W11_SINK: port } : {}),
    };
    for (const [k, v] of Object.entries(recipe.env ?? {}))
      if (v === null) delete env[k];
      else env[k] = v.replaceAll("<ROOT>", root).replaceAll("<SINK>", port);
    const ran = await run(root, script, (recipe.argv ?? []).map((a) => a.replaceAll("<ROOT>", root)), env, recipe.plain === true);
    const m = (text: string) => mask(text, root, port);
    const read = (rel: string) => (existsSync(path.join(root, rel)) ? readFileSync(path.join(root, rel), "utf8") : null);
    const uncaught = errorLine(ran.err);
    const after: Record<string, string | null> = {};
    for (const rel of recipe.look ?? []) after[rel] = read(rel) === null ? null : m(read(rel)!);
    return {
      ...recipe,
      code: ran.code,
      stdout: m(ran.out),
      ...(uncaught === undefined || !/\n\s+at /.test(ran.err) ? { stderr: m(ran.err) } : { error: m(uncaught) }),
      ...(smoke
        ? { calls: m(read("calls") ?? ""), requests: (read("sink/requests.jsonl") ?? "").split("\n").filter(Boolean).map((l) => JSON.parse(m(l))) }
        : {
            calls: m(read("calls") ?? ""),
            lines: m(read("lines") ?? ""),
            left: m(tree(path.join(root, "tmp")).filter((p) => LEFT.test(p)).join("\n")),
            kept: recipe.plain ? {} : JSON.parse(m(JSON.stringify(kept(root)))),
          }),
      after,
    };
  } finally {
    sink?.stop();
    if (recipe.plain) execFileSync("chmod", ["-R", "u+rwx", root]);
    rmSync(root, { recursive: true, force: true });
  }
}

async function recordAll(script: string, cases: Case[]) {
  const done = [];
  for (const recipe of cases) {
    done.push(await record(script, recipe));
    console.log(recipe.name, done.at(-1)!.code);
  }
  return done;
}

/* --- the rehearsal ------------------------------------------------------------- */

const say = (text: string) => `printf '%s\\n' ${q(text)}`;
const UNSET = `${say("[FAIL] Configuration: No .env file was found. Run: strada setup")}; ${say("There are blocking issues.")}; exit 1`;
const SET = `${say("[PASS] Configuration")}; ${say("Supported project matrix")}; ${say("  - Strada.Core: missing")}; exit 1`;
const ok: [string, string] = [UNSET, SET];
const rehearsal = (name: string, extra: Partial<Case> = {}): Case => ({ name, doctor: ok, ...extra });
const JSONOUT = ["--json", "<ROOT>/report.json"];
const canned = (stdout: string, stderr: string, code: number, write = "") =>
  `  ${write}${say(stdout)}; printf '%s' ${q(stderr)} >&2; exit ${code}`;
const toEnv = (text: string) => `printf '%s\\n' ${q(text)} > "$REHEARSAL_ENV_PATH"; `;

const rehearsals: Case[] = [
  rehearsal("proven", { argv: JSONOUT, look: ["report.json"] }),
  rehearsal("keep", { argv: ["--keep"] }),
  { name: "help", argv: ["--help"] },
  { name: "help-with-others", argv: ["--keep", "--help", "--json", "x"] },
  { name: "unknown", argv: ["--nope"] },
  { name: "help-then-unknown", argv: ["--help", "extra"] },
  { name: "empty-argument", argv: [""] },
  rehearsal("json-without-value", { argv: ["--json"] }),
  rehearsal("json-empty", { argv: ["--json", ""] }),
  rehearsal("json-twice", { argv: ["--json", "<ROOT>/a.json", "--json", "<ROOT>/b.json"], look: ["a.json", "b.json"] }),
  rehearsal("json-takes-a-flag", { argv: ["--json", "--keep"], look: ["--keep"] }),
  rehearsal("json-relative", { argv: ["--json", "rel.json"], look: ["rel.json"] }),
  rehearsal("json-no-folder", { argv: ["--json", "<ROOT>/none/x.json"] }),
  rehearsal("json-is-folder", { argv: ["--json", "<ROOT>/home"] }),
  rehearsal("unconfigured-passes", { doctor: [say("all good"), SET] }),
  rehearsal("unconfigured-no-command", { doctor: [`${say("NO .ENV FILE WAS FOUND")}; ${say("BLOCKING ISSUES")}`, SET] }),
  rehearsal("unconfigured-setup-web", { argv: JSONOUT, doctor: [`${say("no .env file was found, run setup:web")}; ${say("blocking issues")}`, SET] }),
  rehearsal("unconfigured-exit-only", { doctor: [`${say("No .env file was found; strada setup")}; exit 3`, SET] }),
  rehearsal("unconfigured-on-stderr", { doctor: [`{ ${say("No .env file was found. STRADA SETUP")}; } >&2; exit 1`, SET] }),
  rehearsal("unconfigured-split-streams", { doctor: [`printf 'No .env file was found. strada' ; echo 'setup' >&2; exit 1`, SET] }),
  rehearsal("configured-nothing", { argv: JSONOUT, look: ["report.json"], doctor: [UNSET, "exit 1"] }),
  rehearsal("configured-no-matrix", { doctor: [UNSET, `${say("[PASS] Configuration")}; ${say("Strada.Core")}`] }),
  rehearsal("configured-crashed-undefined", { doctor: [UNSET, `${SET.replace("exit 1", "")} ${say("Cannot read properties of undefined (reading 'x')")}`] }),
  rehearsal("configured-crashed-rejection", { doctor: [UNSET, `${SET.replace("exit 1", "")} ${say("Unhandled Rejection at x")}; exit 1`] }),
  rehearsal("configured-lower-case", { doctor: [UNSET, `${say("[pass] configuration")}; ${say("supported project matrix strada.core")}`] }),
  rehearsal("missing-command-not-found", { argv: JSONOUT, look: ["report.json"], doctor: [`echo 'sh: 1: tsx: not found' >&2; exit 127`, `echo 'COMMAND NOT FOUND' >&2; exit 127`] }),
  rehearsal("missing-loader", { doctor: [`echo "Error: Cannot find module 'tsx'" >&2; exit 1`, `echo 'TypeError [ERR_UNKNOWN_FILE_EXTENSION]: x' >&2; exit 1`] }),
  rehearsal("missing-said-on-stdout", { doctor: [`echo 'command not found'; exit 1`, SET] }),
  rehearsal("missing-said-on-success", { doctor: [`echo 'command not found' >&2; ${UNSET.replace("exit 1", "exit 0")}`, SET] }),
  rehearsal("doctor-killed", { doctor: [`${UNSET.replace("exit 1", "")} kill -9 $$`, `${SET.replace("exit 1", "")} kill -TERM $$`] }),
  rehearsal("doctor-too-much", { doctor: [`${say("No .env file was found: strada setup")}; head -c 21000000 /dev/zero | tr '\\0' x`, `head -c 21000000 /dev/zero | tr '\\0' x; ${SET}`] }),
  rehearsal("npx-absent", { argv: JSONOUT, nonpx: true, look: ["report.json"] }),
  rehearsal("git-fails", { git: "exit 128" }),
  rehearsal("git-absent", { git: null }),
  rehearsal("persist-disk-differs", { persist: canned('{"diskMatchesCommit":false}', "", 0, toEnv("UNITY_PROJECT_PATH=<elsewhere>")) }),
  rehearsal("persist-not-written", { argv: JSONOUT, look: ["report.json"], persist: canned('{"diskMatchesCommit":true}', "", 0) }),
  rehearsal("persist-no-project", { persist: canned('{"diskMatchesCommit":true}', "", 0, toEnv("WEB_PORT=3000")) }),
  rehearsal("persist-empty-file", { persist: canned('{"diskMatchesCommit":false}', "", 0, ': > "$REHEARSAL_ENV_PATH"; ') }),
  rehearsal("persist-fails", { argv: JSONOUT, look: ["report.json"], persist: canned("", "Error: EACCES: permission denied, open '/x/.env'", 1) }),
  rehearsal("persist-fails-long", { argv: JSONOUT, look: ["report.json"], persist: canned("", `${"e".repeat(299)}\u{1F600}${"f".repeat(40)}`, 1) }),
  rehearsal("persist-fails-silently", { persist: canned("", "", 7) }),
  rehearsal("persist-command-not-found", { argv: JSONOUT, look: ["report.json"], persist: canned("", "sh: tsx: command not found", 127) }),
  rehearsal("persist-writes-a-folder", { persist: canned('{"diskMatchesCommit":true}', "", 0, 'mkdir "$REHEARSAL_ENV_PATH"; ') }),
  rehearsal("json-past-a-missing-folder", { argv: ["--json", "none/../x.json"], look: ["x.json"] }),
  rehearsal("json-full-disk", { argv: ["--json", "/dev/full"] }),
  rehearsal("tmp-missing", { env: { TMPDIR: "<ROOT>/gone" } }),
  rehearsal("tmp-odd-name", { argv: ["--keep"], env: { TMPDIR: `<ROOT>/tmp/sp ace #q"u'$HOME` }, files: { [`tmp/sp ace #q"u'$HOME/x`]: "" } }),
  rehearsal("home-not-removed", { plain: true, argv: JSONOUT, look: ["report.json"], doctor: [UNSET, `chmod 500 "$HOME"; ${SET}`] }),
  rehearsal("project-not-removed", { plain: true, doctor: [UNSET, `: > "$UNITY_PROJECT_PATH/Assets/a"; chmod 500 "$UNITY_PROJECT_PATH/Assets"; rm -r "$UNITY_PROJECT_PATH/Packages" "$UNITY_PROJECT_PATH/ProjectSettings"; ${SET}`] }),
];

/* --- the smoke ------------------------------------------------------------------- */

const openai = (text: string, usage: unknown = { prompt_tokens: 11, completion_tokens: 2, total_tokens: 13 }) =>
  JSON.stringify({ id: "x", object: "chat.completion", created: 1, model: "m", choices: [{ index: 0, message: { role: "assistant", content: text }, finish_reason: "stop" }], ...(usage === null ? {} : { usage }) });
const claude = (text: string, usage: unknown = { input_tokens: 9, output_tokens: 1 }) =>
  JSON.stringify({ id: "msg_1", type: "message", role: "assistant", model: "m", content: [{ type: "text", text }], stop_reason: "end_turn", stop_sequence: null, ...(usage === null ? {} : { usage }) });
const ollama = (text: string, extra: object = { prompt_eval_count: 7, eval_count: 3 }) =>
  JSON.stringify({ model: "llama3.3", message: { role: "assistant", content: text }, done: true, done_reason: "stop", ...extra });
const err = (status: number, message: string): Reply => ({ status, body: JSON.stringify({ error: { message, type: "invalid_request_error" } }) });
const OLLAMA = { PROVIDER_CHAIN: "ollama", OLLAMA_BASE_URL: "http://127.0.0.1:<SINK>" };
const smoke = (name: string, env: Record<string, string | null> = {}, extra: Partial<Case> = {}): Case => ({ name, env, ...extra });
const K = { KIMI_API_KEY: "kimi-test-key", OPENAI_API_KEY: "openai-test-key" };

const LOG = ["home/strada-brain.log"];
const SUBSCRIBED = { OPENAI_AUTH_MODE: "chatgpt-subscription", OPENAI_CHATGPT_AUTH_FILE: "<ROOT>/auth.json", PROVIDER_CHAIN: "openai" };
const AUTH = { "auth.json": JSON.stringify({ tokens: { access_token: "token-test", account_id: "account-test", refresh_token: "refresh-test" } }) };
const PONG = { id: "r", status: "completed", output: [{ type: "message", role: "assistant", content: [{ type: "output_text", text: "pong" }] }], usage: { input_tokens: 4, output_tokens: 2, total_tokens: 6 } };
const PONGED: Reply = {
  headers: { "content-type": "text/event-stream" },
  body: [{ type: "response.output_text.delta", delta: "pong" }, { type: "response.completed", response: PONG }].map((e) => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(""),
};

const smokes: Case[] = [
  smoke("no-dist", {}, { nodist: ["config/config.js", "core/provider-config.js", "agents/providers/provider-registry.js"] }),
  smoke("no-provider-config", {}, { nodist: ["core/provider-config.js"] }),
  smoke("no-registry", {}, { nodist: ["agents/providers/provider-registry.js"] }),
  smoke("no-logger", {}, { nodist: ["utils/logger.js"] }),
  smoke("no-project", { UNITY_PROJECT_PATH: null }),
  smoke("project-gone", { UNITY_PROJECT_PATH: "<ROOT>/nowhere", ...K }),
  smoke("bad-value", { LOG_LEVEL: "loud", ...K }),
  smoke("chain-commas-no-key", { PROVIDER_CHAIN: "," }),
  smoke("chain-blank-no-key", { PROVIDER_CHAIN: " " }),
  smoke("chain-unknown-no-key", { PROVIDER_CHAIN: "nothing" }),
  smoke("ollama-list", { PROVIDER_CHAIN: "ollama" }, { argv: ["--list"] }),
  smoke("nothing-configured", {}),
  smoke("nothing-list", {}, { argv: ["--list"] }),
  smoke("detected-list", { ...K, DEEPSEEK_API_KEY: "ds-test", GEMINI_API_KEY: "g-test", OPENCODE_API_KEY: "oc-test", ANTHROPIC_API_KEY: "a-test" }, { argv: ["--list"] }),
  smoke("chain-list", { ...K, PROVIDER_CHAIN: "  KIMI , openai,kimi,, OpenAI ,  " }, { argv: ["--list"] }),
  smoke("chain-of-commas", { ...K, PROVIDER_CHAIN: " , ,, " }, { argv: ["--list"] }),
  smoke("chain-unknown-name", { ...K, PROVIDER_CHAIN: "nothing,kimi" }, { argv: ["--list"] }),
  smoke("forced-list", { ...K }, { argv: ["--provider", " KIMI ", "--list"] }),
  smoke("forced-twice", { ...K }, { argv: ["--provider", "openai", "--provider", "kimi", "--list"] }),
  smoke("forced-empty", { ...K }, { argv: ["--provider", "", "--list"] }),
  smoke("forced-blank", { ...K }, { argv: ["--provider", "  ", "--list"] }),
  smoke("forced-blank-call", { ...K }, { argv: ["--provider", "  "] }),
  smoke("forced-last", { ...K }, { argv: ["--list", "--provider"] }),
  smoke("forced-flag", { ...K }, { argv: ["--provider", "--list"] }),
  smoke("forced-unknown", { ...K }, { argv: ["--provider", "Nothing"] }),
  smoke("forced-prototype-name", { ...K }, { argv: ["--provider", "constructor"] }),
  smoke("forced-no-key", { KIMI_API_KEY: "kimi-test-key" }, { argv: ["--provider", "openai"] }),
  smoke("unknown-flags", { ...K }, { argv: ["--bogus", "positional", "--list"] }),
  smoke("ollama-answers", OLLAMA, { replies: [{ body: ollama("pong") }] }),
  smoke("ollama-no-usage", OLLAMA, { replies: [{ body: ollama("pong", {}) }] }),
  smoke("ollama-refuses", OLLAMA, { replies: [err(400, "model 'llama3.3' not found")] }),
  smoke("ollama-not-json", OLLAMA, { replies: [{ body: "<html>", headers: { "content-type": "text/html" } }] }),
  smoke("ollama-no-base", { PROVIDER_CHAIN: "ollama", OLLAMA_BASE_URL: "" }, { replies: [{ body: ollama("pong") }] }),
  smoke("ollama-default-base", { PROVIDER_CHAIN: "ollama" }, { replies: [{ body: ollama("pong") }] }),
  smoke("ollama-unreachable", { PROVIDER_CHAIN: "ollama", OLLAMA_BASE_URL: "http://127.0.0.1:1" }),
  smoke("ollama-model", { ...OLLAMA, OLLAMA_MODEL: "tiny:1b" }, { replies: [{ body: ollama("  pong\n\n\tagain  ") }] }),
  smoke("long-reply", OLLAMA, { replies: [{ body: ollama(`${"a".repeat(79)}\u{1F600}${"b".repeat(9)}`) }] }),
  smoke("exactly-eighty", OLLAMA, { replies: [{ body: ollama("c".repeat(80)) }] }),
  smoke("eighty-one", OLLAMA, { replies: [{ body: ollama("c".repeat(81)) }] }),
  smoke("odd-spaces", OLLAMA, { replies: [{ body: ollama("\u00a0\ufeffa\u2028b\u180ec\u0085d\u3000") }] }),
  smoke("empty-reply", OLLAMA, { replies: [{ body: ollama("") }] }),
  smoke("kimi-answers", { ...K, PROVIDER_CHAIN: "kimi" }, { replies: [{ body: openai("pong") }] }),
  smoke("openai-answers", { ...K }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong") }] }),
  smoke("openai-model", { ...K, OPENAI_MODEL: "gpt-4.1-mini" }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong") }] }),
  smoke("openai-no-usage", { ...K }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong", null) }] }),
  smoke("openai-part-usage", { ...K }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong", { total_tokens: 3 }) }] }),
  smoke("openai-refuses", { ...K }, { argv: ["--provider", "openai"], replies: [err(401, "Incorrect API key provided")] }),
  smoke("claude-answers", { ANTHROPIC_API_KEY: "a-test", PROVIDER_CHAIN: "claude" }, { replies: [{ body: claude("pong") }] }),
  smoke("claude-alias", { ANTHROPIC_API_KEY: "a-test" }, { argv: ["--provider", "anthropic"], replies: [{ body: claude("pong") }] }),
  smoke("claude-base-url", { ANTHROPIC_API_KEY: "a-test", ANTHROPIC_BASE_URL: "http://127.0.0.1:<SINK>/gate" }, { argv: ["--provider", "claude"], replies: [{ body: claude("pong") }] }),
  smoke("claude-refuses", { ANTHROPIC_API_KEY: "a-test", PROVIDER_CHAIN: "claude" }, { replies: [err(400, "bad request here")] }),
  smoke("claude-no-usage", { ANTHROPIC_API_KEY: "a-test", PROVIDER_CHAIN: "claude" }, { replies: [{ body: claude("pong", null) }] }),
  smoke("gemini-answers", { GEMINI_API_KEY: "g-test" }, { replies: [{ body: openai("pong") }] }),
  smoke("deepseek-answers", { DEEPSEEK_API_KEY: "ds-test" }, { replies: [{ body: openai("pong") }] }),
  smoke("opencode-answers", { OPENCODE_API_KEY: "oc-test", OPENCODE_DEFAULT_MODEL: "some-model" }, { replies: [{ body: openai("pong") }] }),
  smoke("fallback-answers", { ...K, PROVIDER_CHAIN: "kimi,openai" }, { replies: [err(401, "first says no"), { body: openai("pong") }] }),
  smoke("fallback-all-fail", { ...K, PROVIDER_CHAIN: "kimi,openai" }, { replies: [err(401, "first says no"), err(403, "second says no")] }),
  smoke("fallback-skip-then-fail", { ...K, PROVIDER_CHAIN: "deepseek,kimi,nothing" }, { replies: [err(400, "no")] }),
  smoke("all-skipped", { KIMI_API_KEY: "kimi-test-key", PROVIDER_CHAIN: "deepseek,nothing" }),
  smoke("claude-subscription-no-token", { ANTHROPIC_AUTH_MODE: "claude-subscription", PROVIDER_CHAIN: "claude,ollama", OLLAMA_BASE_URL: "http://127.0.0.1:<SINK>" }, { replies: [{ body: ollama("pong") }] }),
  smoke("claude-subscription", { ANTHROPIC_AUTH_MODE: "claude-subscription", ANTHROPIC_AUTH_TOKEN: "token-test", PROVIDER_CHAIN: "claude" }, { replies: [{ body: claude("pong") }] }),
  smoke("openai-subscription-no-file", { OPENAI_AUTH_MODE: "chatgpt-subscription" }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong") }] }),
  smoke("dotenv-gives-keys", {}, { files: { "home/.env": `KIMI_API_KEY=kimi-from-file\nPROVIDER_CHAIN=kimi\nSMOKE_LOG_LEVEL=error\n` }, replies: [{ body: openai("pong") }] }),
  smoke("dotenv-is-under", { PROVIDER_CHAIN: "ollama", OLLAMA_BASE_URL: "http://127.0.0.1:<SINK>" }, { files: { "home/.env": `PROVIDER_CHAIN=kimi\n` }, replies: [{ body: ollama("pong") }] }),
  smoke("dotenv-log-level", OLLAMA, { files: { "home/.env": `SMOKE_LOG_LEVEL=\n` }, replies: [{ body: ollama("pong") }] }),
  smoke("log-level-empty", { ...OLLAMA, SMOKE_LOG_LEVEL: "" }, { replies: [{ body: ollama("pong") }] }),
  smoke("log-level-empty-openai", { ...K, SMOKE_LOG_LEVEL: "" }, { argv: ["--provider", "openai"], replies: [{ body: openai("pong") }] }),
  smoke("log-level-empty-claude", { ANTHROPIC_API_KEY: "a-test", SMOKE_LOG_LEVEL: "" }, { argv: ["--provider", "claude"], replies: [{ body: claude("pong") }] }),
  smoke("log-level-unknown", { ...OLLAMA, SMOKE_LOG_LEVEL: "loud" }, { replies: [{ body: ollama("pong") }] }),
  smoke("log-level-debug", { ...OLLAMA, SMOKE_LOG_LEVEL: "debug" }, { replies: [{ body: ollama("pong") }] }),
  smoke("log-level-empty-no-auth-file", { OPENAI_AUTH_MODE: "chatgpt-subscription", SMOKE_LOG_LEVEL: "" }, { argv: ["--provider", "openai"] }),
  smoke("log-level-empty-build-fails", { ...K, SMOKE_LOG_LEVEL: "" }, { argv: ["--provider", "openai"], files: { "home/.env": "OPENAI_BASE_URL=x\n" }, replies: [{ body: openai("pong") }] }),
  smoke("claude-empty-usage", { ANTHROPIC_API_KEY: "a-test", PROVIDER_CHAIN: "claude" }, { replies: [{ body: claude("pong", {}) }] }),
  smoke("ollama-odd-counts", OLLAMA, { replies: [{ body: ollama("pong", { prompt_eval_count: "5", eval_count: null }) }] }),
  smoke("openai-null-content", { ...K }, { argv: ["--provider", "openai"], replies: [{ body: JSON.stringify({ choices: [{ message: { role: "assistant", content: null }, finish_reason: "stop" }] }) }] }),
  smoke("openai-no-choices", { ...K }, { argv: ["--provider", "openai"], replies: [{ body: "{}" }] }),
  smoke("log-file-is-folder", { ...OLLAMA, LOG_FILE: "<ROOT>/home" }, { replies: [{ body: ollama("pong") }] }),
  smoke("list-opens-no-log", { ...K }, { argv: ["--list"], look: LOG }),
  smoke("skipped-opens-no-log", { KIMI_API_KEY: "kimi-test-key", PROVIDER_CHAIN: "deepseek,nothing" }, { look: LOG }),
  smoke("call-opens-log", { ...K, PROVIDER_CHAIN: "kimi" }, { look: LOG, replies: [{ body: openai("pong") }] }),
  smoke("log-folder-made", { ...K, LOG_FILE: "logs/in/x.log" }, { argv: ["--list"], look: ["home/logs/in/x.log"] }),
  smoke("log-under-file", { ...OLLAMA, LOG_FILE: "<ROOT>/package.json/x.log" }, { replies: [{ body: ollama("pong") }] }),
  smoke("log-under-file-list", { ...OLLAMA, LOG_FILE: "<ROOT>/package.json/x.log" }, { argv: ["--list"] }),
  smoke("log-far-under-file-list", { ...OLLAMA, LOG_FILE: "<ROOT>/package.json/in/x.log" }, { argv: ["--list"] }),
  smoke("openai-subscription", SUBSCRIBED, { files: AUTH, replies: [PONGED] }),
  smoke("log-level-empty-subscription", { ...SUBSCRIBED, SMOKE_LOG_LEVEL: "" }, { files: AUTH, replies: [PONGED] }),
  smoke("log-level-empty-subscription-refused", { ...SUBSCRIBED, SMOKE_LOG_LEVEL: "" }, { files: AUTH, replies: [err(401, "expired")] }),
  smoke("log-level-empty-subscription-bad", { ...SUBSCRIBED, SMOKE_LOG_LEVEL: "" }, { files: AUTH, replies: [err(400, "bad request here")] }),
  smoke("log-level-empty-subscription-busy", { ...SUBSCRIBED, SMOKE_LOG_LEVEL: "" }, { files: AUTH, replies: [err(500, "oops")] }),
  smoke("log-level-empty-subscription-token", { OPENAI_AUTH_MODE: "chatgpt-subscription", OPENAI_SUBSCRIPTION_ACCESS_TOKEN: "token-test", OPENAI_SUBSCRIPTION_ACCOUNT_ID: "account-test", SMOKE_LOG_LEVEL: "" }, { argv: ["--provider", "openai"], replies: [err(401, "expired")] }),
  smoke("timeout", OLLAMA, { replies: [{ hang: true }] }),
];

const recorded = { rehearsal: await recordAll("ci/first-run-rehearsal.mjs", rehearsals), smoke: await recordAll("provider-smoke.mjs", smokes) };
// What the system words itself goes to a file of its own, which another system's recording is laid
// beside (`system.macos.json`).
const SYSTEMS = ["json-full-disk", "home-not-removed", "project-not-removed"];
const own = recorded.rehearsal.filter((c) => SYSTEMS.includes(c.name));
recorded.rehearsal = recorded.rehearsal.filter((c) => !SYSTEMS.includes(c.name));
writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
const system = { cases: own.map((c) => ({ name: c.name, op: "rehearsal", in: null, ok: c })) };
writeFileSync(path.join(path.dirname(out), "system.json"), `${JSON.stringify(system, null, 1)}\n`);

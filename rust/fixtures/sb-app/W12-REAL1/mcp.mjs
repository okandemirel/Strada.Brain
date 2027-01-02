// The original and the port with the real Strada.MCP loaded: the tools offered to the model, and
// what a scripted model gets back from calls that need no Unity editor, one `batch_execute` of
// them among them. The provider is a local sink; nothing asks a network.
//
//   node mcp.mjs <Strada.MCP checkout with `npm ci` run> <strada binary> [<result.json>]
//
// Exits 1 with the differences on stderr.
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";

const [checkout, named, out] = process.argv.slice(2);
const binary = resolve(named);
const mcp = realpathSync(checkout);
const repository = realpathSync(join(import.meta.dirname, "..", "..", "..", ".."));
const base = realpathSync(mkdtempSync(join(tmpdir(), "w12m-")));
const home = join(base, "x");
const project = join(home, "InventedGame");

/**
 * A plan first (no write runs while the agent plans), then these, one a turn. Every one of them
 * answers without a Unity editor; the tools Brain has no tool of the same name for are Strada.MCP's.
 */
const source = "namespace Invented { public class Bell { public void Ring() { } } }";
const calls = [
  // The plan, said with a read: what follows runs in the executing phase.
  ["file_read", { path: "Assets/Lantern.cs" }],
  [
    "batch_execute",
    {
      operations: [
        { tool: "file_read", input: { path: "Assets/Lantern.cs" } },
        { tool: "project_health", input: {} },
        { tool: "csharp_parse", input: { filePath: "Assets/Lantern.cs" } },
        { tool: "script_validate", input: { code: source, mode: "strict" } },
        { tool: "csharp_symbol_search", input: { query: "Lantern" } },
        { tool: "dependency_graph", input: {} },
        { tool: "rag_status", input: {} },
        { tool: "file_read", input: { path: "Assets/Missing.cs" } },
        { tool: "code_quality", input: { path: "Assets/Lantern.cs" } },
      ],
      stopOnError: false,
    },
  ],
  ["csharp_symbol_references", { symbolName: "Rings" }],
  ["batch_execute", { operations: [{ tool: "csharp_parse", input: { code: "class" } }, { tool: "file_read", input: { path: "Assets/Missing.cs" } }, { tool: "project_health", input: {} }] }],
  // Refused before anything runs.
  ["batch_execute", { operations: [{ tool: "no_such_tool", input: {} }] }],
  ["batch_execute", { operations: [] }],
];

let seen;
const sink = createServer((request, response) => {
  let body = "";
  request.setEncoding("utf8");
  request.on("data", (chunk) => (body += chunk));
  request.on("end", () => {
    const answer = (message) => {
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify({ model: "invented-model", message, done: true, prompt_eval_count: 1, eval_count: 1 }));
    };
    if (!request.url.includes("/api/chat")) {
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify({ models: [{ name: "invented-model" }] }));
      return;
    }
    const asked = JSON.parse(body);
    const results = asked.messages.filter((m) => m.role === "tool");
    const mine = asked.messages.some((m) => m.role === "user" && String(m.content).includes("ring the lantern"));
    if (!mine || !asked.tools) return answer({ role: "assistant", content: "ok" });
    seen.tools ??= asked.tools;
    seen.results = results.map((m) => m.content);
    const next = calls[results.length];
    if (next === undefined) {
      seen.done = true;
      return answer({ role: "assistant", content: "The lantern rang." });
    }
    return answer({ role: "assistant", content: results.length === 0 ? "Plan: 1. look at the lantern 2. report it" : "", tool_calls: [{ function: { name: next[0], arguments: next[1] } }] });
  });
});
await new Promise((done) => sink.listen(0, "127.0.0.1", done));

function world() {
  rmSync(home, { recursive: true, force: true });
  for (const dir of ["InventedGame/Assets", "InventedGame/ProjectSettings", "InventedGame/Packages", "fakes", "cwd"]) mkdirSync(join(home, dir), { recursive: true });
  writeFileSync(join(project, "ProjectSettings", "ProjectVersion.txt"), "m_EditorVersion: 6000.0.1f1\n");
  writeFileSync(join(project, "Packages", "manifest.json"), '{"dependencies":{}}\n');
  writeFileSync(join(project, "Assets", "Lantern.cs"), "namespace Invented\n{\n    public class Lantern\n    {\n        public int Rings;\n        public void Ring() { Rings++; }\n    }\n}\n");
  const fake = (name, body) => {
    writeFileSync(join(home, "fakes", name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(home, "fakes", name), 0o755);
  };
  for (const name of ["claude", "codex", "gh", "dotnet"]) fake(name, "exit 1");
  fake("npm", '[ "$1" = --version ] && echo 11.0.0\nexit 0');
  fake("git", 'for w; do case "$w" in clone|fetch|pull|push|ls-remote|stash|reset|merge) echo "refused: git $w" >&2; exit 1;; esac; done\nPATH="${PATH#*:}" exec git "$@"');
}

const plain = (text) => text.replace(/\x1b\[[0-9;]*m/g, "").replaceAll(home, "<run>").replaceAll(mcp, "<mcp>");

async function run(engine) {
  world();
  seen = { tools: undefined, results: [], done: false };
  const env = {
    PATH: `${join(home, "fakes")}${delimiter}${process.env.PATH}`,
    HOME: home,
    TMPDIR: base,
    LANG: "en_US.UTF-8",
    TZ: "UTC",
    UNITY_PROJECT_PATH: project,
    STRADA_MCP_PATH: mcp,
    UNITY_BRIDGE_PORT: "47999",
    PROVIDER_CHAIN: "ollama",
    OLLAMA_BASE_URL: `http://127.0.0.1:${sink.address().port}`,
    OLLAMA_MODEL: "invented-model",
    EMBEDDING_PROVIDER: "ollama",
    RAG_ENABLED: "false",
    DASHBOARD_ENABLED: "false",
    STRADA_VAULT_SELF_ENABLED: "false",
    AUTONOMOUS_DEFAULT_ENABLED: "true",
    LOG_LEVEL: "debug",
    LOG_FILE: join(home, "strada.log"),
    MEMORY_DB_PATH: join(home, "memory"),
    ...(engine === "port" ? { STRADA_ENGINE: "rust" } : {}),
  };
  const [program, argv] =
    engine === "port"
      ? [binary, ["start", "--channel", "cli"]]
      : [process.execPath, ["--import", join(repository, "node_modules", "tsx", "dist", "loader.mjs"), join(repository, "src", "index.ts"), "start", "--channel", "cli"]];
  const child = spawn(program, argv, { cwd: join(home, "cwd"), env, stdio: ["pipe", "pipe", "pipe"] });
  let printed = "";
  child.stdout.on("data", (chunk) => (printed += chunk));
  child.stderr.on("data", (chunk) => (printed += chunk));
  const ended = new Promise((done) => child.on("exit", done));
  const limit = Date.now() + 150_000;
  const until = async (done, what) => {
    while (!done()) {
      if (Date.now() > limit || child.exitCode !== null) {
        child.kill("SIGKILL");
        throw new Error(`${engine}: ${what}\n${plain(printed).slice(-6000)}`);
      }
      await new Promise((tick) => setTimeout(tick, 100));
    }
  };
  // The boot's last words before it listens.
  await until(() => /Strada Brain is running|FrameworkPromptGenerator wired|Framework knowledge sync failed/.test(printed), "did not start");
  child.stdin.write("ring the lantern\n");
  await until(() => seen.done, "the scripted calls did not end");
  child.kill("SIGINT");
  const killer = setTimeout(() => child.kill("SIGKILL"), 60_000);
  await ended;
  clearTimeout(killer);
  const loaded = plain(printed)
    .split("\n")
    .filter((line) => /Loaded Strada\.MCP tools|Strada\.MCP (tool|bridge|server)/i.test(line))
    .map((line) => line.replace(/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d /, ""));
  return {
    loaded,
    // Offered in registry order: kept as offered.
    tools: seen.tools.map((t) => t.function),
    results: seen.results.map((text) => plain(text).replace(/"(durationMs|totalDurationMs)":\s*\d+/g, '"$1":<ms>')
        // The recovery note repeats the result cut at a fixed length, which the digits of a
        // duration move: its cut line goes.
        .replace(/(\[ERROR RECOVERY: \w+\]\n\{[^]*)\n[^\n]*\nFix: /, "$1\nFix: ")),
  };
}

let failed = 0;
try {
  const original = await run("original");
  const port = await run("port");
  for (const part of Object.keys(original)) {
    const [a, b] = [original[part], port[part]];
    for (let i = 0; i < Math.max(a.length, b.length); i++) {
      const [x, y] = [JSON.stringify(a[i]) ?? "", JSON.stringify(b[i]) ?? ""];
      if (x === y) continue;
      failed = 1;
      let at = 0;
      while (x[at] === y[at]) at += 1;
      process.stderr.write(`DIFF ${part}[${i}]\n  original: ${x.slice(Math.max(0, at - 200), at + 300)}\n  port:     ${y.slice(Math.max(0, at - 200), at + 300)}\n`);
    }
  }
  if (out) {
    const version = JSON.parse(readFileSync(join(mcp, "package.json"), "utf8")).version;
    const commit = spawnSync("git", ["-C", mcp, "rev-parse", "HEAD"], { encoding: "utf8" }).stdout.trim();
    writeFileSync(out, `${JSON.stringify({ commit, version, loaded: original.loaded, tools: original.tools.map((t) => t.name), results: original.results }, null, 1)}\n`);
  }
} finally {
  sink.close();
  rmSync(base, { recursive: true, force: true, maxRetries: 3 });
}
process.exit(failed);

// A stand-in for the program's CLI and daemon: it asks the provider over `fetch` and leaves what
// the smoke reads. FAKE_AGENT names one thing it does wrong.
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import readline from "node:readline";
import Database from "better-sqlite3";

const mode = process.env.FAKE_AGENT ?? "";
const env = process.env;
const memory = env.MEMORY_DB_PATH;
const project = env.UNITY_PROJECT_PATH;
const daemon = process.argv.includes("--daemon");
const HEADER = "[Turn context from Strada Brain, rebuilt for this call: the current phase, plan, role and run state. It is not a message from the user.]";
const PAOR = "Run the PAOR recovery smoke: let the initial approach fail, then replan and create Assets/paor-proof.txt with exact content 'paor ok'.";

const say = (text) => process.stdout.write(`${text}\n`);
const prompt = () => process.stdout.write("you> ");
if (mode === "exits-at-start") { say("agent: cannot start"); process.exit(7); }

function db(...parts) {
  const file = path.join(memory, ...parts);
  mkdirSync(path.dirname(file), { recursive: true });
  return new Database(file);
}

function profile() {
  const d = db("agentdb", "memory.db");
  d.exec("CREATE TABLE IF NOT EXISTS user_profiles (chat_id TEXT PRIMARY KEY, display_name TEXT, preferences TEXT)");
  d.prepare("INSERT OR IGNORE INTO user_profiles (chat_id) VALUES ('cli-user')").run();
  return d;
}

async function ask(messages, stream = false) {
  const urls = env.PROVIDER_CHAIN.includes("qwen")
    ? ["https://api.kimi.com/coding/v1/chat/completions", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1/chat/completions"]
    : ["https://api.kimi.com/coding/v1/chat/completions"];
  for (const url of urls) {
    const res = await fetch(url, { method: "POST", body: JSON.stringify({ model: "kimi-for-coding", messages, stream }) });
    if (!res.ok) continue;
    if (!stream) return (await res.json()).choices[0].message;
    const message = { content: "", tool_calls: [] };
    for (const line of (await res.text()).split("\n")) {
      if (!line.startsWith("data: {")) continue;
      const delta = JSON.parse(line.slice(6)).choices[0]?.delta;
      message.content += delta?.content ?? "";
      for (const call of delta?.tool_calls ?? []) message.tool_calls.push(call);
    }
    return message;
  }
  return { content: "could not connect to the AI provider" };
}

function metric(description, status, iterations, calls) {
  const d = db("learning.db");
  d.exec("CREATE TABLE IF NOT EXISTS task_metrics (session_id TEXT, task_type TEXT, task_description TEXT, completion_status TEXT, paor_iterations INTEGER, tool_call_count INTEGER, completed_at INTEGER)");
  d.exec("CREATE TABLE IF NOT EXISTS observations (session_id TEXT, tool_name TEXT)");
  d.prepare("INSERT INTO task_metrics VALUES ('cli-local', 'background', ?, ?, ?, ?, ?)").run(description, status, iterations, calls, Date.now());
  d.close();
}

/** Runs one task to its final words, doing the tool calls the model asks for. */
async function task(user, system) {
  const messages = [{ role: "system", content: system }, { role: "user", content: user }];
  for (let turn = 0; turn < 14; turn += 1) {
    const message = await ask(messages, turn % 2 === 1);
    const calls = message.tool_calls ?? [];
    if (calls.length === 0) {
      const text = message.content ?? "";
      if (/## plan phase/i.test(messages.at(-1).content) ) { messages.at(-1).content = user.split(`\n${HEADER}`)[0]; continue; }
      if (text.includes("**REPLAN**")) { messages.push({ role: "assistant", content: text }, { role: "user", content: `${HEADER}\n## Replanning Phase` }); continue; }
      if (text.includes("Stop retrying")) { messages.push({ role: "assistant", content: text }, { role: "user", content: "Please create a new plan." }); continue; }
      if (text.includes("What should I do next?")) {
        if (mode === "hands-back") return text;
        messages.push({ role: "assistant", content: text }, { role: "user", content: "[AUTONOMY REQUIRED] go on" });
        continue;
      }
      return text;
    }
    messages.push({ role: "assistant", content: message.content, tool_calls: calls });
    for (const call of calls) {
      const input = JSON.parse(call.function.arguments);
      messages.push({ role: "tool", content: await tool(call.function.name, input) });
    }
    if (messages.filter((m) => m.role === "tool" && m.content.startsWith("Error")).length === 2 && !messages.some((m) => m.content?.includes?.("## Reflection Phase"))) {
      messages.push({ role: "user", content: `${HEADER}\n## Reflection Phase` });
    }
  }
  return "gave up";
}

async function tool(name, input) {
  if (name === "list_directory") {
    if (mode !== "no-observation" && env.STRADA_FAKE_DELEGATED === "1") {
      metric("delegated", "success", 1, 1);
      const d = db("learning.db");
      d.prepare("INSERT INTO observations VALUES ('delegation-1', 'list_directory')").run();
      d.close();
    }
    return "Contents of 'Assets/Resources/Levels' (1 items):\n  [FILE] Level_031.asset";
  }
  if (name === "file_read") {
    if (input.path.includes("missing")) return "Error: file not found: Assets/missing-proof.txt";
    return `File: ${input.path}\n_theme: Castle`;
  }
  if (name === "file_write") {
    const content = mode === "wrong-proof" && input.path.includes("paor") ? "paor no\n" : input.content;
    const skip = mode === "no-autonomy-file" && input.path.includes("autonomy");
    if (!skip) { mkdirSync(path.join(project, "Assets"), { recursive: true }); writeFileSync(path.join(project, input.path), content); }
    return `File written: ${input.path} (2 lines)`;
  }
  if (name === "shell_exec") return `$ ${input.command}\nExit code: 0\n${mode === "unchecked-proof" ? "" : "paor proof verified"}`;
  if (name === "delegate_analysis") {
    env.STRADA_FAKE_DELEGATED = "1";
    const answer = await task(`Task: ${input.task}`, "You are a sub-agent.");
    env.STRADA_FAKE_DELEGATED = "";
    const d = db("daemon.db");
    d.exec("CREATE TABLE IF NOT EXISTS delegation_log (status TEXT)");
    d.prepare("INSERT INTO delegation_log VALUES ('completed')").run();
    if (mode === "gone-after-delegation") process.exit(0);
    d.close();
    return answer;
  }
  return "Error: unknown tool";
}

function register() {
  const d = db("daemon.db");
  d.exec(`CREATE TABLE IF NOT EXISTS agents (id ${mode === "numbered-agent" ? "INTEGER" : "TEXT"}, key TEXT, status TEXT, memory_entry_count INTEGER)`);
  d.exec("CREATE TABLE IF NOT EXISTS delegation_log (status TEXT)");
  if (mode !== "no-agent") {
    d.prepare("INSERT INTO agents VALUES (?, 'cli:cli-local', ?, 0)").run(mode === "numbered-agent" ? 17 : "agent-1", mode === "idle-agent" ? "stopped" : "active");
    db("agents", "agent-1", "memory.db").close();
  }
  d.close();
  metric("start", "success", 0, 0);
}

let burst = [];
let timer;
let queue = Promise.resolve();

async function handle(line) {
  const system = ["You are Strada."];
  const d = profile();
  const row = d.prepare("SELECT display_name, preferences FROM user_profiles WHERE chat_id = 'cli-user'").get();
  if (row.display_name) system.push(`Name: ${row.display_name}`);
  const preferences = JSON.parse(row.preferences ?? "{}") ?? {};
  if (preferences.assistantName) system.push(`Assistant Identity: When referring to yourself, use the name "${preferences.assistantName}".`);
  if (preferences.responseFormatInstruction) system.push(`Response Format Instruction: ${preferences.responseFormatInstruction}`);
  if (line.startsWith("My name is ") && mode !== "forgets-name") d.prepare("UPDATE user_profiles SET display_name = ? WHERE chat_id = 'cli-user'").run(line.slice(11));
  if (line.startsWith("Adın Atlas")) {
    d.prepare("UPDATE user_profiles SET preferences = ? WHERE chat_id = 'cli-user'").run(mode === "null-preferences" ? "null" : JSON.stringify({
      assistantName: "Atlas", ultrathinkMode: mode !== "no-ultrathink",
      responseFormatInstruction: mode === "listed-format" ? ["önce kısa başlık, sonra 3 madde"] : "önce kısa başlık, sonra 3 madde",
    }));
  }
  d.close();
  if (line === "quit") process.exit(0);
  if (line === "/model kimi") return say("Strada will bias routing toward `kimi` for this chat.");
  if (line === "/routing info") return say("*Recent Routing Decisions*\n*Recent Runtime Execution*");
  if (line === "/autonomous on 1") return say("Autonomous mode enabled for 1 hours.");
  // The CLI echoes the prompt.
  say(`Current focus: ${line.slice(0, 40)}`);
  const phase = /create Assets\/autonomy-proof|release-risk analysis/.test(line) ? `\n${HEADER}\n## Plan Phase` : "";
  const messages = `${line}${phase}`;
  let answer = await task(messages, system.join("\n"));
  if (line.startsWith("Reply with only")) answer = mode === "leaks-extra" ? answer : answer.split("\n")[0];
  say(answer);
  if (daemon) {
    const paor = line === PAOR;
    metric(paor ? `${line} (scope)` : line, mode === "failed-metric" ? "failed" : "success", paor && mode !== "one-iteration" ? 2 : 1, paor ? 3 : 1);
  }
}

if (daemon) register();
const lines = readline.createInterface({ input: process.stdin });
lines.on("line", (line) => {
  if (line.startsWith("Rapid message smoke") && mode !== "splits-burst") {
    burst.push(line);
    clearTimeout(timer);
    timer = setTimeout(() => { const all = burst.join("\n"); burst = []; queue = queue.then(() => handle(all)).then(prompt); }, 300);
    return;
  }
  queue = queue.then(() => handle(line)).then(prompt);
});
prompt();

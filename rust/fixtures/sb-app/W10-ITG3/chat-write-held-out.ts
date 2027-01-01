// The checker's inputs for the chat confirmation: sessions of tool calls through the original's
// orchestrator, and requests over the whole route (router, task manager, background executor),
// other than the ones src/tasks/chat-write-confirmation.test.ts makes. The provider, the
// channel and the tools are stand-ins, as there.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W10-ITG3/chat-write-held-out.ts rust/fixtures/sb-app/W10-ITG3/chat-write-held-out.json
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const { Orchestrator } = await import("../../../../src/agents/orchestrator.js");
const { noteWaitingPerson } = await import("../../../../src/agents/orchestrator-write-gate.js");
const { BackgroundExecutor } = await import("../../../../src/tasks/background-executor.js");
const { MessageRouter } = await import("../../../../src/tasks/message-router.js");
const { TaskManager } = await import("../../../../src/tasks/task-manager.js");
const { TaskStorage } = await import("../../../../src/tasks/task-storage.js");
const { runAutonomousCommand } = await import("../../../../src/tasks/autonomous-command.js");
const { createLogger } = await import("../../../../src/utils/logger.js");
createLogger("error", join(tmpdir(), "itg3-chat.log"));

const rec = recorder("sb-app/W10-ITG3");
const CHAT = "group-7";
const SENDER = "sender-1";
type Any = any;

function git(cwd: string, ...args: string[]): void {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));
  execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", ...args], { cwd, env, stdio: "ignore" });
}
function put(root: string, path: string, content = "before\n"): void {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), content);
}
const reply = (text: string, toolCalls: Any[] = []) => ({
  text, toolCalls, stopReason: toolCalls.length > 0 ? "tool_use" : "end_turn",
  usage: { inputTokens: 10, outputTokens: 10, totalTokens: 20 },
});

function world(input: Any, reviewing: boolean) {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "itg3-chat-")));
  for (const path of ["notes/a.txt", "notes/b.txt"]) put(dir, path);
  if (input.committed) {
    git(dir, "init", "-q");
    writeFileSync(join(dir, ".gitignore"), "tasks.db*\nprofiles.db*\nmemory/\n.strada*\n");
    for (const path of input.committed) put(dir, path);
    git(dir, "add", ".gitignore", ...input.committed);
    git(dir, "commit", "-qm", "seed");
  }
  const asked: Any[] = [];
  const answers: string[] = [...(input.answers ?? [])];
  const channel = {
    name: "mock", connect: async () => {}, disconnect: async () => {}, onMessage: () => {}, isHealthy: () => true,
    sendText: async () => {}, sendMarkdown: async () => {},
    requestConfirmation: async (r: Any) => {
      asked.push({ chatId: r.chatId, userId: r.userId ?? null, question: r.question, details: r.details ?? null, options: r.options });
      return answers.shift() ?? "Yes";
    },
  };
  let ran = 0;
  const tool = (name: string) => ({
    name, description: name, inputSchema: { type: "object" as const, properties: {} }, metadata: { isReadOnly: false },
    // `file_write` really writes; the others only count.
    execute: async (given: Any, context: Any) => {
      ran += 1;
      if (name === "file_write" && typeof given.path === "string" && !given.path.startsWith("..")) put(context.projectPath, given.path, String(given.content));
      return { content: `${name} ran` };
    },
  });
  let turn = 0;
  let chats = 0;
  const provider = {
    name: "mock",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat: async () => {
      chats += 1;
      if (reviewing) return reply('{"decision":"approve","reason":"ok"}');
      turn += 1;
      if (turn === 1) return reply("Plan: change the notes.");
      if (turn === 2) return reply("", input.calls);
      return reply("Done.");
    },
  };
  const names: string[] = input.tools ?? ["file_delete"];
  const orch: Any = new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "mock-model", isDefault: true }),
      shutdown: () => {},
    } as never,
    tools: names.map(tool) as never, channel: channel as never, projectPath: dir, readOnly: false,
    requireConfirmation: true, memoryDbPath: join(dir, "memory"),
  } as never);
  const storage: Any = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const executor: Any = new BackgroundExecutor({ orchestrator: orch });
  const tasks: Any = new TaskManager(storage, executor);
  executor.setTaskManager(tasks);
  const close = async () => {
    await executor.shutdown();
    storage.close();
    rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  };
  const masked = (value: unknown, ids: Map<string, string>): Any => {
    let text = JSON.stringify(value ?? null).split(dir).join("<project>");
    for (const [alias, id] of ids) text = text.split(id).join(`<${alias}>`);
    return JSON.parse(text);
  };
  return { dir, orch, storage, tasks, channel, asked, answers, masked, close, ran: () => ran, chats: () => chats, reset: () => { turn = 0; } };
}

const TABLES = ["chat_task", "chat_lineage", "chat_trust", "chat_task_use", "chat_trust_path"];

/** One gate after another in one project, each step's outcome in order. */
async function session(name: string, input: Any) {
  const names = new Set<string>(["file_delete", "file_write"]);
  for (const s of input.steps) if (s.call) names.add(s.call);
  for (const n of input.holds ?? []) names.add(n);
  input = { ...input, tools: [...names] };
  await rec.caseAsync(name, "session", input, async () => {
    const w = world(input, true);
    const ids = new Map<string, string>();
    const out: Any[] = [];
    let next = 0;
    for (const step of input.steps) {
      if (step.task) {
        const id = `task_gate_${++next}_`;
        ids.set(step.task, id);
        w.storage.save({
          id, chatId: CHAT, channelType: "telegram", userId: step.user ?? SENDER, title: "gate", prompt: "gate",
          status: "executing", progress: [], createdAt: Date.now(), updatedAt: Date.now(),
        });
        noteWaitingPerson({ id }, { userId: step.user ?? SENDER });
      } else if (step.put) {
        for (const path of step.put) put(w.dir, path, step.content ?? "before\n");
      } else if (step.end) {
        const id = ids.get(step.end)!;
        w.tasks[step.how](id, "The words.");
        const row = w.tasks.getStatus(id);
        out.push({ status: row.status, result: row.result ?? null, error: row.error ?? null });
      } else if (step.trust) {
        const said: string[] = [];
        await runAutonomousCommand({
          channel: { sendText: async (_: string, text: string) => { said.push(text); } } as never, dmPolicy: undefined,
          userProfileStore: undefined, identityKey: "key", defaultEnabled: false, defaultHours: 24, heartbeatLoop: undefined,
        }, CHAT, step.trust, step.user ?? SENDER);
        out.push(said);
      } else {
        const [alias, node] = step.run.split(":");
        const runId = node ? `${ids.get(alias)}:${node}` : ids.get(alias)!;
        const [asked, ran] = [w.asked.length, w.ran()];
        w.answers.splice(0, w.answers.length, ...(step.answer === undefined ? [] : [step.answer]));
        const [result] = await w.orch.withTaskExecutionContext({ chatId: CHAT, taskRunId: runId, identityKey: SENDER }, () =>
          w.orch.executeToolCalls(CHAT, [{ id: "tc", name: step.call, input: step.input }], { mode: node ? "delegated" : "background" }));
        out.push({ told: result.content, isError: result.isError === true, ran: w.ran() - ran, asked: w.asked.slice(asked) });
      }
    }
    const store = Object.fromEntries(TABLES.map((t) => [t, w.storage.db.prepare(`SELECT * FROM ${t} ORDER BY rowid`).all()]));
    const done = w.masked({ out, store }, ids);
    await w.close();
    return done;
  });
}

/** One message over the whole route, then as many retries as asked for. */
async function route(name: string, input: Any) {
  await rec.caseAsync(name, "route", input, async () => {
    const w = world(input, false);
    const router: Any = new MessageRouter(w.tasks, { handle: async () => {} } as never, w.channel as never, [], { burstWindowMs: 0, maxBurstMessages: 1 });
    const settled = async (id: string) => {
      while (!["completed", "failed", "blocked", "cancelled"].includes(w.tasks.getStatus(id).status) || w.orch.activeRunScopes.size > 0) {
        await new Promise((r) => setTimeout(r, 5));
      }
    };
    await router.route({ channelType: "telegram", chatId: CHAT, userId: SENDER, text: input.text, timestamp: new Date() });
    while (w.tasks.listTasks(CHAT).length === 0) await new Promise((r) => setTimeout(r, 5));
    const ids = new Map<string, string>();
    const out: Any[] = [];
    let id = w.tasks.listTasks(CHAT)[0].id;
    for (let i = 0; ; i++) {
      ids.set(`t${i}`, id);
      await settled(id);
      const row = w.tasks.getStatus(id);
      out.push({ status: row.status, result: row.result ?? null, error: row.error ?? null, ran: w.ran(), chats: w.chats(), asked: w.asked.splice(0) });
      if (i >= input.retries) break;
      w.reset();
      id = w.tasks.retryTask(id).id;
    }
    router.dispose();
    const done = w.masked(out, ids);
    await w.close();
    return done;
  });
}

// ─── sessions ────────────────────────────────────────────────────────────────

const call = (run: string, tool: string, input: Any, answer?: string) => ({ run, call: tool, input, ...(answer === undefined ? {} : { answer }) });
/** Each call in a task of its own, the answer given if it is asked. */
const apart = (calls: Array<[string, Any, string?]>) =>
  calls.flatMap(([tool, input, answer], i) => [{ task: `t${i}` }, call(`t${i}`, tool, input, answer)]);
const names = (n: number, dir: string) => Array.from({ length: n }, (_, i) => `${dir}/f${i}.txt`);
const committed = ["notes/a.txt", "notes/b.txt", "maps/one.txt", "maps/one.txt.meta", "maps/two.txt"];

await session("what is asked, tool by tool", {
  committed,
  steps: [
    { put: ["loose/x.txt", "maps/two.txt.meta", "loose/dir/y.txt"] },
    ...apart([
      ["file_delete", { path: "maps/one.txt" }],
      ["file_delete", { path: "maps/two.txt" }, "No"],
      ["file_delete", { path: "loose/dir" }, "No"],
      ["file_delete", { path: "gone.txt" }],
      ["file_delete", { path: "" }],
      ["file_delete", {}],
      ["file_edit", { path: "loose/x.txt", old_string: "b", new_string: "c" }, "No"],
      ["file_edit", { path: "../elsewhere.txt" }, "No"],
      ["file_rename", { old_path: "maps/one.txt", new_path: "maps/two.txt" }],
      ["file_rename", { old_path: "loose/x.txt", new_path: "../x.txt" }, "No"],
      ["file_delete_directory", { path: "loose/dir" }, "Yes"],
      ["git_stash", { action: "pop" }],
      ["git_stash", { action: "clear" }, "No"],
      ["git_stash", {}],
      ["git_branch", { action: "delete", name: "old" }, "No"],
      ["git_branch", { action: "checkout", name: "old" }],
      ["git_reset", { mode: "soft" }, "Yes"],
      ["git_push", { remote: "upstream", branch: "tides", set_upstream: true }, "No"],
      ["git_push", { branch: "" }, "No"],
      ["git_commit", { message: "tides" }],
      ["shell_exec", { command: "git status && git reset --hard HEAD~1" }, "No"],
      ["shell_exec", { command: "gh release create v1" }, "No"],
      ["shell_exec", { command: "npm publish" }, "No"],
      ["shell_exec", { command: "ls maps" }],
      ["browser_automation", { action: "click", selector: "#go" }, "No"],
      ["browser_automation", { action: "screenshot" }],
      ["unity_delete_asset", { assetPath: "loose/x.txt" }, "No"],
      ["unity_create_scene", { name: "Harbour" }],
      ["unity_set_parent", { target: "/Canvas/Lamp" }],
      ["unity_set_parent", { target: "loose/x.txt" }, "No"],
      ["asset_deploy", { path: "maps/one.txt" }, "No"],
      ["tide_writer", { note: "x" }, "No"],
      ["tide_remove", { file_path: "maps/one.txt" }],
      ["create_skill", { name: "tide" }],
      ["rag_index", { path: "loose" }],
    ]),
  ],
});

await session("what counts as an answer", {
  steps: apart([" yes ", "E", "EVET", "yes!", "Timeout", "timeout", "", "no", " Y\n", "ok", "hayır"].map((a) => ["git_push", {}, a])),
});

await session("what the model is told after no yes", {
  steps: [
    { put: ["loose/x.txt", "loose/y.txt"] },
    { task: "refused" }, call("refused", "git_push", {}, "No"), call("refused", "file_delete", { path: "loose/x.txt" }),
    call("refused:n2", "file_delete", { path: "loose/y.txt" }), call("refused", "file_write", { path: "fresh/one.txt", content: "1" }),
    { task: "silent" }, call("silent", "git_push", {}, "timeout"), call("silent", "file_delete", { path: "loose/x.txt" }), call("silent:n1", "git_push", {}),
    { task: "third" }, call("third:n9", "file_delete", { path: "loose/x.txt" }, "Yes"), call("third", "git_push", {}, "No"), call("third", "file_delete", { path: "loose/y.txt" }),
  ],
});

const op = (tool: string, input: Any) => ({ tool, input });
await session("batches and their words", {
  committed,
  holds: ["file_edit", "file_rename", "git_commit", "shell_exec", "git_push"],
  steps: [
    { put: names(12, "loose") },
    ...apart([
      ["batch_execute", { operations: names(12, "loose").map((path) => op("file_delete", { path })) }, "No"],
      ["batch_execute", { operations: [op("file_rename", { old_path: "loose/f0.txt", new_path: "loose/z.txt" }), op("git_commit", { message: "tides\nand   buoys" })] }, "No"],
      ["batch_execute", { operations: [op("shell_exec", { command: `git push origin ${"x".repeat(84)}😀 and more` })] }, "No"],
      ["batch_execute", { operations: [op("git_push", {}), op("file_write", { path: "maps/one.txt", content: "new\n" })] }, "Yes"],
      ["batch_execute", { operations: [] }],
      ["batch_execute", { operations: [7, null] }, "No"],
      ["batch_execute", {}, "No"],
      ["shell_exec", { command: `git push origin ${"y".repeat(84)}😀 and more` }, "No"],
    ]),
  ],
});

const many = names(60, "kept");
await session("a large change and its windows", {
  committed: many,
  steps: [
    { task: "t" },
    call("t", "batch_execute", { operations: many.slice(0, 14).map((path) => op("file_delete", { path })) }),
    call("t", "file_delete", { path: many[14] }),
    call("t", "file_delete", { path: many[14] }),
    call("t", "batch_execute", { operations: many.slice(15, 46).map((path) => op("file_delete", { path })) }, "Yes"),
    call("t", "batch_execute", { operations: many.slice(46, 60).map((path) => op("file_delete", { path })) }),
    call("t", "file_write", { path: "kept/new.txt", content: "n" }),
    { end: "t", how: "complete" },
    { trust: ["trust"] },
  ],
});

const overwrite = (run: string, path: string, answer?: string) => call(run, "file_write", { path, content: `by ${run}` }, answer);
await session("overwrites earn their own trust", {
  steps: [
    { put: [...names(9, "log"), ...names(4, "bin")] },
    { task: "one" }, ...[0, 1, 2].map((i) => overwrite("one", `log/f${i}.txt`)), { end: "one", how: "complete" },
    { trust: ["trust"] },
    { put: names(9, "log") },
    { task: "two" }, ...[0, 1, 2, 3, 4, 5].map((i) => overwrite("two", `log/f${i}.txt`)), call("two", "file_delete", { path: "bin/f0.txt" }, "Yes"),
    { end: "two", how: "complete" },
    { trust: ["trust"] },
    { trust: ["trust"], user: "sender-2" },
    { put: names(9, "log") },
    { task: "other", user: "sender-2" }, overwrite("other", "log/f0.txt", "No"), { end: "other", how: "complete" },
    { task: "three" }, overwrite("three", "log/f1.txt"), { end: "three", how: "fail" },
    { trust: ["trust"] },
    { trust: ["trust", "reset"] },
    { trust: ["trust", "nonsense"] },
    { task: "four" }, overwrite("four", "log/f2.txt"), { end: "four", how: "block" },
  ],
});

// ─── the whole route ─────────────────────────────────────────────────────────

const use = (id: string, name: string, input: Any) => ({ id, name, input });
await route("a write of its own and a push refused", {
  text: "keep the tide table", retries: 1, answers: ["No"], tools: ["file_write", "git_push"],
  calls: [use("w", "file_write", { path: "tides/new.txt", content: "low\n" }), use("p", "git_push", {})],
});
await route("two unkept notes, yes then no", {
  text: "keep the tide table", retries: 1, answers: ["evet", "no"], tools: ["file_delete", "file_write"],
  calls: [use("a", "file_delete", { path: "notes/a.txt" }), use("b", "file_write", { path: "notes/b.txt", content: "x" })],
});
await route("a rename nobody answers", {
  text: "move the note", retries: 0, answers: ["timeout"], tools: ["file_rename"],
  calls: [use("r", "file_rename", { old_path: "notes/a.txt", new_path: "notes/c.txt" })],
});
await route("only committed files", {
  text: "tidy the maps", retries: 0, committed, answers: [], tools: ["file_delete", "file_write"],
  calls: [use("a", "file_delete", { path: "maps/one.txt" }), use("b", "file_write", { path: "maps/two.txt", content: "x" })],
});
rec.write();
process.exit(0);

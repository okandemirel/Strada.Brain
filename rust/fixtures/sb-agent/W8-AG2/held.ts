// A second set of recordings, chosen apart from turn.ts: the calls of one model turn driven
// straight through the gates, and whole turns around refusals, queues, prompts and cuts.
// A `tick` is a count of microtasks: it says how many awaits lie between two points.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { CompositeTool } from "../../../../src/learning/chains/composite-tool.js";
import { computeCompositeMetadata } from "../../../../src/learning/chains/chain-types.js";
import { createInitialState } from "../../../../src/agents/agent-state.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { getLogRingBuffer, getLogger } from "../../../../src/utils/logger.js";
import { TaskCheckpointStore } from "../../../../src/tasks/task-checkpoint-store.js";
import { UserProfileStore } from "../../../../src/memory/unified/user-profile-store.js";
import { TOOLS, call, logs, look, mask, ticker, turns } from "./world.js";

const rec = recorder("W8-AG2-held");

/** The log lines since the last call. They reach the ring behind the calls: a mark ends them. */
let marks = 0;
async function lines(): Promise<string[]> {
  const mark = `end ${++marks}`;
  getLogger().debug(mark);
  const ended = () => getLogRingBuffer().at(-1)?.message === mark;
  while (!ended()) await new Promise((resolve) => setImmediate(resolve));
  return logs().slice(0, -1);
}

/** How long the caller of a method waits for it, in ticks. */
async function awaits(input: any) {
  ProviderHealthRegistry.resetInstance();
  const project = mkdtempSync(join(tmpdir(), "ag2-"));
  const provider: any = {
    name: "mock",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat: async () => ({ text: '{"decision":"allow"}', toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } }),
  };
  const db = new Database(":memory:");
  const profiles = new UserProfileStore(db);
  const orchestrator: any = new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getProviderByName: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      listAvailable: () => [{ name: "mock", label: "mock", defaultModel: "default" }],
      shutdown: () => {},
    } as never,
    tools: [],
    channel: { name: "cli", sendText: async () => {}, sendMarkdown: async () => {} } as never,
    projectPath: project,
    readOnly: false,
    requireConfirmation: false,
    userProfileStore: profiles,
  } as never);
  const checkpoints = new TaskCheckpointStore(join(project, "checkpoints.db"));
  checkpoints.initialize();
  orchestrator.setTaskCheckpointStore(checkpoints);
  const chatId = "awaits-1";
  const session = orchestrator.sessionManager.getOrCreateSession(chatId);
  const strategy = orchestrator.buildFixedSupervisorExecutionStrategy("Add a tower", chatId, "mock", undefined, provider);
  const evidence = { touchedFiles: [], recentSteps: [], totalStepCount: 0, inspectionStepCount: 0, verificationStepCount: 0, mutationStepCount: 0 };
  const methods: Record<string, () => Promise<unknown>> = {
    runProactiveGoalDecomposition: () => orchestrator.runProactiveGoalDecomposition({
      conversationScope: chatId, userMessage: "Add a tower", chatId, session, agentState: createInitialState("Add a tower"),
    }),
    runReactiveGoalDecomposition: () => orchestrator.runReactiveGoalDecomposition({ conversationScope: chatId, chatId, session, responseText: "failed" }),
    runVisibilityReview: () => orchestrator.runVisibilityReview({
      chatId, identityKey: chatId, prompt: "Add a tower", draft: "Shall I?", evidence, task: strategy.task, strategy, canInspectLocally: true,
    }),
    buildTrajectoryReplayContext: () => orchestrator.buildTrajectoryReplayContext({ chatId }),
    clearRunCheckpoint: () => orchestrator.engine.deps.clearRunCheckpoint("task-1"),
    maybeUpdateUserProfileFromPrompt: () => orchestrator.maybeUpdateUserProfileFromPrompt(chatId, chatId, input.prompt, "u-1", "cli"),
  };
  const ticks = ticker();
  await methods[input.method]!();
  const out = { ticks: ticks(), autonomous: (await profiles.isAutonomousMode(chatId)).enabled };
  await orchestrator.dispose();
  checkpoints.close();
  db.close();
  rmSync(project, { recursive: true, force: true });
  return out;
}

/** The calls of one or more model turns, through `executeToolCalls`. */
async function gates(input: any) {
  ProviderHealthRegistry.resetInstance();
  const project = mkdtempSync(join(tmpdir(), "ag2-"));
  process.env.STRADA_TOOL_FAILURE_DIR = join(project, "failures");
  for (const file of input.files ?? []) {
    mkdirSync(dirname(join(project, file)), { recursive: true });
    writeFileSync(join(project, file), "class A {}\n");
  }
  await lines();
  const trace: unknown[] = [];
  const abort = new AbortController();
  let ticks = ticker();
  const at = () => (input.ticks ? ticks() : null);
  const point = (name: string) => { if (input.cancelOn === name) { trace.push(["cancel"]); abort.abort(); } };
  const replies = [...(input.replies ?? [])];
  const provider: any = {
    name: "mock",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat: async () => {
      trace.push(["chat", at()]);
      point("chat");
      const reply = replies.shift() ?? { text: "" };
      if (reply.throws) throw new Error(reply.throws);
      return { text: reply.text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  };
  const channel: any = { name: "cli", sendText: async () => {}, sendMarkdown: async () => {} };
  if (input.confirm) {
    const answers = [...input.confirm];
    channel.onMessage = () => {};
    channel.requestConfirmation = async (request: any) => {
      trace.push(["confirm", request.question, request.options, request.details ?? null, request.userId ?? null, at()]);
      point("confirm");
      const answer = answers.shift() ?? "No";
      if (answer.startsWith("!")) throw new Error(answer.slice(1));
      return answer;
    };
  }
  const tools = input.tools.map((t: any) => ({
    name: t.name,
    description: `the ${t.name} tool`,
    inputSchema: { type: "object", properties: {} },
    ...(t.readOnly ? { metadata: { isReadOnly: true } } : {}),
    execute: async (args: unknown) => {
      trace.push(["tool", t.name, args, at()]);
      point(t.name);
      for (let i = 0; i < (t.waits ?? 0); i++) await null;
      trace.push(["ran", t.name, at()]);
      if (t.throws) throw new Error(t.throws);
      return { content: t.content ?? `${t.name} done`, isError: !!t.isError };
    },
  }));
  const orchestrator: any = new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getProviderByName: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      listAvailable: () => [{ name: "mock", label: "mock", defaultModel: "default" }],
      shutdown: () => {},
    } as never,
    tools,
    channel,
    projectPath: project,
    readOnly: !!input.readOnly,
    requireConfirmation: !!input.requireConfirmation,
    ...(input.metadata ? { toolMetadataByName: input.metadata } : {}),
  } as never);
  orchestrator.setWorkspaceBus({ emit: (name: string, payload: unknown) => { trace.push(["ws", name, payload]); }, on: () => {}, off: () => {} });
  // A chain is held as `ChainManager` registers one; the cases refuse them before a step runs.
  for (const chain of input.chains ?? []) {
    const parameterMappings = chain.mappings.map(([stepIndex, parameterName]: [number, string]) => ({ stepIndex, parameterName, source: "userInput", sourceKey: parameterName }));
    const composite = new CompositeTool(
      { name: chain.name, description: chain.name, inputSchema: {}, chainMetadata: { toolSequence: chain.steps, parameterMappings, successRate: 1, occurrences: 3 } },
      { has: () => true, get: () => undefined } as never,
      { emit: () => {} } as never,
    );
    orchestrator.addTool(composite, computeCompositeMetadata(chain.steps.map(() => undefined)));
  }
  const results: unknown[] = [];
  for (const [i, round] of input.rounds.entries()) {
    const options: any = { mode: round.mode, taskPrompt: round.prompt, userId: round.user, signal: abort.signal, goalContext: round.goal };
    if (round.phase) options.agentState = { ...createInitialState(round.prompt ?? "work"), phase: round.phase };
    if (round.identity) options.identityKey = round.identity;
    const run = async () => {
      ticks = ticker();
      const answered = await orchestrator.executeToolCalls(input.chat, round.calls, options);
      trace.push(["round", i, at()]);
      results.push(answered);
    };
    if (round.run) await orchestrator.withTaskExecutionContext({ chatId: input.chat, taskRunId: round.run, identityKey: "identity-1" }, run);
    else await run();
  }
  // A kept failure is named after the machine's clock.
  const out = JSON.parse(JSON.stringify(mask({ trace, results, logs: await lines() }, project)).replace(/(?<=<project>\/failures\/)[^"\\]*/g, "<file>").replace(/(?<=<project>\\+failures\\+)(?!\\)[^"]*?(?=\\*")/g, "<file>"));
  await orchestrator.dispose();
  rmSync(project, { recursive: true, force: true });
  return out;
}

const read = (id: string, name: string, path: unknown) => call(id, name, { path } as object);
const run = (command: unknown, id = "s1") => call(id, "shell_exec", { command } as object);
const batch = (operations: unknown, id = "b1") => call(id, "batch_execute", { operations } as object);
const SETS = {
  all: [
    { name: "file_read", readOnly: true, content: "class A {}" }, { name: "file_write" }, { name: "file_edit" }, { name: "file_delete" },
    { name: "file_rename" }, { name: "git_commit" }, { name: "shell_exec", content: "ok" }, { name: "batch_execute" },
    { name: "ask_user" }, { name: "show_plan" }, { name: "code_search", readOnly: true, waits: 3 }, { name: "tower_probe" },
  ],
};
const gate: Array<[string, any]> = [];
const one = (name: string, world: any) => gate.push([name, { ticks: true, tools: SETS.all, ...world }]);

const everything = [
  read("e1", "file_read", "a.cs"), read("e2", "file_write", "a.cs"), run("ls"), batch([]), call("e5", "show_plan", { summary: "x", steps: ["y"] }),
  call("e6", "ask_user", { question: "Which?" }), call("e7", "file_wrte", {}), call("e8", "tower_probe", {}),
];
one("phase planning refuses writes only", { rounds: [{ mode: "background", phase: "planning", prompt: "Add a tower", calls: everything }] });
one("phase executing", { rounds: [{ mode: "background", phase: "executing", prompt: "Add a tower", calls: everything }] });
one("read-only mode", { readOnly: true, rounds: [{ mode: "background", phase: "executing", prompt: "Add a tower", calls: everything }] });
one("read-only mode while planning", { readOnly: true, rounds: [{ mode: "interactive", phase: "planning", prompt: "Add a tower", calls: everything }] });
one("no phase, nobody to ask", { rounds: [{ mode: "interactive", calls: everything }] });
one("a delegated turn", { rounds: [{ mode: "delegated", calls: everything }] });

one("a batch and what is in it", { rounds: [{ mode: "background", calls: [
  batch(undefined, "b1"), batch("file_write", "b2"), batch([], "b3"), batch([null], "b4"), batch([{ tool: 7 }], "b5"),
  batch([{ tool: "file_read", input: { path: "a.cs" } }], "b6"),
  batch([{ tool: "file_write", input: {} }], "b7"),
  batch([{ tool: "file_write", input: "path" }], "b8"),
  batch([{ tool: "file_read", input: {} }, { tool: "batch_execute", input: { operations: [] } }], "b9"),
  batch([{ tool: "file_write", input: { path: "a.txt" } }, { tool: "no_such", input: {} }], "b10"),
  batch([{ tool: "file_write", input: { path: "a.txt" } }, { tool: "shell_exec", input: { command: "rm -rf Assets" } }, { tool: "file_delete", input: {} }], "b11"),
  batch([{ tool: "file_write", input: { path: "Assets/Scripts/Loose.cs" } }], "b12"),
  batch([{ tool: "file_rename", input: { old_path: "a.txt", new_path: "Assets/Loose.cs" } }], "b13"),
  batch([{ tool: "file_write", input: { path: "a.txt" } }, { tool: "file_delete", input: { path: "b.txt" } }], "b14"),
] }] });
one("a batch whose command is reviewed", { replies: [{ text: '{"decision":"approve"}' }, { text: '{"decision":"reject","reason":"node -e rewrites it"}' }], rounds: [{ mode: "background", prompt: "Tidy", calls: [
  batch([{ tool: "file_write", input: { path: "a.txt" } }, { tool: "shell_exec", input: { command: "mv a b" } }]),
  batch([{ tool: "shell_exec", input: { command: "mv b c" } }, { tool: "file_write", input: {} }], "b2"),
] }] });

one("fields that are no text", { rounds: [{ mode: "background", calls: [
  read("n1", "file_write", 42), read("n2", "file_write", null), read("n3", "file_write", { a: 1 }), read("n4", "file_write", ["a", "b"]),
  read("n5", "file_write", "   "), read("n6", "file_write", true), read("n7", "file_write", "  a \n b "),
  call("n8", "file_rename", { old_path: "a", new_path: 7 }), call("n9", "file_rename", { old_path: "", new_path: "b" }),
  call("n10", "git_commit", { message: 12 }), call("n11", "git_commit", { message: 1234 }), call("n12", "git_commit", { message: "😀" }), call("n13", "git_commit", { message: "a😀" }),
  run(12, "n14"), run(["ls"], "n15"), run("  \n ", "n16"), run(null, "n17"),
] }] });

one("chains of tools", {
  chains: [
    { name: "read_and_run", steps: ["file_read", "shell_exec"], mappings: [[0, "path"], [1, "command"]] },
    { name: "read_and_vanish", steps: ["file_read", "no_such"], mappings: [[0, "path"]] },
    { name: "write_twice", steps: ["file_write", "file_write"], mappings: [[0, "path"], [1, "path"]] },
  ],
  replies: [{ text: '{"decision":"reject","reason":"it moves a folder"}' }],
  rounds: [{ mode: "background", prompt: "Tidy", calls: [
    call("c1", "read_and_run", { path: "a", command: "rm -rf Assets" }), call("c2", "read_and_run", { path: "a", command: "mv a b" }), call("c3", "read_and_vanish", { path: "a" }),
    call("c4", "write_twice", { path: "Assets/Tower.cs" }), call("c5", "write_twice", {}), batch([{ tool: "read_and_run", input: {} }], "c6"),
  ] }],
});

one("where game code may go", { files: ["Assets/Modules/TowerModule/Scripts/Tower.cs", "Assets/Scripts/Old.cs"], rounds: [{ mode: "background", calls: [
  read("p1", "file_write", "Assets/Scripts/Tower.cs"), read("p2", "file_edit", "assets/scripts/Gate.CS"), read("p3", "file_write", "Assets/Modules/../Scripts/X.cs"),
  read("p4", "file_write", "Assets/Modules/TowerModule/X.cs"), read("p5", "file_write", "Assets/Editor/X.cs"), read("p6", "file_delete", "Assets/Scripts/Old.cs"),
  read("p7", "file_write", "../outside.cs"), read("p8", "file_write", "Assets/Kule/İşık😀.cs"), read("p9", "file_write", "Assets/x.csx"),
  call("p10", "file_rename", { old_path: "Assets/Modules/TowerModule/Scripts/Tower.cs", new_path: "Assets/Tower.cs" }),
] }] });

const reviews = [
  { text: '{"decision":"approve","reason":"fine"}' }, { text: '{"decision":"reject","reason":"python3 -c writes a file"}' },
  { text: "no idea" }, { throws: "503 overloaded" }, { text: '{"decision":"reject"}' },
];
one("commands and their reviewer", { replies: reviews, rounds: [{ mode: "background", prompt: "Move the files", user: "u", calls: [
  run("mv a b", "s1"), run("python3 -c 'print(1)'", "s2"), run("mv c d", "s3"), run("mv e f", "s4"), run("mv g h", "s5"),
  run("echo ok\nfind Assets -delete", "s6"), run("git reset --hard", "s7"), run("dotnet build", "s8"),
] }] });
one("a cancel while the reviewer thinks", { cancelOn: "chat", replies: reviews, rounds: [{ mode: "background", prompt: "Move", calls: [run("mv a b"), read("s2", "file_read", "a")] }] });

const mix = [
  { name: "slow", readOnly: true, waits: 9 }, { name: "quick", readOnly: true }, { name: "broken", readOnly: true, throws: "disk gone at /home/x/y.txt", waits: 2 },
  { name: "red", readOnly: true, isError: true, content: "two of nine failed" }, { name: "file_write", waits: 1 }, { name: "dotnet_test", readOnly: true, isError: true, content: "Failed: 2" },
];
const goal = { rootId: "root-1", nodeId: "node-1" };
one("reads side by side, one of them failing", { tools: mix, rounds: [{ mode: "background", goal, calls: [
  call("1", "slow"), call("2", "broken"), call("3", "quick"), call("4", "red"), read("5", "file_write", "a"), call("6", "quick"), call("7", "slow"),
] }] });
one("one read before a write", { tools: mix, rounds: [{ mode: "background", goal, calls: [call("1", "quick"), read("2", "file_write", "a"), call("3", "quick"), call("4", "gone"), call("5", "quick")] }] });
one("a cancel during the reads", { tools: mix, cancelOn: "broken", rounds: [{ mode: "background", goal, calls: [call("1", "slow"), call("2", "broken"), call("3", "quick"), call("4", "quick"), read("5", "file_write", "a")] }] });
one("a cancel during a write", { tools: mix, cancelOn: "file_write", rounds: [{ mode: "background", goal, calls: [read("1", "file_write", "a"), read("2", "file_write", "b"), call("3", "quick")] }] });

// Nobody describes these: the original goes by their names and shapes.
one("tools that say nothing of themselves", { readOnly: false, tools: ["unity_run_player", "tower_list", "tower_create", "wall_delete", "gate_info", "update_notes"].map((name) => ({ name })), rounds: [
  { mode: "background", phase: "planning", prompt: "Look", calls: ["unity_run_player", "tower_list", "tower_create", "wall_delete", "gate_info", "update_notes"].map((name, i) => call(`u${i}`, name)) },
] });
const editor = [{ name: "unity_playthrough", readOnly: true, waits: 4 }, { name: "unity_run_player", readOnly: true, throws: "the editor is gone" }, mix[1]];
one("two tools that need the editor", { tools: editor, rounds: [{ mode: "background", calls: [call("1", "unity_playthrough"), call("2", "unity_run_player"), call("3", "quick")] }, { mode: "background", calls: [call("4", "unity_playthrough")] }] });

const failing = (name: string, n: number, input: (i: number) => object) => Array.from({ length: n }, (_, i) => call(`${name}${i}`, name, input(i)));
one("a tool that keeps failing", { tools: mix, rounds: [
  { mode: "background", run: "run-1", calls: failing("broken", 5, () => ({ path: "a.cs" })) },
  { mode: "background", run: "run-1", calls: [call("other", "broken", { path: "b.cs" }), ...failing("dotnet_test", 5, () => ({ path: "a.csproj" }))] },
  { mode: "background", calls: failing("red", 12, (i) => ({ path: `f${i}.cs` })) },
] });
one("tools that are not there now", { metadata: {
  file_read: { readOnly: true, controlPlaneOnly: false, requiresBridge: false, available: false, availabilityReason: "Bridge disconnected" },
  file_write: { readOnly: false, controlPlaneOnly: false, requiresBridge: false, available: false },
  tower_probe: { readOnly: false, controlPlaneOnly: false, requiresBridge: false, available: true },
}, rounds: [{ mode: "background", phase: "executing", prompt: "x", calls: [read("1", "file_read", "a"), read("2", "file_write", "a"), call("3", "file_reed", {}), call("4", "tower_prob", {})] }] });

const ask = "Show me your plan before you add a tower";
const plan = (id: string, input: object) => call(id, "show_plan", input);
const plans = [
  plan("p1", { summary: "Add a tower", steps: ["edit", "build"], reasoning: "it is missing" }), plan("p2", { summary: "Add", steps: [] }), plan("p3", { steps: ["a", 7, null, { a: 1 }] }),
  plan("p4", { summary: 9, steps: "edit" }), plan("p5", {}), plan("p6", { summary: "Add 😀", steps: ["Should I proceed?"] }),
];
for (const mode of ["interactive", "background", "delegated"]) {
  one(`plans, ${mode}`, { rounds: [{ mode, prompt: "Add a tower", calls: plans }] });
  one(`plans the user asked for, ${mode}`, { confirm: ["Approve", "timeout", "Reject", "Smaller 😀 \"steps\""], rounds: [
    { mode, prompt: ask, user: "u-1", calls: [...plans, read("w1", "file_write", "a.txt"), read("r1", "file_read", "a.txt")] },
    { mode, prompt: ask, user: "u-1", calls: [plan("q1", { summary: "Add", steps: ["one"] }), plan("q2", { summary: "Add", steps: ["one"] }), batch([], "q3")] },
  ] });
  one(`questions, ${mode}`, { rounds: [{ mode, prompt: "Add a wall", calls: [
    call("a1", "ask_user", { question: "Which material?", options: ["Stone", 4, null], recommended: "Stone" }), call("a2", "ask_user", {}),
    call("a3", "ask_user", { question: 5, options: "Stone" }), call("a4", "ask_user", { question: "Proceed?", options: ["Yes", "No"], context: "wall" }),
  ] }] });
}
one("a plan nobody can be asked about", { rounds: [{ mode: "interactive", prompt: ask, calls: [plans[0], read("w1", "file_write", "a.txt"), batch([{ tool: "file_read", input: {} }])] }] });
one("a channel that fails at the plan", { confirm: ["!message too long for /srv/towers/plan.txt"], rounds: [{ mode: "interactive", prompt: ask, calls: [plans[0], read("w1", "file_write", "a.txt")] }] });

const again = (n: number) => ({ mode: "interactive", phase: "executing", prompt: "Add a wall", identity: "u-1", run: "run-1", calls: [call(`a${n}`, "ask_user", { question: "Which file is the wall in?" })] });
one("a question asked again and again", { replies: Array(4).fill({ text: '{"decision":"internal_continue","reason":"look first"}' }), rounds: [again(1), again(2), again(3), again(4)] });
one("a question the reviewer lets through", { replies: [{ text: '{"decision":"blocking_user_input","reason":"only they know","recommendedNextAction":"ask"}' }, { throws: "socket hang up" }], rounds: [again(1), again(2)] });

const cut = (n: number, tail = "tail") => `${"a".repeat(n)}😀${tail}`;
const long = [198, 199, 299, 399, 499, 1999, 8191].map((n, i) => ({ name: `cut${i}`, readOnly: true, content: cut(n), isError: i % 2 === 1 }));
one("results cut inside a character", { tools: long, rounds: [{ mode: "background", calls: long.map((t, i) => call(`c${i}`, t.name)) }] });
const thrown = [115, 116, 117, 199].map((n, i) => ({ name: `boom${i}`, readOnly: true, throws: cut(n) }));
one("errors cut inside a character", { tools: [...thrown, { name: "blank", readOnly: true, throws: " " }], rounds: [{ mode: "background", calls: [...thrown, { name: "blank" }].map((t, i) => call(`c${i}`, t.name)) }] });

// Who is asked before a write goes out reads the disk: no ticks. A refusal holds for its run,
// so each case has runs of its own.
const asked = (name: string, world: any) => gate.push([name, { tools: SETS.all, requireConfirmation: true, files: ["a.txt", "b.txt"], ...world }]);
const deletes = [read("d1", "file_delete", "a.txt"), read("d2", "file_delete", "b.txt"), read("d3", "file_read", "a.txt")];
for (const [name, confirm] of [["yes", ["Yes", "Yes"]], ["no", ["No"]], ["no answer", ["timeout"]], ["a failing channel", ["!too long"]]] as const) {
  asked(`deletes and ${name}`, { confirm, rounds: [{ mode: "interactive", run: `asked-${name}`, user: "u-1", calls: deletes }] });
}
asked("a cancel while the person is asked", { confirm: ["Yes"], cancelOn: "confirm", rounds: [{ mode: "interactive", run: "asked-cancel", user: "u-1", calls: deletes }] });
asked("a batch that deletes", { confirm: ["Yes", "No"], rounds: [
  { mode: "interactive", run: "asked-batch-1", user: "u-1", calls: [batch([{ tool: "file_read", input: { path: "a.txt" } }, { tool: "file_delete", input: { path: "a.txt" } }]), batch([{ tool: "file_delete", input: {} }], "b2")] },
  { mode: "interactive", run: "asked-batch-2", user: "u-1", calls: [batch([{ tool: "file_delete", input: { path: "b.txt" } }], "b3"), run("dotnet build")] },
] });

for (const [i, [name, world]] of gate.entries()) {
  const input = { chat: `gate-${i + 1}`, ...world };
  await rec.caseAsync(name, "gates", JSON.parse(JSON.stringify(input)), () => gates(JSON.parse(JSON.stringify(input))));
}
delete process.env.STRADA_TOOL_FAILURE_DIR;

for (const method of ["runProactiveGoalDecomposition", "runReactiveGoalDecomposition", "runVisibilityReview", "buildTrajectoryReplayContext", "clearRunCheckpoint"]) {
  await rec.caseAsync(`waiting for ${method}`, "awaits", { method }, () => awaits({ method }));
}
for (const [name, prompt] of [["plain words", "How many towers?"], ["autonomous mode", "Enable autonomous mode"]]) {
  const input = { method: "maybeUpdateUserProfileFromPrompt", prompt };
  await rec.caseAsync(`waiting for the profile, ${name}`, "awaits", input, () => awaits(input));
}

const scenarios: Array<[string, any]> = [];
const stream = (world: object) => ({ streaming: true, messages: ["Look at the towers"], ...world });
const done = { text: "**DONE** three towers." };
const FILES = ["Tower", "Wall", "Gate", "Moat", "Keep", "Yard", "Barn", "Mill", "Well", "Dock"];
const reads = (n: number) => FILES.slice(0, n).map((f, i) => ({ text: `Reading ${f}.`, calls: [call(`r${i}`, "file_read", { path: `${f}.cs` })] }));
const LARGE = [{ name: "file_read", readOnly: true, content: `${"class Tower { int hp; }\n".repeat(340)}😀 end` }];
const TIMEOUT = "stream hard-timeout after 600000ms with no output";
scenarios.push(
  ["a hard timeout of a long session compacts it", stream({ compact: true, tools: LARGE, messages: ["Look at every building", "And the walls?"], replies: [...reads(8), { throws: TIMEOUT }, done, done, done, done] })],
  ["a hard timeout whose retry fails", stream({ compact: true, tools: LARGE, replies: [...reads(7), { throws: TIMEOUT }, { throws: "socket hang up" }, done, done] })],
  ["a failing stream and a failing fallback", stream({ tools: TOOLS, replies: [{ throws: "socket hang up" }, { throws: "ECONNRESET 😀 again" }, { throws: "socket hang up" }, { throws: "ECONNRESET" }, done] })],
  ["a stream that hangs after a read", stream({ tools: TOOLS, replies: [look, { hang: true }, { text: "" }, done] })],
  ["a refusal in words", stream({ tools: TOOLS, replies: [{ throws: "request denied: quota exceeded for this key" }, done] })],
  ["a refusal in the fallback", stream({ tools: TOOLS, replies: [{ throws: "terminated" }, { throws: "403 forbidden" }, done] })],
  ["a number that is no refusal", stream({ tools: TOOLS, replies: [{ throws: "read 4030 bytes, then nothing" }, done] })],
  ["one status waits for the one before it", stream({ holdSendUntil: 6, tools: TOOLS, replies: [{ throws: "socket hang up" }, { throws: "ECONNRESET" }, { throws: "socket hang up" }, { throws: "ECONNRESET" }, done] })],
  ["empty answers one after the other", { tools: TOOLS, messages: ["Look at the towers"], replies: [{}, {}, done] }],
);

const install = { ticks: true, depsMissing: true, tools: TOOLS };
scenarios.push(
  ["the install prompt and a yes", { ...install, messages: ["Merhaba", "Evet, kur"] }],
  ["the install prompt and a no", { ...install, messages: ["Merhaba", "okur musun"] }],
  ["the install prompt is per person", { ...install, messages: [{ text: "hi", user: "a" }, { text: "yes", user: "b" }, { text: "yes", user: "b", chat: "chat-x" }, { text: "YES \ud83d", user: "a" }] }],
  ["two messages at the install prompt at once", { ...install, concurrent: true, messages: ["kur", "kur"] }],
  ["the modules prompt and a yes", { ticks: true, modulesAsked: true, tools: TOOLS, messages: ["Evet"] }],
  ["the modules prompt and a no", { ticks: true, modulesAsked: true, tools: TOOLS, messages: ["hayır"] }],
  ["the modules prompt waits for its person", { modulesAsked: true, tools: TOOLS, messages: [{ text: "evet", user: "user-2" }, "No thanks"], replies: [done] }],
  ["too many messages", { ticks: false, messagesPerMinute: 1, tools: TOOLS, messages: ["How many towers?", "And walls?", { text: "Me too?", user: "user-2" }], replies: [done, { text: "**DONE** none." }] }],
  ["too many messages at once", { concurrent: true, messagesPerMinute: 2, tools: TOOLS, messages: ["How many towers?", "And walls?", "And gates?"], replies: [done, done, done] }],
  ["two people in one chat", { tools: TOOLS, messages: [{ text: "How many towers?", user: "a" }, { text: "And walls?", user: "b" }, { text: "Thanks", user: "a" }], replies: [done, done, done, done] }],
  ["a message cut inside a character", { tools: TOOLS, messages: ["\ud83d three 😀 towers \ude00"], replies: [{ text: "**DONE** three 😀" }] }],
);
const odd = [{ name: "file_read", readOnly: true, content: `${"b".repeat(499)}😀tail` }, ...TOOLS.slice(1)];
scenarios.push(
  ["inputs of odd shapes", { tools: odd, messages: ["Add a wall 😀"], replies: [
    { text: "", calls: [call("o1", "file_read", { path: 42 }), call("o2", "file_read", {})] },
    { text: "", calls: [call("o3", "file_write", { path: ["a.txt"], content: 7 }), call("o4", "file_write", { path: "a.txt", content: { a: 1 } })] },
    { text: "", calls: [call("o5", "shell_exec", { command: 5 }), batch([{ tool: "file_write", input: { path: "b.txt", content: "b" } }, { tool: "shell_exec", input: { command: "rm -rf ." } }], "o6")] },
    done, done, done] }],
  ["pictures and changes in the results", { tools: [
    { name: "file_read", readOnly: true, content: "```mermaid\ngraph TD\n```" }, { name: "shell_exec", content: `@@ -1,2 +1,2 @@\n${"-a\n+b\n".repeat(30)}` }, ...TOOLS.slice(1).filter((t) => t.name !== "shell_exec"), { name: "file_edit" }],
    files: ["Tower.cs"], messages: ["Look around, then edit the tower"], replies: [look,
      { text: "", calls: [run("dotnet build"), call("e1", "file_edit", { path: "Tower.cs", old_string: "wall", new_string: "Tower" }), call("e2", "file_edit", { path: "Gone.cs", old_string: "a", new_string: "b" }), call("e3", "file_edit", { path: "Tower.cs" })] }, done, done] }],
);

const job = { worker: true, tools: TOOLS, messages: ["Tidy the towers"], replies: [
  look,
  { text: "", calls: [batch([{ tool: "file_write", input: { path: "a.txt" } }, { tool: "shell_exec", input: { command: "mv a b" } }]), run("mv c d", "s2")] },
  { text: '{"decision":"approve"}' }, { text: '{"decision":"reject","reason":"no"}' }, { text: "**DONE** tidied." },
] };
scenarios.push(["a background batch", job]);
for (let k = 2; k <= 30; k += k < 14 ? 1 : 3) scenarios.push([`a background batch cancelled at call ${k}`, { ...job, cancelAt: k }]);
for (const k of [2, 4, 7]) scenarios.push([`a background stream cancelled at call ${k}`, { ...job, streaming: true, cancelAt: k }]);

setInterval(() => {}, 1000);
for (const [i, [name, world]] of scenarios.entries()) {
  const input = { chat: `held-${i + 1}`, ...world, replies: world.replies ?? [] };
  await rec.caseAsync(name, "turns", input, async () => {
    const out = JSON.stringify(await turns(input));
    // The replay's clock goes on through a wait that this script's pinned one stands still in.
    return JSON.parse(out.replace(/(?<=Time since last mutation: )\d+(?=ms)/g, "0"));
  });
}
rec.write();
process.exit(0);

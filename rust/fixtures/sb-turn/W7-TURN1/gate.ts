// Records the chat write gate in scripted worlds (`gate-world.ts`): every call into a
// collaborator in order, the log lines, the store's tables and, after an answer, one `t` per
// microtask until a call ends.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/gate.ts \
//     rust/fixtures/sb-turn/W7-TURN1/gate.json
//
// `SB_SEED` draws other random worlds.
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, pick, some } from "./common.js";
import { createLogger } from "../../../../src/utils/logger.js";

// One thread for the file system: calls side by side then reach the queue in the order they were
// made, on every run.
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
createLogger("debug", join(tmpdir(), "turn1-gate.log"));
const { runWorld } = await import("./gate-world.js");
const rec = recorder("W7-TURN1-gate");

const LONG = "a".repeat(99) + "😀 tail";
const task = (id: string, sender = "u1", more: any = {}) => ({ chat: { chatId: "chat-1", userId: sender, taskRunId: id, ...more } });
const call = (name: string, tool: string, input: any, more: any = {}) => ["call", name, { mode: "interactive", userId: "u1", runId: `run-${name}`, tool, input, ...more }];
/** One call, answered as it asks, then booked. */
const one = (name: string, tool: string, input: any, answers: string[] = [], more: any = {}) => [
  call(name, tool, input, more),
  ["drive", [name], answers],
  ["ran", name, true],
];
const files = (n: number, dir = "notes"): [string, string][] => some(n, (i) => [`${dir}/n${i}.txt`, `content ${i}\n`]);
const del = (paths: [string, string][]) => paths.map(([path]) => ({ tool: "file_delete", input: { path } }));

const worlds: any[] = [];
const world = (name: string, spec: any, steps: any[]) => worlds.push({ name, ...spec, steps: [...steps, ["dump"]] });

// ─── one call at a time ──────────────────────────────────────────────────────
world("new, overwrite, then own", { files: [["a.txt", "old\n"]] }, [
  ...one("new", "file_write", { path: "b.txt", content: "x" }),
  ["put", "b.txt", "x"],
  ["ran", "new", true],
  ...one("own", "file_write", { path: "b.txt", content: "y" }),
  ...one("over", "file_write", { path: "a.txt", content: "y" }),
  ["put", "a.txt", "y"],
  ["ran", "over", true],
  ...one("again", "file_write", { path: "a.txt", content: "z" }),
  ["rm", "a.txt"],
  ["ran", "again", true],
]);
world("committed is kept", { files: [["a.txt", "old\n"], ["dir/b.txt", "b\n"]], git: ["a.txt", "dir/b.txt"] }, [
  ...one("over", "file_write", { path: "a.txt", content: "y" }),
  ...one("edit", "file_edit", { path: "<root>/a.txt", old_string: "old", new_string: "n" }),
  ...one("delete", "file_delete", { path: "dir/b.txt" }),
  ...one("rename", "file_rename", { old_path: "a.txt", new_path: "c.txt" }),
  ["put", "a.txt", "changed\n"],
  ...one("dirty", "file_write", { path: "a.txt", content: "y" }, ["no"]),
]);
world("denied, then later writes", { files: [["a.txt", "a\n"], ["b.txt", "b\n"]] }, [
  ...one("first", "file_delete", { path: "a.txt" }, ["No"], { runId: "r" }),
  ...one("same run", "file_delete", { path: "b.txt" }, [], { runId: "r" }),
  ...one("new file after", "file_write", { path: "n.txt", content: "" }, [], { runId: "r" }),
  ...one("push after", "git_push", {}, [], { runId: "r" }),
  ...one("other run", "file_delete", { path: "b.txt" }, ["evet"], { runId: "s" }),
]);
for (const answer of ["Yes", "y", "E", " evet ", "\u00a0YES\n", "yess", "", "__confirmation_not_answered__", "Hayır", "İ"]) {
  world(`answer ${JSON.stringify(answer)}`, {}, [
    ...one("push", "git_push", { remote: "up", branch: "main", set_upstream: true }, [answer], { runId: "r" }),
    ...one("after", "git_push", {}, [answer], { runId: "r" }),
  ]);
}
world("the channel cannot ask", {}, [
  ...one("push", "git_push", {}, [], { runId: "r" }),
  call("rejects", "git_push", {}, { runId: "s" }),
  ["asked", 2],
  ["reject", 1, "socket closed"],
  ["wait", "rejects"],
  ...one("after rejects", "git_push", {}, [], { runId: "s" }),
]);
world("no confirmation surface", { host: { interactive: false } }, [...one("push", "git_push", {}), ...one("new", "file_write", { path: "n" })]);
world("canRequestConfirmation", { host: { canRequest: { "chat-1": false, "chat-2": true } } }, [
  ...one("cannot", "git_push", {}, [], { runId: "r" }),
  ...one("can", "git_push", {}, ["Yes"], { runId: "s", chatId: "chat-2" }),
  ...one("unlisted", "git_push", {}, ["Yes"], { runId: "t", chatId: "chat-3" }),
  ...one("new file, no question", "file_write", { path: "n" }, [], { runId: "u" }),
]);
world("confirmation switched off", { host: { requireConfirmation: false } }, [...one("push", "git_push", {})]);
world("not a chat request", {}, [
  ...one("background", "git_push", {}, [], { mode: "background" }),
  ...one("delegated", "git_push", {}, [], { mode: "delegated" }),
  ...one("sub-agent tool", "delegate_analysis", {}, [], { category: "delegation" }),
  ...one("other category", "delegate_analysis", {}, ["Yes"], { category: "file" }),
  ...one("no run id", "git_push", {}, ["No"], { runId: undefined }),
  ...one("no run id again", "git_push", {}, ["Yes"], { runId: undefined }),
  ...one("no user", "git_push", {}, ["Yes"], { userId: undefined, runId: "q" }),
]);
world("prompts", { files: [["a.txt", "a"]] }, [
  ...[
    ["file_delete", { path: "a.txt" }],
    ["file_delete", {}],
    ["file_rename", { old_path: "a.txt", new_path: "b.txt" }],
    ["file_delete_directory", { path: "src" }],
    ["shell_exec", { command: "git push origin " + "x".repeat(84) + "😀 more" }],
    ["shell_exec", { command: "git reset --hard" }],
    ["shell_exec", {}],
    ["git_commit", { message: "m".repeat(79) + "😀" }],
    ["git_push", { remote: null, branch: "" }],
    ["git_push", { remote: 7, branch: ["a", "b"], set_upstream: 0 }],
    ["git_reset", { mode: "hard" }],
    ["git_stash", { action: "drop" }],
    ["git_branch", { action: "delete", name: "x" }],
    ["browser_automation", { action: "click" }],
    ["file_write", { path: "../outside.txt" }],
    ["file_edit", { path: "<base>/outside.txt" }],
    ["file_write", { path: 4 }],
    ["unity_delete_asset", { path: "a.txt" }],
    ["some_mystery_tool", {}],
    ["some_mystery_tool", { path: "a.txt" }],
    ["batch_execute", {}],
    ["batch_execute", { operations: [] }],
    ["batch_execute", { operations: [1, null, {}, { tool: null, input: null }, { tool: "file_write", input: { path: "  a\n\tb  " } }, { tool: "shell_exec", input: { command: LONG, path: "p" } }] }],
    ["batch_execute", { operations: some(12, (i) => ({ tool: i % 2 ? "file_rename" : "git_commit", input: i % 2 ? { old_path: `o${i}` } : { message: `m ${i}` } })) }],
  ].flatMap(([tool, input], i) => one(`p${i}`, tool as string, input, ["No"], { runId: `p${i}`, steps: tool === "batch_execute" ? [{ tool: "git_push", input: {} }] : undefined })),
]);
world("a chain asks by its steps", { files: [["a.txt", "a"]] }, [
  ...one("chain", "tidy_up", { note: 1 }, ["Yes"], { steps: [{ tool: "file_read", input: { path: "a.txt" } }, { tool: "file_delete", input: { path: "a.txt" } }, { tool: "shell_exec", input: { command: "git push" } }], reads: ["file_read"] }),
  ...one("only reads", "tidy_up", {}, [], { steps: [{ tool: "file_read", input: { path: "a.txt" } }], reads: ["file_read"], runId: "o" }),
  ...one("no steps", "batch_execute", { operations: [] }, [], { steps: [], runId: "n" }),
  ...one("unreviewable", "batch_execute", { operations: "x" }, ["Yes"], { unreviewable: "not a list", runId: "u" }),
]);

// ─── calls side by side on one root ──────────────────────────────────────────
for (const answers of [["Yes", "Yes", "Yes"], ["No"], ["Yes", "No"], ["__confirmation_not_answered__"]]) {
  world(`side by side ${answers.join(" ")}`, {}, [
    call("a", "git_push", { branch: "a" }, { runId: "r" }),
    call("b", "git_push", { branch: "b" }, { runId: "r" }),
    ["rest"],
    call("c", "git_push", { branch: "c" }, { runId: "r" }),
    ["drive", ["a", "b", "c"], answers],
    ...one("later", "git_push", {}, ["Yes"], { runId: "r" }),
  ]);
}
world("side by side, two roots", {}, [
  call("a", "git_push", {}, { runId: "r" }),
  ["asked", 1],
  call("b", "git_push", {}, { runId: "s" }),
  ["asked", 2],
  ["answer", 1, "Yes"],
  ["wait", "b"],
  ["answer", 0, "No"],
  ["wait", "a"],
]);
world("eight nodes deleting at once", { files: files(96), git: files(96).map(([p]) => p), tasks: [["t", "executing"]] }, [
  ["note", "t", null, null, "u1"],
  ...some(8, (n) => [call(`n${n}`, "batch_execute", {}, { mode: "background", runId: `t:n${n}`, wrap: [task(`t:n${n}`)], steps: del(files(96).slice(n * 12, n * 12 + 12)) }), ["rest"]]).flat(),
  ["drive", some(8, (n) => `n${n}`), ["No"]],
]);

// ─── abort and the limit ─────────────────────────────────────────────────────
world("abort while open", {}, [
  call("a", "git_push", {}, { runId: "r", signal: "s" }),
  call("b", "git_push", {}, { runId: "r", signal: "s" }),
  ["asked", 1],
  ["rest"],
  ["abort", "s"],
  ["wait", "a"],
  ["wait", "b"],
  ["answer", 0, "Yes"],
  ...one("later", "git_push", {}, ["Yes"], { runId: "r" }),
]);
world("aborted before the call", {}, [["abort", "s"], ...one("a", "git_push", {}, [], { runId: "r", signal: "s" }), ...one("new", "file_write", { path: "n" }, [], { runId: "r", signal: "s" })]);
world("abort of the one in the queue", {}, [
  call("a", "git_push", {}, { runId: "r" }),
  call("b", "git_push", {}, { runId: "r", signal: "s" }),
  ["asked", 1],
  ["rest"],
  ["abort", "s"],
  ["answer", 0, "Yes"],
  ["wait", "a"],
  ["wait", "b"],
]);
for (const wait of [1_790_000, 1_800_000]) {
  world(`limit after ${wait}`, {}, [
    call("a", "git_push", {}, { runId: "r" }),
    ["asked", 1],
    ["advance", wait],
    ["answer", 0, "Yes"],
    ["wait", "a"],
    ["dump"],
  ]);
}
for (const budget of [100_000, 1_000_000]) {
  world(`the run's budget ${budget} stands while asked`, {}, [
    call("a", "git_push", {}, { runId: "r", budget }),
    call("b", "git_push", {}, { runId: "r", budget }),
    ["asked", 1],
    ["rest"],
    ["advance", 1_500_000],
    ["answer", 0, "Yes"],
    ["asked", 2],
    ["advance", 1_800_000],
    ["wait", "b"],
    ["wait", "a"],
  ]);
}

// ─── autonomous senders ──────────────────────────────────────────────────────
const push = (name: string, more: any = {}) => one(name, "git_push", {}, ["No"], { runId: name, ...more });
world("policy knows the sender", { host: { autonomous: ["chat-1|u1", "chat-1|id-2", "chat-9|-"] } }, [
  ...push("u1"),
  ...push("u2", { userId: "u2" }),
  ...push("linked", { userId: "u2", wrap: [{ chat: { chatId: "chat-1", userId: "u2", identityKey: "id-2", answering: true, taskRunId: "w" } }] }),
  ...push("empty identity", { userId: "u3", wrap: [{ chat: { chatId: "chat-1", userId: "u3", identityKey: "", answering: true, taskRunId: "v" } }] }),
  ...push("chat", { userId: undefined, chatId: "chat-9" }),
]);
const identity = { chat: { chatId: "chat-1", userId: "u1", identityKey: "id-1", answering: true, taskRunId: "w" } };
for (const [name, host] of [
  ["stored on the identity", { profiles: { stored: { "id-1": true, u1: false } } }],
  ["stored on the sender", { profiles: { stored: { u1: true } } }],
  ["nothing stored", { profiles: {} }],
  ["default enabled", { profiles: {}, defaultEnabled: true, hours: 500 }],
  ["default enabled, no hours", { profiles: {}, defaultEnabled: true, hours: 0 }],
  ["explicit off stays off", { profiles: { preferences: { "id-1": { autonomousMode: { enabled: false } }, u1: { language: "en" } } }, defaultEnabled: true }],
  ["no getProfile", { profiles: { noGetProfile: true }, defaultEnabled: true }],
  ["getProfile throws", { profiles: { getThrows: "database is locked" }, defaultEnabled: true }],
  ["isAutonomousMode rejects", { profiles: { isThrows: { "id-1": "disk I/O error" } } }],
  ["the second read rejects", { profiles: { isThrows: { u1: "disk I/O error" } } }],
] as const) {
  world(`profile ${name}`, { host }, [...push("linked", { wrap: [identity] }), ...push("plain")]);
}

// ─── lineage ─────────────────────────────────────────────────────────────────
world("tasks, reruns and sub-agents", { tasks: [["t1", "executing"], ["t2", "executing"], ["d", "executing"]], files: [["a.txt", "a"]] }, [
  ["note", "t1", null, null, "u1"],
  ["note", "t1", null, null, "u2"],
  ["note", "d", "daemon", null, "u1"],
  ["note", "c", null, "camp", "u1"],
  ["note", "e", "daemon", "", null],
  ["note", "f", null, "", null],
  ["waiting", "t1:n3"],
  ["waiting", "f"],
  ["waiting", "nothing"],
  ["waiting", null],
  ...one("node", "git_push", {}, ["No"], { mode: "background", wrap: [task("t1:n1")] }),
  ...one("sub-agent", "git_push", {}, [], { mode: "background", runId: "sub", userId: "other", chatId: "sub-chat", wrap: [task("t1"), { chat: { chatId: "sub-chat", taskRunId: "sub" } }] }),
  ...one("other task inside", "git_push", {}, ["Yes"], { mode: "background", wrap: [task("t1"), task("t2", "u9")] }),
  ...one("daemon task", "git_push", {}, [], { mode: "background", wrap: [task("d")] }),
  ["inherit", "t1", "t2", null],
  ["inherit", null, "t9", null],
  ["inherit", "unknown", "t9", null],
  ["inherit", "t1:n4", "t3", null],
  ...one("heir", "git_push", {}, [], { mode: "background", wrap: [task("t3")] }),
  ["inherit", "live", "t4", [{ chat: { chatId: "chat-1", userId: "u7", taskRunId: "live", answering: true } }]],
  ["inherit", "gone", "t5", [{ lineage: "t1:n2" }, { chat: { chatId: "chat-1", userId: "u7", taskRunId: "gone", answering: true } }]],
  ...one("answering, background call", "git_push", {}, ["Yes"], { mode: "background", runId: "z", wrap: [{ chat: { chatId: "chat-2", userId: "u5", taskRunId: "live2", answering: true } }] }),
  ...one("answering without run id", "git_push", {}, [], { mode: "background", runId: "z2", wrap: [{ chat: { chatId: "chat-2", userId: "u5", answering: true } }] }),
  ...one("rerun interactive", "git_push", {}, [], { wrap: [{ lineage: "t1:n7" }] }),
  ...one("rerun answering", "git_push", {}, [], { mode: "background", wrap: [{ lineage: "t1" }, { chat: { chatId: "chat-1", userId: "u1", taskRunId: "again", answering: true } }] }),
  ...one("rerun of nothing", "git_push", {}, ["Yes"], { wrap: [{ lineage: "lost:n" }] }),
  ...one("inner host switched off", "git_push", {}, [], { wrap: [{ chat: { chatId: "chat-1", userId: "u1", taskRunId: "off", host: { requireConfirmation: false } } }] }),
  ...one("inner host of a sub-agent is not used", "git_push", {}, [], { mode: "background", wrap: [task("t1"), { chat: { chatId: "x", taskRunId: "sub2", host: { requireConfirmation: false } } }] }),
]);

// ─── trust, earned over several yeses ────────────────────────────────────────
const loose = (n: number) => some(n, (i) => [`loose/f${i}.txt`, `${i}\n`] as [string, string]);
const taskDelete = (id: string, i: number, answers: string[] = [], outcome: "completed" | "failed" | null = "completed", count = 1) => [
  ["note", id, null, null, "u1"],
  ["call", id, { mode: "background", tool: count === 1 ? "file_delete" : "batch_execute", input: { path: `loose/f${i}.txt` }, wrap: [task(id)], steps: count === 1 ? undefined : del(loose(i + count).slice(i)) }],
  ["drive", [id], answers],
  ["ran", id, true],
  ...(outcome ? [["status", id, outcome], ["settle", id, outcome]] : []),
];
const ids = (n: number) => some(n, (i) => [`t${i}`, "executing"]);
world("trust after three", { files: loose(30), tasks: ids(20) }, [
  ...[0, 1, 2].flatMap((i) => taskDelete(`t${i}`, i, ["Yes"])),
  ...taskDelete("t3", 3),
  ...taskDelete("t4", 4, [], "completed", 3),
  ...taskDelete("t5", 7, ["Yes"], "completed", 4),
  ["undo", ["loose/f3.txt"]],
  ...taskDelete("t6", 12, ["Yes"]),
  ["dump"],
  ...taskDelete("t7", 13, ["Yes"]),
  ...taskDelete("t8", 14, ["Yes"]),
  ...taskDelete("t9", 15, [], "failed"),
  ...taskDelete("t10", 16, ["No"]),
  ...taskDelete("t11", 17, ["Yes"], null),
]);
world("a deny takes it back", { files: loose(12), tasks: ids(8) }, [
  ...[0, 1, 2].flatMap((i) => taskDelete(`t${i}`, i, ["Yes"])),
  ...taskDelete("t3", 3, ["Yes"], null),
  ...taskDelete("t4", 4, ["No"], null, 4),
  ["settle", "t3", "completed"],
  ...taskDelete("t5", 8, ["No"]),
]);
world("earlier attempts share the outcome", { files: loose(12), tasks: ids(8) }, [
  ...[0, 1, 2].flatMap((i) => [...taskDelete(`t${i}`, i, ["Yes"], null), ["status", `t${i}`, "blocked"], ["inherit", `t${i}`, `t${i + 1}`, null]]),
  ["settle", "t3", "completed"],
  ...taskDelete("t4", 4, ["Yes"]),
]);
world("ten large yeses", { files: loose(140), tasks: ids(14) }, [
  ...some(11, (i) => taskDelete(`t${i}`, i * 8, ["Yes"], "completed", 4)).flat(),
]);

// ─── large changes ───────────────────────────────────────────────────────────
const big = files(130, "big");
const tracked = { files: big, git: big.map(([p]) => p), tasks: ids(6) };
const batch = (name: string, ops: any[], answers: string[] = [], more: any = {}) => one(name, "batch_execute", {}, answers, { runId: "r", steps: ops, ...more });
world("deletion windows", tracked, [
  ...batch("15", del(big.slice(0, 15))),
  ...batch("16th", del(big.slice(15, 16)), ["Yes"]),
  ...batch("30", del(big.slice(16, 30))),
  ...batch("31st", del(big.slice(30, 31)), ["Yes"]),
  ...batch("far over", del(big.slice(31, 100)), ["Yes"]),
  ...batch("within", del(big.slice(100, 105))),
  ...batch("again the same", del(big.slice(0, 5))),
]);
const writes = (paths: [string, string][]) => paths.map(([path]) => ({ tool: "file_write", input: { path, content: "new" } }));
world("change windows", tracked, [
  ...batch("50", writes(big.slice(0, 50))),
  ...batch("51st", writes(big.slice(50, 51)), ["No"]),
  ...batch("after the no", writes(big.slice(0, 3))),
  ...batch("another after", writes(big.slice(51, 52))),
  ...batch("other root", writes(big.slice(0, 120)), ["Yes"], { runId: "s" }),
  ["dump"],
  ...batch("its next", writes(big.slice(120, 130)), ["Yes"], { runId: "s" }),
]);
world("booked while open", tracked, [
  call("big", "batch_execute", {}, { runId: "r", steps: del(big.slice(0, 20)) }),
  ["asked", 1],
  ...batch("small", del(big.slice(20, 34))),
  ["answer", 0, "Yes"],
  ["wait", "big"],
  ...batch("then", del(big.slice(34, 40)), ["Yes"]),
]);
world("granted, not yet booked", tracked, [
  call("big", "batch_execute", {}, { runId: "r", steps: del(big.slice(0, 20)) }),
  ["asked", 1],
  ["answer", 0, "Yes"],
  ["wait", "big"],
  ...batch("small", del(big.slice(20, 34))),
  ["ran", "big", true],
  ...batch("then", del(big.slice(34, 40)), ["Yes"]),
]);
world("linked project and lease", { files: [["a.txt", "a"]], host: { linked: true } }, [
  ...one("push", "git_push", {}, ["Yes"], { runId: "a" }),
  ...one("through link", "file_write", { path: "<link>/a.txt" }, ["Yes"], { runId: "b" }),
  ...one("real", "file_delete", { path: "<root>/a.txt" }, ["Yes"], { runId: "c" }),
  ...one("leased", "file_delete", { path: "a.txt" }, ["Yes"], { runId: "d", lease: "lease" }),
]);

// ─── random worlds ───────────────────────────────────────────────────────────
for (let w = 0; w < 30; w++) {
  const present = some(2 + int(8), (i) => [`r/f${i}.txt`, `${i}\n`] as [string, string]);
  const committed = present.filter(() => chance(0.4)).map(([p]) => p);
  const path = () => (chance(0.75) ? pick(present)[0] : `r/n${int(4)}.txt`);
  const operation = (): [string, any] =>
    pick([
      ["file_write", { path: path(), content: "c" }], ["file_write", { path: path(), content: "c" }], ["file_delete", { path: path() }], ["file_delete", { path: path() }],
      ["file_rename", { old_path: path(), new_path: path() }], ["file_edit", { path: path() }], ["git_push", {}], ["shell_exec", { command: pick(["ls", "rm -rf r", "git push", "git stash drop", "npm test"]) }],
      ["file_delete_directory", { path: "r" }],
    ]);
  const spec: any = { files: present, git: chance(0.6) ? committed : null, tasks: [["t0", "executing"], ["t1", "executing"], ["t2", "executing"]] };
  const steps: any[] = [];
  const names: string[] = [];
  for (let i = 0; i < 9; i++) {
    const name = `c${i}`;
    const [tool, input] = operation();
    const more: any = chance(0.4) ? { mode: "background", wrap: [task(`t${int(3)}${chance(0.3) ? ":n" : ""}`, pick(["u1", "u2"]))] } : { runId: pick(["r", "s", "t0"]), userId: pick(["u1", "u1", "u2"]) };
    if (chance(0.15)) Object.assign(more, { steps: some(int(4), () => { const [t, inp] = operation(); return { tool: t, input: inp }; }), reads: chance(0.5) ? ["file_edit"] : [] });
    if (chance(0.15)) steps.push(["note", `t${int(3)}`, null, null, pick(["u1", "u2", null])]);
    // A judgement that reads files takes turns of the loop that the port's file calls do not:
    // only the calls that read none overlap.
    const overlaps = !more.steps && (tool === "git_push" || (tool === "shell_exec" && input.command !== "rm -rf r"));
    const finish = () => {
      if (names.length === 0) return;
      steps.push(["drive", [...names], some(4, () => pick(["Yes", "Yes", "Yes", "No", "__confirmation_not_answered__"]))]);
      for (const n of names) steps.push(["ran", n, chance(0.85)]);
      names.length = 0;
    };
    if (!overlaps) finish();
    steps.push(call(name, more.steps && chance(0.5) ? "batch_execute" : tool, input, more));
    names.push(name);
    if (!overlaps || chance(0.4) || i === 8) {
      finish();
      if (chance(0.3)) {
        const id = `t${int(3)}`;
        const outcome = pick(["completed", "completed", "failed"]);
        steps.push(["status", id, outcome], ["settle", id, outcome]);
      }
    }
  }
  world(`random ${w}`, spec, steps);
}

for (const w of worlds) await rec.caseAsync(w.name, "world", JSON.parse(JSON.stringify(w)), () => runWorld(JSON.parse(JSON.stringify(w))));
rec.write();

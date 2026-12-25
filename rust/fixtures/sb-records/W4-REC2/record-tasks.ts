// Sessions of `src/tasks/task-storage.ts` and `chat-work-store.ts`.
import Database from "better-sqlite3";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { chatWorkStore } from "../../../../src/tasks/chat-work-store.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../../crates/sb-replay/node/schema.mjs";
import { START, DAY, chance, int, pick, plain, setNow, some, thrown, world } from "./world.js";

const record = recorder("sb-records/W4-REC2/tasks");
type Step = [string, ...any[]];

const task = (a: any) => ({
  ...a,
  attachments: a.attachments?.map((x: any) => (x.data ? { ...x, data: Buffer.from(x.data) } : x)),
});

function session(name: string, steps: Step[], from?: string) {
  const w = world(from);
  setNow(START);
  let storage = new TaskStorage(w.file);
  const run = ([op, ...a]: Step): unknown => {
    const chat = () => chatWorkStore();
    switch (op) {
      case "now": setNow(a[0]); return undefined;
      case "init": return storage.initialize();
      case "close": return storage.close();
      case "new": storage = new TaskStorage(w.file); return undefined;
      case "save": return storage.save(task(a[0]));
      case "load": return storage.load(a[0]);
      case "cancel": return storage.markCancelled(a[0], a[1] ?? undefined);
      case "supersede": return storage.markSuperseded(a[0]);
      case "status": return storage.updateStatus(a[0], a[1]);
      case "result": return storage.updateResult(a[0], a[1]);
      case "error": return storage.updateError(a[0], a[1]);
      case "blocked": return storage.updateBlocked(a[0], a[1]);
      case "goalRoot": return storage.updateGoalRoot(a[0], a[1]);
      case "verification": return storage.setVerification(a[0], a[1]);
      case "progress": return storage.addProgress(a[0], a[1]);
      case "touch": return storage.touch(a[0]);
      case "executing": return storage.listExecuting();
      case "byChat": return storage.listByChatId(a[0], a[1] ?? undefined);
      case "open": return storage.findOpenQuestion(a[0], a[1], a[2], [a[3], a[4]]);
      case "active": return storage.listActiveByChatId(a[0]);
      case "recoverable": return storage.listRecoverable(a[0] ?? undefined);
      case "incomplete": return storage.loadIncomplete(a[0] === null ? {} : { withProgress: a[0] });
      case "prune": return storage.pruneHistory({ olderThanMs: a[0], maxProgressPerTask: a[1], ...(a[2] === null ? {} : { now: a[2] }) });
      case "retain": return [...storage.goalRootsToRetain(a[0])];
      case "byRoot": return storage.findLatestByGoalRoot(a[0]);
      case "descendant": return storage.findLatestDescendant(a[0]);
      case "contains": return storage.lineageContains(a[0], a[1]);
      case "userChat": return storage.findLatestUserChat();
      case "rootId": return storage.findLineageRootId(a[0]);
      case "stopped": return storage.lineageHasDeliberateStop(a[0]);
      case "live": return storage.listLiveInLineage(a[0]);
      case "isTask": return chat().isTask(a[0]);
      case "note": return chat().note(a[0], a[1]);
      case "inherit": return chat().inherit(a[0], a[1]);
      case "join": return chat().join(a[0], { root: a[1], sender: a[2] });
      case "lineageOf": return chat().lineageOf(a[0]);
      case "read": {
        // The six properties of a ledger; anything else the row holds is checked by `dump`.
        const { closed, ledger: l } = chat().read(a[0]) as any;
        const trusted = Object.fromEntries(Object.entries(l.trusted ?? {}).filter(([k]) => KINDS.includes(k)));
        return { ...(closed ? { closed } : {}), ledger: { changed: l.changed, deleted: l.deleted, created: l.created, own: l.own, windows: l.windows, trusted } };
      }
      case "setClosed": return chat().setClosed(a[0], a[1]);
      case "update": return chat().update(a[0], (l: any) => {
        const c = a[1];
        if (c.changed) l.changed = [...new Set([...l.changed, ...c.changed])];
        if (c.deleted) l.deleted = [...new Set([...l.deleted, ...c.deleted])];
        if (c.created) l.created = [...new Set([...l.created, ...c.created])];
        if (c.windows) l.windows += c.windows;
        if (c.trusted) for (const [k, n] of c.trusted) l.trusted[k] = (l.trusted[k] ?? 0) + n;
        if (c.own) Object.assign(l.own, Object.fromEntries(c.own));
      });
      case "streak": return chat().streak(a[0], a[1], a[2]);
      case "forget": return chat().forget(a[0], a[1], a[2]);
      case "use": return chat().use(a[0] ?? undefined, a[1], a[2], a[3], a[4], a[5]);
      case "keep": return chat().keepPaths(a[0], a[1], a[2], a[3]);
      case "settle": return chat().settle(a[0], a[1]);
      case "undone": return chat().forgetUndone(a[0], a[1]);
      case "trustOf": return chat().trustOf(a[0]);
      case "reset": return chat().resetTrust(a[0]);
      case "sql": {
        const db = new Database(w.file);
        try { db.exec(a[0]); } finally { db.close(); }
        return undefined;
      }
      case "dump": {
        const db = new Database(w.file);
        try { return dump(db); } finally { db.close(); }
      }
      default: throw new Error(op);
    }
  };
  record.case(name, "session", { steps, ...(from ? { from } : {}) }, () => {
    const out = steps.map((step) => {
      try {
        const value = run(step);
        return { ok: value === undefined ? { $js: "undefined" } : plain(value) };
      } catch (error) {
        return thrown(error, w.clean);
      }
    });
    storage.close();
    w.done();
    return out;
  });
}

const IDS = ["t1", "t2", "t3", "t4", "t5", "t6"];
const CHATS = ["c1", "c2"];
const PEOPLE = ["ann", "bo"];
const PROJECTS = ["/p/one", "/p/two"];
const KINDS = ["unkept-delete", "unkept-overwrite", "large-change"];
const STATUSES = ["pending", "planning", "executing", "completed", "failed", "blocked", "cancelled", "paused", "waiting_for_input"];
const TEXTS = ["", "done", "Ünïcode ✓ 😀", "line\nbreak", "quote ' \" \\", "[strada:interrupted=system] stop", "  [strada:interrupted=system] spaced",
  "superseded by /retry resubmission", "NEEDS APPROVAL please", "which option? ASK", "x".repeat(70) + "\u0000tail", "half \ud83d pair"];
const NOTICES = ["NEEDS APPROVAL", "ASK"];
const VERDICTS = [
  '{"testsGreen":true,"detail":"ok","unfiltered":true}', '{"testsGreen":"yes","detail":3}', "null", "5", "[]", "\"x\"", "{bad", "",
  '{"testsGreen":false,"detail":"red","failedTests":["A.B.C",4,null],"failedTestsOmitted":2,"assetSourcingBlind":"","runIntegrity":{"terminalKeys":["done","task_stuck"],"worst":"done","source":"spine","workerModels":["m"],"nodes":2,"unverifiedNodes":-1,"infrastructureErrors":0}}',
  '{"failedTests":[],"failedTestsOmitted":0,"assetSourcingBlind":"link","runIntegrity":{"terminalKeys":["nope"],"worst":"done","source":"spine","workerModels":[]}}',
  '{"failedTestsOmitted":1.5,"runIntegrity":{"terminalKeys":[],"worst":"error","source":"legacy-stamp","workerModels":["a","b"],"infrastructureErrors":3,"nodes":1.5}}',
];
const CONTENTS = [
  '"plain text"', '[{"type":"text","text":"a"}]', '[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}]',
  '[{"type":"image","source":{"type":"url","url":"https://example.invalid/a.png"}},{"type":"tool_use","id":"u1","name":"n","input":{"b":1,"a":[true,null]}}]',
  '[{"type":"tool_result","tool_use_id":"u1","content":"r","is_error":false},{"type":"tool_result","tool_use_id":"u2","content":""}]',
  "{bad", "", "[]",
];
const ATTACHMENTS = [
  '[{"type":"file","name":"a.txt","dataBase64":"QUJD"}]', '[{"type":"image","name":"b","url":"","dataBase64":"","mimeType":"","size":0}]',
  '[{"type":"audio","name":"c","url":"u","mimeType":"a/b","size":"9"}]', "{bad", "{}", "[null]", "",
  ...["QUJ", "QU", "Q", "QU=JD", "Q=UJD", "QU JD", "QU!!JD", "-_8", "+/8", "QUJDR", "QU\u00e9JD", "QU\u0141JD", "A=AA", "====", "ab=c=def", "QUJDRA==x", "QUJD=QUJD", "\u0141\u0141\u0141\u0141"].map(
    (b) => JSON.stringify([{ type: "document", name: "d", dataBase64: b }])),
];

function newTask(id: string) {
  const t: any = {
    id, chatId: pick(CHATS), channelType: pick(["cli", "web"]), title: pick(TEXTS), status: pick(STATUSES),
    prompt: pick(TEXTS), progress: [], createdAt: START + int(1000), updatedAt: START + int(1000),
  };
  const opt = (key: string, value: () => unknown, p = 0.35) => { if (chance(p)) t[key] = value(); };
  opt("conversationId", () => pick(["", "  ", "v1", " v1 "]));
  opt("userId", () => pick(PEOPLE), 0.7);
  opt("goalRootId", () => pick(["g1", "g2"]));
  opt("result", () => pick(TEXTS));
  opt("error", () => pick(TEXTS), 0.2);
  opt("origin", () => pick(["user", "daemon"]), 0.6);
  opt("triggerName", () => pick(["nightly", ""]), 0.2);
  opt("agentId", () => pick(["a1", ""]), 0.2);
  opt("campaignId", () => pick(["camp", ""]), 0.2);
  opt("forceSharedPlanning", () => chance(0.5));
  opt("userContent", () => pick(["hello", "", [{ type: "text", text: "a \ud800" }],
    [{ type: "image", source: { type: "base64", media_type: "image/png", data: "AAAA" } }],
    [{ type: "tool_use", id: "u", name: "n", input: { "2": 1, z: "s", "1": [] } }]]));
  opt("attachments", () => pick([[], [{ type: "file", name: "n", data: [1, 2, 3, 250] }], [{ type: "image", name: "i", url: "https://example.invalid/i", mimeType: "image/png", size: 4 }],
    [{ type: "video", name: "", data: [] }, { type: "audio", name: "a", url: "", mimeType: "", size: 0 }]]));
  opt("completedAt", () => START + int(100), 0.3);
  opt("parentId", () => pick([...IDS.slice(0, 4), ""]), 0.45);
  opt("workspacePolicy", () => "none", 0.15);
  opt("cancelReason", () => pick(["user", "superseded"]), 0.2);
  opt("supervisorMode", () => pick(["off", "auto"]), 0.2);
  return t;
}

function step(): Step {
  const id = pick(IDS), other = pick(IDS), chat = pick(CHATS), person = pick(PEOPLE), project = pick(PROJECTS), kind = pick(KINDS);
  const paths = () => some(["a.cs", "b.cs", "dir/c.cs", "1", "0"], 3);
  const makers: Array<() => Step> = [
    () => ["save", newTask(id)], () => ["save", newTask(id)], () => ["save", newTask(id)], () => ["save", newTask(id)],
    () => ["load", id], () => ["load", id],
    () => ["cancel", id, pick([null, "user", "superseded"])], () => ["supersede", id],
    () => ["status", id, pick(STATUSES)],
    () => ["result", id, pick(TEXTS)], () => ["result", id, pick(TEXTS)], () => ["error", id, pick(TEXTS)], () => ["error", id, pick(TEXTS)],
    () => ["blocked", id, pick(TEXTS)], () => ["goalRoot", id, pick(["g1", "g2", ""])],
    () => ["verification", id, pick(VERDICTS)], () => ["progress", id, pick(TEXTS)], () => ["progress", id, pick(TEXTS)], () => ["touch", id],
    () => ["executing"], () => ["byChat", chat, pick([null, 0, 1, 2, -1])],
    () => ["open", pick(["cli", "web"]), person, pick([chat, "v1"]), NOTICES[0], NOTICES[1]],
    () => ["active", chat], () => ["recoverable", pick([null, 1, 3])], () => ["incomplete", pick([null, true, false])],
    () => ["prune", pick([0, 500, DAY]), pick([0, 1, 2]), pick([null, START + 5000])],
    () => ["retain", START + int(1000)], () => ["byRoot", pick(["g1", "g2"])], () => ["descendant", id],
    () => ["contains", id, other], () => ["userChat"], () => ["rootId", id], () => ["stopped", id], () => ["live", id],
    () => ["isTask", id], () => ["note", id, person], () => ["note", id, person], () => ["inherit", id, other],
    () => ["join", id, other, person], () => ["lineageOf", id], () => ["read", id],
    () => ["setClosed", id, pick(["open", "refused", "unanswered", null])],
    () => ["update", id, {
      ...(chance(0.5) ? { changed: paths() } : {}), ...(chance(0.3) ? { deleted: paths() } : {}), ...(chance(0.3) ? { created: paths() } : {}),
      ...(chance(0.4) ? { windows: int(3) } : {}), ...(chance(0.4) ? { trusted: [[kind, int(5)]] } : {}),
      ...(chance(0.4) ? { own: some(["a.cs", "1", "0", "z"], 2).map((p) => [p, pick(["h1", "h2"])]) } : {}),
    }],
    () => ["streak", project, person, kind], () => ["forget", project, person, kind],
    () => ["use", pick([null, id]), project, person, kind, chance(0.5), paths()],
    () => ["use", id, project, person, kind, chance(0.6), paths()],
    () => ["keep", project, person, kind, paths()], () => ["settle", id, pick(["completed", "failed"])],
    () => ["undone", project, paths()], () => ["trustOf", person], () => ["reset", person],
    () => ["now", START + int(3) * DAY + int(1000)],
  ];
  return pick(makers)();
}

for (let i = 0; i < 40; i++) {
  const steps: Step[] = [["init"]];
  for (let s = 0; s < 90; s++) steps.push(step());
  steps.push(["incomplete", null], ["byChat", "c1", 100], ["byChat", "c2", 100], ["trustOf", "ann"], ["dump"]);
  session(`random ${i}`, steps);
}

const base = (id: string, extra: object = {}) => ({ id, chatId: "c1", channelType: "cli", title: "t", status: "blocked", prompt: "p", progress: [], createdAt: 1, updatedAt: 1, ...extra });

// Stored JSON of every shape.
const odd: Step[] = [["init"], ["save", base("t1")]];
const lit = (s: string) => `'${s.replaceAll("'", "''")}'`;
for (const v of VERDICTS) odd.push(["sql", `UPDATE tasks SET verification_json = ${lit(v)}`], ["load", "t1"]);
for (const v of CONTENTS) odd.push(["sql", `UPDATE tasks SET user_content_json = ${lit(v)}`], ["load", "t1"]);
for (const v of ATTACHMENTS) odd.push(["sql", `UPDATE tasks SET attachments_json = ${lit(v)}`], ["load", "t1"]);
session("stored json", odd);

// Stored ledgers with keys of their own, odd shapes and no JSON at all.
const ledgers: Step[] = [["init"]];
for (const l of ['{"zzz":1,"own":{"a":"h"},"changed":["x"]}', '{"trusted":{"other":2,"large-change":1},"windows":2,"extra":{"b":[1]}}', "5", "null", '"ab"', "[1,2]", "", "{bad", "{}"]) {
  ledgers.push(["sql", `INSERT OR REPLACE INTO chat_lineage (root, closed, ledger) VALUES ('r', '', ${lit(l)})`], ["read", "r"],
    ["update", "r", {}], ["dump"],
    ["sql", `INSERT OR REPLACE INTO chat_lineage (root, ledger) VALUES ('r', ${lit(l)})`],
    ["update", "r", { windows: 1, trusted: [["unkept-delete", 2]], own: [["b", "h2"]], changed: ["y"] }], ["read", "r"], ["dump"]);
}
session("ledgers", ledgers);

// Settling: earlier attempts, counts by trust, stored paths that are no list.
const settle: Step[] = [["init"]];
for (const [id, status] of [["t1", "blocked"], ["t2", "failed"], ["t3", "completed"], ["t4", "executing"]]) settle.push(["save", base(id!, { status })], ["note", id, "ann"]);
settle.push(["join", "t2", "t1", "ann"], ["join", "t3", "t1", "ann"], ["join", "t4", "t1", "ann"]);
for (const id of ["t1", "t2", "t3", "t4"]) {
  settle.push(["use", id, "/p/one", "ann", "large-change", false, ["a", "b"]], ["use", id, "/p/one", "ann", "unkept-delete", false, ["a"]], ["use", id, "/p/one", "ann", "unkept-overwrite", true, []]);
}
settle.push(["settle", "t4", "completed"], ["trustOf", "ann"], ["dump"], ["settle", "t3", "failed"], ["trustOf", "ann"], ["dump"]);
for (const paths of ['"abc"', "{}", '{"length":4}', "7", "null", "{bad"]) {
  settle.push(["sql", `INSERT INTO chat_task_use VALUES ('t4', '/p/one', 'ann', 'large-change', 0, ${lit(paths)})`], ["settle", "t4", "completed"], ["dump"]);
}
settle.push(["sql", "INSERT INTO chat_task_use VALUES ('t4', '/p', 'ann', 'unknown-kind', 0, '[1]')"], ["settle", "t4", "completed"],
  ["update", "t1", { windows: 1 }], ["result", "t4", "r"], ["use", "t4", "/p/one", "ann", "large-change", false, ["q"]], ["result", "t4", "r"]);
session("settle", settle);

// Before initialize, after close, twice.
session("unopened", [["load", "t1"], ["save", base("t1")], ["close"], ["executing"], ["prune", 1, 1, null], ["init"], ["save", base("t1")], ["save", base("t1")], ["note", "t1", "ann"], ["close"], ["close"], ["load", "t1"], ["retain", 0], ["isTask", "t1"], ["note", "t9", "bo"], ["lineageOf", "t9"], ["init"], ["load", "t1"], ["note", "t1", "bo"], ["lineageOf", "t1"], ["dump"]]);
session("legacy tasks", [["dump"], ["init"], ["load", "t1"], ["incomplete", null], ["save", base("t3", { parentId: "t1", userContent: "c" })], ["result", "t2", "r"], ["prune", 1, 1, null], ["dump"]], "legacy-tasks.db");
session("legacy without parent", [["init"], ["load", "t1"], ["executing"], ["save", base("t3")], ["isTask", "t1"], ["close"], ["load", "t1"], ["dump"]], "legacy-noparent.db");

// The open question of a conversation, and stops deep in a lineage.
const asks: Step[] = [["init"]];
const ask = (id: string, extra: object) => asks.push(["save", base(id, { userId: "ann", origin: "user", result: "x NEEDS APPROVAL y", completedAt: 5, ...extra })]);
ask("t1", {});
asks.push(["open", "cli", "ann", "c1", "NEEDS APPROVAL", "ASK"], ["userChat"]);
ask("t2", { conversationId: "  v1 ", result: "ASK", completedAt: 9 });
ask("t3", { conversationId: "   ", result: "ASK", completedAt: 5 });
asks.push(["open", "cli", "ann", "v1", "NEEDS APPROVAL", "ASK"], ["open", "cli", "ann", "c1", "NEEDS APPROVAL", "ASK"], ["open", "cli", "bo", "c1", "ASK", "ASK"]);
ask("t4", { parentId: "t3", status: "cancelled", cancelReason: "user" });
ask("t5", { parentId: "t4", status: "completed" });
ask("t6", { parentId: "t2", campaignId: "camp" });
asks.push(["open", "cli", "ann", "c1", "NEEDS APPROVAL", "ASK"], ["open", "cli", "ann", "v1", "NEEDS APPROVAL", "ASK"],
  ["stopped", "t3"], ["stopped", "t1"], ["stopped", "t5"], ["contains", "t3", "t5"], ["contains", "t5", "t3"], ["contains", "t3", "t3"], ["live", "t3"], ["rootId", "t5"], ["descendant", "t3"], ["retain", 0], ["dump"]);
session("open questions and stops", asks);

// JSON kept in a blob, attachment data that is no string, and a `yes` that is no number.
const blob = (s: string) => `x'${Buffer.from(s).toString("hex")}'`;
const columns: Step[] = [["init"], ["save", base("t1")], ["note", "t1", "ann"]];
for (const [column, texts] of [
  ["user_content_json", ['"in a blob"', "", "{bad"]],
  ["attachments_json", ['[{"type":"file","name":"n","dataBase64":"QUJD"}]', ""]],
  ["verification_json", ['{"testsGreen":true,"detail":"d"}', ""]],
] as const) for (const t of texts) columns.push(["sql", `UPDATE tasks SET ${column} = ${blob(t)}`], ["load", "t1"]);
for (const data of [5, true, 0, false, null, {}, [], [65, 300, -1, "7", "x", 1.9, null, true], { type: "Buffer", data: [1, 2] }, { type: "Buffer" }, { type: "other", data: [1] }, [[7], [true], ["9"], [[["3"]]], [], [null], [1, 2]]])
  columns.push(["sql", `UPDATE tasks SET attachments_json = ${lit(JSON.stringify([{ type: "file", name: "n", dataBase64: data }]))}`], ["load", "t1"]);
for (const l of ['{"changed":["x"],"windows":2,"extra":1}', "", "{bad"]) columns.push(
  ["sql", `INSERT OR REPLACE INTO chat_lineage (root, ledger) VALUES ('r', ${blob(l)})`], ["read", "r"], ["update", "r", { windows: 1 }], ["read", "r"], ["dump"]);
for (const yes of ["'x'", "''", "x''", "0.5", "-1"]) columns.push(["sql", `INSERT INTO chat_task_use VALUES ('t1', '/p', 'ann', 'large-change', ${yes}, '["a"]')`], ["settle", "t1", "completed"], ["trustOf", "ann"]);
for (const paths of ['["a","b"]', ""]) columns.push(["sql", `INSERT INTO chat_task_use VALUES ('t1', '/p', 'ann', 'large-change', 0, ${blob(paths)})`], ["settle", "t1", "completed"]);
session("other column types", columns);

record.write();

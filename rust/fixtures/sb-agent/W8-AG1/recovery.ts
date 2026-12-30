// The checkpoint writers and the resume, /retry, the clarification review, the bootstrap.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { TaskCheckpointStore } from "../../../../src/tasks/task-checkpoint-store.js";
import { UserProfileStore } from "../../../../src/memory/unified/user-profile-store.js";
import { DMPolicy } from "../../../../src/security/dm-policy.js";
import { noteReplayedRun } from "../../../../src/tasks/checkpoint-replay.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { isInstallConsent } from "../../../../src/agents/orchestrator.js";
import { build, channel, logs } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 3 });
const rec = recorder("W8-AG1-recovery");

const folder = () => mkdtempSync(join(tmpdir(), "ag1-"));
const rows = (path: string) => {
  const db = new Database(path, { readonly: true });
  const out = db.prepare("SELECT * FROM task_checkpoints ORDER BY task_id").all();
  db.close();
  return out;
};

const who = { userId: "u-1", channelType: "web", conversationId: "conv-1" };
const WRITES: Array<[string, any]> = [
  ["budget", { op: "budget", p: { taskId: "t1", chatId: "c1", ...who, lastUserMessage: "do it 😀", used: 900, budget: 1000, touchedFiles: ["a.cs", "b.cs"] } }],
  ["budget without owner", { op: "budget", p: { taskId: "t2", chatId: "c1", userId: "", channelType: "", lastUserMessage: "", used: 1, budget: 2 } }],
  ["budget with no cap", { op: "budget", p: { taskId: "t3", chatId: "c1", lastUserMessage: "x", used: 5, budget: { $js: "Infinity" } } }],
  ["budget with many files", { op: "budget", p: { taskId: "t4", chatId: "c1", lastUserMessage: "x", used: 0, budget: -1, touchedFiles: Array.from({ length: 130 }, (_, i) => `f${i}.cs`) } }],
  ["rolling", { op: "rolling", p: { taskId: "t5", chatId: "c2", ...who, lastUserMessage: "keep going", epoch: 3, touchedFiles: ["z.cs"] } }],
  ["rolling bare", { op: "rolling", p: { taskId: "t6", chatId: "c2", lastUserMessage: "keep going", epoch: 1 } }],
];
const number = (v: any) => (v && typeof v === "object" && v.$js === "Infinity" ? Infinity : v);

await rec.caseAsync("writers", "writers", { writes: WRITES.map(([, w]) => w) }, async () => {
  const path = join(folder(), "checkpoints.db");
  const store = new TaskCheckpointStore(path);
  store.initialize();
  const o = build();
  await o.saveRollingCheckpoint(WRITES[4]![1].p); // no store yet: nothing is written
  o.setTaskCheckpointStore(store);
  logs();
  for (const [, w] of WRITES) {
    const p = { ...w.p, budget: number(w.p.budget) };
    if (w.op === "budget") await o.saveBudgetExceededCheckpoint(p);
    else await o.saveRollingCheckpoint(p);
  }
  const written = rows(path);
  store.close();
  await o.saveRollingCheckpoint(WRITES[4]![1].p);
  return { rows: written, logs: logs().filter((l) => l.startsWith("warn")) };
});

const cp = (extra: Record<string, unknown> = {}) => ({
  taskId: "task-9", chatId: "chat-1", timestamp: 1_799_000_000_000, stage: "budget_exceeded", lastUserMessage: "finish the tower", touchedFiles: ["a.cs"], ...extra,
});
const RESUMES: Array<[string, any]> = [
  ["no store", { noStore: true }],
  ["nothing", { saved: [] }],
  ["by task id", { saved: [cp({ ...who }), cp({ taskId: "task-10", timestamp: 1_799_100_000_000, lastUserMessage: "newer" })], taskId: "task-9", userId: "u-1" }],
  ["latest", { saved: [cp(), cp({ taskId: "task-10", timestamp: 1_799_100_000_000, lastUserMessage: "newer" })] }],
  ["unknown task id", { saved: [cp()], taskId: "nope" }],
  ["foreign chat", { saved: [cp({ chatId: "chat-2" })], taskId: "task-9" }],
  ["foreign user", { saved: [cp({ userId: "u-2" })], userId: "u-1" }],
  ["legacy row with a user", { saved: [cp()], userId: "u-1" }],
  ["owned row, no caller", { saved: [cp({ userId: "u-2" })] }],
  ["blank message", { saved: [cp({ lastUserMessage: "  \n " })] }],
  ["long message", { saved: [cp({ lastUserMessage: "  " + "y".repeat(79) + "😀".repeat(5) })] }],
  ["eighty", { saved: [cp({ lastUserMessage: "y".repeat(80) })] }],
  ["last seen routing", { saved: [cp()], routing: { channelType: "telegram", userId: "u-7", conversationId: "conv-7" } }],
  ["row routing wins", { saved: [cp({ channelType: "discord" })], routing: { channelType: "telegram", userId: "u-7", conversationId: "conv-7" }, userId: "u-3" }],
  ["handle completes", { saved: [cp({ ...who })], handle: "complete" }],
  ["handle fails", { saved: [cp({ ...who })], handle: "throw" }],
  ["handle fails, newer saved", { saved: [cp()], handle: "throw and save" }],
  ["twice at once", { saved: [cp()], twice: true }],
  ["send fails", { saved: [cp()], sendFails: true }],
  ["unlimited budget", { saved: [cp()], budget: -1 }],
  ["half a thousand", { saved: [cp()], budget: 1500 }],
];

for (const [name, input] of RESUMES) {
  await rec.caseAsync(`resume ${name}`, "resume", input, async () => {
    const path = join(folder(), "checkpoints.db");
    const store = new TaskCheckpointStore(path);
    store.initialize();
    for (const row of input.saved ?? []) await store.save(row);
    const sent: unknown[] = [];
    const handled: unknown[] = [];
    const ch = channel(sent);
    if (input.sendFails) ch.sendMarkdown = async () => { throw new Error("channel gone"); };
    const o = build({ channel: ch });
    if (!input.noStore) o.setTaskCheckpointStore(store);
    if (input.routing) o.rememberRouting("chat-1", input.routing);
    if (input.budget !== undefined) o.setUnifiedBudgetManager({ getConfig: () => ({ interactiveTokenBudget: input.budget }), onConfigUpdated: () => () => {} });
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    o.handleMessage = async (m: any) => {
      const { timestamp, ...rest } = m;
      handled.push(rest);
      if (input.twice) await gate;
      if (input.handle === "throw and save") await store.save(cp({ taskId: "task-9", lastUserMessage: "saved by the run", timestamp: Date.now() + 5 }));
      if (input.handle === "complete") return noteReplayedRun(true);
      if (input.handle) throw new Error("the run broke");
    };
    logs();
    const options = { ...(input.taskId ? { taskId: input.taskId } : {}), ...(input.userId ? { userId: input.userId } : {}) };
    const first = await o.continueFromCheckpoint("chat-1", options);
    const second = input.twice ? await o.continueFromCheckpoint("chat-1", options) : undefined;
    release();
    const carried = first.status === "resumed" ? await first.carried : null;
    const third = input.twice ? await o.continueFromCheckpoint("chat-1", options) : undefined;
    if (third?.status === "resumed") await third.carried;
    const left = rows(path);
    store.close();
    const slim = (r: any) => (r ? { status: r.status, reason: r.reason ?? null } : null);
    return { first: slim(first), second: slim(second), third: slim(third), carried, handled, sent, rows: left, logs: logs().filter((l) => /^(warn|error)/.test(l)) };
  });
}

const task = (extra: Record<string, unknown> = {}) => ({ id: "task-1", status: "blocked", chatId: "chat-1", channelType: "web", conversationId: "conv-1", userId: "u-1", prompt: "  build it  ", ...extra });
const RETRIES: Array<[string, any]> = [
  ["no manager", { noManager: true }],
  ["unknown", { task: null }],
  ["running", { task: task({ status: "executing" }) }],
  ["other user", { task: task(), userId: "u-2" }],
  ["own user", { task: task(), userId: "u-1" }],
  ["no caller", { task: task() }],
  ["no owner", { task: task({ userId: "" }), userId: "u-5" }],
  ["no owner, no caller", { task: task({ userId: undefined }) }],
  ["blank prompt", { task: task({ prompt: "   " }) }],
  ["no prompt", { task: task({ prompt: undefined }) }],
  ["fail throws", { task: task(), failThrows: "row locked" }],
  ["handle rejects", { task: task(), handleRejects: true }],
];
for (const [name, input] of RETRIES) {
  await rec.caseAsync(`retry ${name}`, "retry", input, async () => {
    const calls: unknown[] = [];
    const o = build();
    if (!input.noManager) {
      o.setTaskManager({
        getStatus: (id: string) => { calls.push(["getStatus", id]); return input.task ?? undefined; },
        fail: (id: string, reason: string) => { calls.push(["fail", id, reason]); if (input.failThrows) throw new Error(input.failThrows); },
      });
    }
    let ran!: () => void;
    const done = new Promise<void>((r) => (ran = r));
    o.handleMessage = async (m: any) => {
      const { timestamp, ...rest } = m;
      calls.push(["handle", rest]);
      if (input.handleRejects) throw new Error("the run broke");
      ran();
    };
    // The run is not awaited: what it throws reaches the process.
    if (input.handleRejects) process.once("unhandledRejection", (error: any) => { calls.push(["unhandled", error.message]); ran(); });
    const result = await o.resubmitBlockedTask("task-1", input.userId ? { userId: input.userId } : undefined);
    if (result.status === "submitted") await done;
    return { result: { status: result.status, reason: result.reason ?? null }, calls };
  });
}

const BOOTSTRAPS: Array<[string, any]> = [
  ["plain", { language: "en" }],
  ["unknown language", { language: "xx" }],
  ["autonomy forever", { language: "tr", autonomy: { enabled: true } }],
  ["autonomy hours", { language: "de", autonomy: { enabled: true, hours: 2 } }],
  ["autonomy zero hours", { language: "ja", autonomy: { enabled: true, hours: 0 } }],
  ["autonomy off", { language: "ko", autonomy: { enabled: false, hours: 4 } }],
];
for (const [name, input] of BOOTSTRAPS) {
  await rec.caseAsync(`bootstrap ${name}`, "bootstrap", input, async () => {
    const db = new Database(":memory:");
    const profiles = new UserProfileStore(db);
    const policy = new DMPolicy(channel());
    const sent: unknown[] = [];
    const o = build({ userProfileStore: profiles, dmPolicy: policy, channel: channel(sent) });
    const context = { chatId: "chat-1", profileId: "profile-1" };
    await o.deliverPostSetupBootstrap(context, input);
    await o.deliverPostSetupBootstrap(context, input);
    const session = o.sessionManager.getOrCreateSession("chat-1");
    const profile = profiles.getProfile("profile-1");
    db.close();
    return {
      sent,
      session: { delivered: session.postSetupBootstrapDelivered, profileKey: session.profileKey, scope: session.conversationScope, mixed: session.mixedParticipants, messages: session.messages.length },
      autonomous: profile?.preferences?.autonomousMode ?? null,
      expires: profile?.preferences?.autonomousExpiresAt ?? null,
      active: policy.isAutonomousActive("chat-1", "profile-1"),
    };
  });
}

const CONSENT = [
  "evet", "Evet, kur", "  yes", "YES please", "kur", "kurulsun", "yesterday", "eyes", "okur", "no", "", "yes1", "yes_", "yes!", "evet.", "\u00a0yes", "\nkur", "\u212Aur", "ye\u017F", "yes\u0130", "evet😀", "yesé", "yes\u0663", "no, yes",
];
rec.case("consent", "consent", { texts: CONSENT }, () => CONSENT.map((t) => isInstallConsent(t)));

const REASONS = [null, "", "anything else", "budget-exhausted:tokens", "budget-exhausted:usd", "provider-stall", "verdict-stop:loop-detected", "ask_user"];
const HEALTH: Array<[string, string[]]> = [
  ["no failures", []],
  ["quota down", ["429 You exceeded your current quota", "429 quota", "429 quota", "429 quota", "429 quota", "429 quota"]],
  ["down for another cause", ["fetch failed", "fetch failed", "fetch failed", "fetch failed", "fetch failed", "fetch failed"]],
  ["one quota failure", ["usage limit reached"]],
];
for (const [name, failures] of HEALTH) {
  rec.case(`terminal ${name}`, "terminal", { failures, reasons: REASONS }, () => {
    ProviderHealthRegistry.resetInstance();
    for (const f of failures) ProviderHealthRegistry.getInstance().recordFailure("mock", f);
    const o = build();
    return REASONS.flatMap((reason) => [null, "completed", "failed", "blocked"].map((status) => o.mapTerminalReasonToMessageKey(reason ?? undefined, status ?? undefined) ?? null));
  });
}

rec.write();

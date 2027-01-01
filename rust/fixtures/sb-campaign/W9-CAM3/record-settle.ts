import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
// Records CampaignManager (campaign-manager.ts) whole: every part is the original's own. A fake
// task system, planner, messenger, compiler, builder, suite and player, a real campaign store and
// a clock that only the scenario moves. After each step: what was called, and the stored rows.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { StyleAnalysis } from "../../../../src/agents/style/style-analysis.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";
// One run id sequence for each scenario.
let runs = 0;
// The project lock's token is not a run id.
crypto.randomUUID = () => (new Error().stack?.includes("project-write-lock") ? "lock" : `run-${++runs}`) as ReturnType<typeof crypto.randomUUID>;
syncBuiltinESMExports();

const T0 = 1_800_000_000_000;
let now = T0;
let seq = 0;
let timers: { id: number; due: number; run: () => void }[] = [];
const realImmediate = setImmediate;
Date.now = () => now;
(globalThis as any).setTimeout = (run: () => void, ms = 0) => {
  const delay = ms > 2_147_483_647 || !(ms >= 1) ? 1 : Math.trunc(ms);
  const timer = { id: ++seq, due: now + delay, run };
  timers.push(timer);
  return { unref() {}, ref() {}, id: timer.id };
};
(globalThis as any).clearTimeout = (handle: any) => {
  timers = timers.filter((t) => t.id !== handle?.id);
};
// Until nothing is left to run, no file is still being read and no child still runs.
const pipes = () => process.getActiveResourcesInfo().filter((kind) => kind === "PipeWrap").length;
const pipesAtRest = pipes();
const drain = async () => {
  for (let quiet = 0; quiet < 5; quiet++) {
    await new Promise((r) => realImmediate(r));
    if (process.getActiveResourcesInfo().some((kind) => /^(FSReq|FileHandle|ProcessWrap)/.test(kind)) || pipes() > pipesAtRest) quiet = -1;
  }
};
// What the original imports when it first needs it is read before the first case.
await import("../../../../src/common/project-write-lock.js");
const advance = async (ms: number) => {
  const target = now + ms;
  for (;;) {
    const next = timers.filter((t) => t.due <= target).sort((a, b) => a.due - b.due || a.id - b.id)[0];
    if (!next) break;
    timers = timers.filter((t) => t !== next);
    now = next.due;
    next.run();
    await drain();
  }
  now = target;
};

// A write refused inside an event listener is a rejection nobody awaits: the kill, not an error.
process.on("unhandledRejection", () => {});
const scenarios = JSON.parse(readFixtureText((globalThis as any).cam3Scenarios ?? join(dirname(fileURLToPath(import.meta.url)), (globalThis as any).cam3Held ? "held-out-scenarios.json" : "settle-scenarios.json")));
const record = recorder(`sb-campaign/W9-CAM3 (${(globalThis as any).cam3Held ? "held out" : "settle"})`);

async function play(scenario: any): Promise<unknown[]> {
  now = T0;
  timers = [];
  Math.random = random(7);
  runs = 0;
  ProviderHealthRegistry.resetInstance();
  const root = mkdtempSync(join(tmpdir(), "cam3-"));
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  const dbPath = join(root, "campaigns.db");
  const storage = new CampaignStorage(dbPath);
  const side = new Database(dbPath);
  let log: unknown[] = [];
  const script: any = { named: {}, ledgerNote: null, amend: null, submitRuns: true, ladder: null, planError: null, newest: null, persisted: "docs/GDD.md" };
  let held: any = null;
  let onTell: { contains: string; sql: string; task?: [string, any] } | null = null;
  const tasks = new Map<string, any>();
  const setTask = (id: string, patch: any) => tasks.set(id, { id, chatId: "c1", prompt: "sprint", createdAt: now, progress: [], ...tasks.get(id), updatedAt: now, ...patch });
  let nextTask = 0;
  const chain = (id: string) => {
    let tip = tasks.get(id);
    if (!tip) return null;
    for (;;) {
      const child = [...tasks.values()].filter((t) => t.parentId === tip.id).at(-1);
      if (!child) return tip;
      tip = child;
    }
  };
  const listeners: [string, (...args: string[]) => void][] = [];
  const taskManager: any = {
    on(event: string, listener: (...args: string[]) => void) {
      log.push(["on", event]);
      listeners.push([event, listener]);
    },
    off(event: string, listener: unknown) {
      log.push(["off", event]);
      const at = listeners.findIndex(([e, l]) => e === event && l === listener);
      if (at >= 0) listeners.splice(at, 1);
    },
    submit(chatId: string, channelType: string, prompt: string, options: any) {
      const task: any = { id: `t${++nextTask}`, chatId, status: "pending", prompt, createdAt: now, progress: [] };
      if (scenario.options.lineage && options?.parentId) task.parentId = options.parentId;
      tasks.set(task.id, task);
      log.push(["submit", task.id, chatId, channelType, prompt, options?.campaignId ?? null, options?.userId ?? null, ...(scenario.options.lineage ? [options?.parentId ?? null, options?.conversationId ?? null] : [])]);
      return task;
    },
    getStatus: (id: string) => tasks.get(id) ?? null,
    findLatestLineageTask: (id: string) => chain(id),
    findLineageRootId(id: string) {
      let task = tasks.get(id);
      while (task?.parentId && tasks.get(task.parentId)) task = tasks.get(task.parentId);
      return task?.id ?? null;
    },
    isInLineage(rootId: string, id: string) {
      let task = tasks.get(id);
      while (task && task.id !== rootId) task = tasks.get(task.parentId);
      return !!task;
    },
    retryTask(id: string) {
      if (script.retry === undefined) return null;
      log.push(["retry", id]);
      const task = { ...tasks.get(id), id: script.retry, status: "pending", parentId: id, createdAt: now, result: undefined, error: undefined };
      tasks.set(task.id, task);
      return task;
    },
    priorProgressSummary: () => script.progress ?? "",
    lineageHasDeliberateStop: (id: string) => tasks.get(id)?.deliberate === true,
    listLiveInLineage: (id: string) => [...tasks.values()].filter((t) => (t.id === id || t.parentId === id) && !["completed", "cancelled", "failed"].includes(t.status)),
    listTasks: (chatId: string) => [...tasks.values()].filter((t) => t.chatId === chatId).reverse(),
    cancel(id: string, options?: { reason?: string }) {
      log.push(["cancel", id, options?.reason ?? null]);
      const task = tasks.get(id);
      if (task) task.status = "cancelled";
      return !!task;
    },
    resumeTask(id: string) {
      log.push(["resumeTask", id]);
      return script.refuseResume ? null : tasks.get(id);
    },
  };
  // The methods a scenario names in "throws" throw, as a task store that cannot be read does:
  // each time, or with "name#2" the second time since a "set".
  let calls: Record<string, number> = {};
  for (const [name, call] of Object.entries<any>(taskManager)) {
    taskManager[name] = (...args: unknown[]) => {
      calls[name] = (calls[name] ?? 0) + 1;
      if (script.throws?.includes(name) || script.throws?.includes(`${name}#${calls[name]}`)) throw new Error(`${name} is down`);
      const answer = call(...args);
      // A copy, as the task store reads each row anew.
      return answer && typeof answer === "object" ? structuredClone(answer) : answer;
    };
  }
  const ladderOf = (all: any[]) => all.map((m) => [m.title, m.status ?? null, m.coverageGap ?? null, m.coverageClosed ?? null]);
  const planner: any = {
    async auditCoverage(text: string, milestones: any[], identity: any) {
      if (script.audit === undefined) throw new Error("not scripted");
      log.push(["audit", text, ladderOf(milestones), identity.gddSha256 ?? null, identity.gddRevision ?? null, identity.treeRevision ?? null]);
      moved("audit");
      const said = Array.isArray(script.audit[0]) ? (script.audit.length > 1 ? script.audit.shift() : script.audit[0]) : script.audit;
      if (said.throws) throw new Error(said.throws);
      return [...said];
    },
    async resolveCoverageGaps(text: string, asked: string[], milestones: any[], options: any) {
      if (script.resolve === undefined) throw new Error("not scripted");
      log.push(["resolve", text, asked, ladderOf(milestones), options?.revision ?? null]);
      if (script.resolve.throws) throw new Error(script.resolve.throws);
      return script.resolve.all === "closed" ? { closed: [...asked], open: [], unasked: [] } : { closed: [], open: [...asked], unasked: [] };
    },
    ...((globalThis as any).cam3Held ? { complete: async () => "" } : {}),
    async planMilestones(text: string, path?: string, note?: string, opts?: { scopeGate?: string }) {
      log.push(["plan", text, path ?? null, note ?? null, opts?.scopeGate ?? null]);
      if (script.planError) throw new Error(script.planError);
      return structuredClone(script.ladder);
    },
  };
  const messenger = async (chatId: string, markdown: string) => {
    log.push(["tell", chatId, markdown]);
    if (onTell && markdown.includes(onTell.contains)) {
      side.exec(onTell.sql);
      if (onTell.task) setTask(...onTell.task);
      onTell = null;
    }
    if (script.tellFails) throw new Error("channel down");
  };
  // A call that waits on a timer: the clock moves to each due timer until the call ends.
  const running = async (call: Promise<unknown>) => {
    let ended = false;
    void call.then(() => (ended = true), () => (ended = true));
    await drain();
    while (!ended) {
      const next = [...timers].sort((a, b) => a.due - b.due || a.id - b.id)[0];
      if (!next) break;
      await advance(next.due - now);
    }
    await call;
  };
  // Every file the scenario or a fake writes carries the scenario's own clock.
  const write = (path: string, text: string | Buffer) => {
    const at = join(project, path);
    mkdirSync(dirname(at), { recursive: true });
    writeFileSync(at, typeof text === "string" ? text.split("{now}").join(new Date(now).toISOString()) : text);
    utimesSync(at, now / 1000, now / 1000);
  };
  // The project's repository: a commit carries the scenario's clock, and its name is masked.
  const revisions: string[] = [];
  const git = (...args: string[]) => {
    const at = `${Math.floor(now / 1000)} +0000`;
    const run = (all: string[]) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", ...all], {
      cwd: project, encoding: "utf8", env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_DATE: at, GIT_COMMITTER_DATE: at },
    });
    run(args);
    if (args.includes("commit")) revisions.push(run(["rev-parse", "HEAD"]).trim());
  };
  // "commitOn": a call during which the project moves on.
  const moved = (call: string) => {
    if (script.commitOn === call) git("commit", "--allow-empty", "-qm", "moved");
  };
  const refuse = async () => { throw new Error("not scripted"); };
  const unscripted = { write: refuse, revise: refuse };
  const make = () => {
    const manager: any = new CampaignManager({
      storage, planner, taskManager, messenger, projectRoot: project,
      ...Object.fromEntries(Object.entries(scenario.options).filter(([k]) => !["author", "suite", "style", "compile", "builder", "playmode", "player", "lineage", "vision", "reviewer", "attach", "installer"].includes(k))),
      ...(scenario.options.compile ? { verifyCompile: async (_root: string, runId?: string) => { log.push(["compile", runId ?? null]); return script.compile ?? { ok: true, ran: true }; } } : {}),
      ...(scenario.options.builder ? { buildPlayer: async (_root: string, target?: string, runId?: string) => {
        log.push(["build", target ?? null, runId ?? null]);
        const answer = script.build?.byTarget?.[target ?? "none"] ?? script.build ?? { ran: false, detail: "no module" };
        if (answer.throws) throw new Error(answer.throws);
        if (answer.artifactPath) write(answer.artifactPath, "player bytes");
        return { ...answer, ...(answer.artifactPath ? { artifactPath: join(project, answer.artifactPath) } : {}) };
      } } : {}),
      ...(scenario.options.playmode ? { runPlaymodeSuite: async (_root: string, runId?: string) => {
        log.push(["playmode", runId ?? null]);
        if (script.playmode?.throws) throw new Error(script.playmode.throws);
        if (script.playmode?.record) write("Recordings/tests/playmode-last.json", JSON.stringify({ ...script.playmode.record, runId }));
        return script.playmode?.detail ? { detail: script.playmode.detail } : undefined;
      } } : {}),
      ...(scenario.options.player ? { runPlayer: async (_root: string, artifact: string, _spec: unknown, dispatch?: { runId?: string }) => {
        log.push(["play", artifact, dispatch?.runId ?? null]);
        moved("play");
        const said = script.player?.byArtifact?.[basename(artifact)] ?? script.player;
        if (said?.throws) throw new Error(said.throws);
        if (said?.verdict) write("Recordings/player-playthrough/playthrough-verdict.json", JSON.stringify(said.verdict));
        return undefined;
      } } : {}),
      ...(scenario.options.vision ? { visionProvider: { name: "eye", provider: { name: "eye", capabilities: {}, chat: async () => {
        log.push(["look"]);
        if (script.vision?.throws) throw new Error(script.vision.throws);
        return { text: script.vision?.text ?? "", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
      } } as any } } : {}),
      ...(scenario.options.reviewer ? { independentReviewer: async ({ prompt }: { prompt: string }) => {
        log.push(["review", prompt]);
        if (script.review?.throws) throw new Error(script.review.throws);
        if (script.reviewSql) side.exec(fill(script.reviewSql));
        moved("review");
        return structuredClone(script.review ?? { ok: true, model: "reader", text: "VERDICT: READY", ms: 5 });
      } } : {}),
      ...(scenario.options.attach ? { attach: async (chatId: string, file: any) => {
        log.push(["attached", chatId, file.type, file.name, file.url, file.mimeType ?? null, file.size ?? null]);
      } } : {}),
      ...(scenario.options.installer ? { deviceInstaller: { namesADevice: false, install: async (_root: string, artifact: string, platform: string, runId: string) => {
        log.push(["install", artifact, platform, runId]);
        const said = script.install?.[platform];
        if (said === undefined) throw new Error("no device answers");
        return structuredClone(said);
      }, ...(scenario.options.installer === "simulator" ? { simulatorExport: () => script.simulator?.unavailable ? { unavailable: script.simulator.unavailable } : { build: async (runId: string) => {
        log.push(["simulator", runId]);
        if (script.simulator.throws) throw new Error(script.simulator.throws);
        return structuredClone(script.simulator);
      } } } : {}) } } : {}),
      ...(scenario.options.author ? { acceptanceAuthor: { describe: () => scenario.options.author, ...unscripted } as any } : {}),
      ...(scenario.options.suite ? { runAcceptanceSuite: (async () => ({})) as any } : {}),
      ...(scenario.options.style ? { styleAnalysis: new StyleAnalysis(undefined) } : {}),
    });
    manager.projectHistory = (input: any) => {
      log.push(["history", input.kind, input.summary, input.owner?.userId ?? null, input.version ?? null, input.payload ?? null, input.dedupeKey ?? null]);
      if (script.historyFails) throw new Error("history is down");
    };
    return manager;
  };
  let manager = make();
  const message = (chatId: string, userId: string, text: string, more: object = {}) => ({ channelType: "telegram", chatId, userId, text, timestamp: new Date(now), ...more });
  // "timeBoxSplitFrom" is written by the original and read by nothing: the port leaves it out.
  const rows = () => (side.prepare("SELECT * FROM campaigns ORDER BY rowid").all() as any[])
    .map((row) => (row.milestones_json === null ? row : { ...row, milestones_json: row.milestones_json.replace(/"timeBoxSplitFrom":"[^"]*",/g, "") }));
  const packages = () => {
    try {
      return side.prepare("SELECT campaign_id, revision, task_id, campaign_state, document_json FROM delivery_packages ORDER BY rowid").all();
    } catch {
      return []; // the table is made with the first package
    }
  };
  const fill = (s: string) => s.replace(/\{id(\d+)\}/g, (_, n) => (rows() as any[])[Number(n) - 1]?.id ?? "none").replace(/\{@(\d+)\}/g, (_, ms) => String(T0 + Number(ms)));
  const steps: unknown[] = [];
  for (const step of scenario.steps) {
    log = [];
    const [op, a, b, c, d] = step;
    let result: unknown = null;
    try {
      if (op === "msg") {
        result = await manager.tryHandleIncoming(message(a, b, c, d ? { attachments: d.map((x: any) => ({ type: x.type, name: x.name, data: Buffer.from(x.b64, "base64") })) } : {}));
      } else if (op === "attach") manager.attachEvents();
      else if (op === "emit") {
        for (const [event, listener] of [...listeners]) if (event === a) listener(b, c);
      } else if (op === "wiring") result = manager.scopeGateWiring();
      else if (op === "gate") {
        manager.setCommandGate(a === null ? undefined : async (caller: any, command: string, args: string[]) => {
          log.push(["gate", caller.chatId, caller.userId ?? null, caller.channelType ?? null, command, args]);
          if (a === "throws") throw new Error("the gate is down");
          return a;
        });
      } else if (op === "follow") manager.followRequester(message(a, b, "hi", { conversationId: c ?? undefined }));
      else if (op === "answer") result = await manager.tryHandleApproval(a, b);
      else if (op === "link") {
        mkdirSync(dirname(join(project, a)), { recursive: true });
        symlinkSync(b.split("<root>").join(root), join(project, a));
      } else if (op === "selfRevive") {
        const campaign = manager.storage.get(fill(a));
        result = await manager.selfReviveImplementation(campaign, campaign.milestones[campaign.currentMilestone], b, c);
      } else if (op === "resubmitSoon") manager.resubmitSoon(fill(a));
      else if (op === "current") result = manager.generationIsCurrent(manager.storage.get(fill(a)));
      else if (op === "hold") held = manager.storage.get(fill(a));
      else if (op === "save") {
        // The copy taken by "hold", written after whatever was stored since.
        if (a.state) held.state = a.state;
        if (a.lastError) held.lastError = a.lastError;
        if (a.noLedger) held.requirements = undefined;
        const saved = manager.persist(held, { ledgerCleared: a.cleared === true });
        result = [saved, held.stopGeneration ?? null, held.stopRequestedAt ?? null, held.gddRevision ?? null, held.requirementsUnreadable ?? null, held.requirements?.rows.map((r: any) => r.status) ?? null, held.milestones.map((m: any) => m.requirementIds ?? null)];
      } else if (op === "cause") {
        result = manager.outageCause(a);
      } else if (op === "file") write(a, b);
      else if (op === "file64") write(a, Buffer.from(b, "base64")); else if (op === "remove") rmSync(join(project, a), { force: true });
      else if (op === "git") git(...step.slice(1));
      else if (op === "set") { script[a] = structuredClone(b); calls = {}; }
      else if (op === "quota") ProviderHealthRegistry.getInstance().recordQuotaExhausted(a, "429 quota exhausted");
      else if (op === "sql") side.exec(fill(a));
      else if (op === "onTell") onTell = { contains: a, sql: fill(b), task: step[3] === undefined ? undefined : [step[3], step[4]] };
      else if (op === "task") setTask(a, b);
      else if (op === "advance") await advance(a);
      else if (op === "restart") {
        await manager.dispose();
        timers = [];
        const reopened = new CampaignStorage(dbPath);
        manager = (() => {
          const next: any = make();
          next.storage = reopened;
          return next;
        })();
        await running(manager.resumeActive());
      } else if (op === "cancelCmd") result = await manager.cancelByCommand(a, b ?? undefined);
      else if (op === "reviveCmd") result = await manager.reviveByCommand(a, b ?? undefined);
      else if (op === "waive") result = await manager.waiveByCommand(a, b, c, d);
      else if (op === "rows") result = manager.describeRows(a ?? undefined, b ?? undefined) ?? null;
      else if (op === "rejudge") result = manager.rejudgeByCommand(a ?? undefined, b ? fill(b) : undefined) ?? null;
      else if (op === "status") {
        const s = manager.describeStatus(a ?? undefined);
        result = s ? [s.id, s.state, s.milestones.length] : null;
      } else if (op === "dispose") await manager.dispose();
      else throw new Error(`unknown step ${op}`);
    } catch (err) {
      result = { thrown: (err as Error).message };
    }
    await drain();
    // What waits for the next turn of the loop only runs; nothing later does.
    await advance(2);
    steps.push({ result, log, rows: rows(), packages: packages() });
  }
  side.close();
  // A project outside git is named by a hash over its files' times: numbered as they appear.
  const trees: string[] = [];
  const tree = (fp: string) => `<tree ${trees.includes(fp) ? trees.indexOf(fp) + 1 : trees.push(fp)}>`;
  const near = (n: number) => Math.abs(n - T0) < 1e10;
  const masked = (v: any): any =>
    typeof v === "number" ? (near(v) ? `@${v - T0}` : v)
    : typeof v === "string" ? revisions.reduce((t, sha, i) => t.split(sha).join(`<revision ${i + 1}>`).split(sha.slice(0, 12)).join(`<rev ${i + 1}>`).split(sha.slice(0, 8)).join(`<re${i + 1}>`).split(sha.slice(0, 7)).join(`<r${i + 1}>`), v.split(JSON.stringify(root).slice(1, -1)).join("<root>").split(root).join("<root>").replace(/fp:[0-9a-f]{64}/g, tree).replace(/fp:[0-9a-f]{5}/g, "<tree>")).replace(/(:delivery:\d+:)[0-9a-f]{64}/g, "$1<sha>").replace(/\d{1,2}:\d{2}:\d{2}(\s?[AP]M)?/g, "<clock>").replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<iso>").replace(/, \d{4}-\d\d-\d\d\)/g, ", <day>)").replace(/(?<!\d)1[78]\d{11}(?!\d)/g, (n) => (near(Number(n)) ? `@${Number(n) - T0}` : n))
    : Array.isArray(v) ? v.map(masked)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k === "documentSha256" ? "<sha>" : masked(x)]))
    : v;
  const out = masked(JSON.parse(JSON.stringify(steps)));
  // Windows removes no folder a store still holds open; the recorder's own folder goes with it.
  try { rmSync(root, { recursive: true, force: true }); } catch { /* left behind */ }
  return (globalThis as any).cam3Held ? changesOf(out) : out;
}

/** What a step stored, or "=" where it left the step before's. */
function changesOf(steps: any[]): any[] {
  const same = (at: number, key: string) => at > 0 && JSON.stringify(steps[at][key]) === JSON.stringify(steps[at - 1][key]);
  return steps.map((step, at) => ({ ...step, rows: same(at, "rows") ? "=" : step.rows, packages: same(at, "packages") ? "=" : step.packages }));
}

for (const scenario of scenarios) {
  await record.caseAsync(scenario.name, "scenario", scenario, () => play(scenario));
}
record.write();

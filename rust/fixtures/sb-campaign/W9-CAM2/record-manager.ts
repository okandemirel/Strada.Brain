// Records CampaignManager (campaign-manager.ts) over scripted scenarios: a fake task system,
// planner and messenger, the methods of parts 2 to 4 replaced, a real campaign store and a
// clock that only the scenario moves. After each step: what was called, and the stored rows.
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { StyleAnalysis } from "../../../../src/agents/style/style-analysis.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

// Every line the original logs at info and above, by step; kept beside the scenario.
const logger = createLogger("info", "cam2.log") as unknown as Record<string, unknown>;
let logged: unknown[] = [];
for (const level of ["error", "warn", "info"]) {
  logger[level] = (message: string, meta?: unknown) => void logged.push([level, message, JSON.parse(JSON.stringify(meta ?? {}))]);
}
logger.debug = () => {};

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
const drain = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => realImmediate(r));
};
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

const scenarios = JSON.parse(readFixtureText(join(dirname(fileURLToPath(import.meta.url)), "scenarios.json")));
const record = recorder("sb-campaign/W9-CAM2 (manager)");

async function play(scenario: any): Promise<unknown[]> {
  now = T0;
  timers = [];
  Math.random = random(7);
  ProviderHealthRegistry.resetInstance();
  const root = mkdtempSync(join(tmpdir(), "cam2-"));
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  const dbPath = join(root, "campaigns.db");
  const storage = new CampaignStorage(dbPath);
  const side = new Database(dbPath);
  let log: unknown[] = [];
  const script: any = { named: {}, ledgerNote: null, amend: null, submitRuns: true, ladder: null, planError: null, newest: null, persisted: "docs/GDD.md" };
  let held: any = null;
  let onTell: { contains: string; sql: string } | null = null;
  const tasks = new Map<string, any>();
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
      const task = { id: `t${++nextTask}`, chatId, status: "pending", prompt, createdAt: now, progress: [] };
      tasks.set(task.id, task);
      log.push(["submit", task.id, chatId, channelType, prompt, options?.campaignId ?? null, options?.userId ?? null]);
      return task;
    },
    getStatus: (id: string) => tasks.get(id) ?? null,
    findLatestLineageTask: (id: string) => chain(id),
    findLineageRootId(id: string) {
      let task = tasks.get(id);
      while (task?.parentId && tasks.get(task.parentId)) task = tasks.get(task.parentId);
      return task?.id ?? null;
    },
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
  // The methods a scenario names in "throws" throw, as a task store that cannot be read does.
  for (const [name, call] of Object.entries<any>(taskManager)) {
    taskManager[name] = (...args: unknown[]) => {
      if (script.throws?.includes(name)) throw new Error(`${name} is down`);
      const answer = call(...args);
      // A copy, as the task store reads each row anew.
      return answer && typeof answer === "object" ? structuredClone(answer) : answer;
    };
  }
  const planner: any = {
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
      onTell = null;
    }
    if (script.tellFails) throw new Error("channel down");
  };
  const make = () => {
    const manager: any = new CampaignManager({
      storage, planner, taskManager, messenger, projectRoot: project,
      ...Object.fromEntries(Object.entries(scenario.options).filter(([k]) => !["author", "suite", "style"].includes(k))),
      ...(scenario.options.author ? { acceptanceAuthor: { describe: () => scenario.options.author } as any } : {}),
      ...(scenario.options.suite ? { runAcceptanceSuite: (async () => ({})) as any } : {}),
      ...(scenario.options.style ? { styleAnalysis: new StyleAnalysis(undefined) } : {}),
    });
    manager.projectHistory = (input: any) => {
      log.push(["history", input.kind, input.summary, input.owner?.userId ?? null, input.version ?? null, input.payload ?? null, input.dedupeKey ?? null]);
      if (script.historyFails) throw new Error("history is down");
    };
    manager.submitCurrentMilestone = (campaign: any, opts?: { countAttempt?: boolean }) => {
      log.push(["part", "submit", campaign.id, campaign.currentMilestone, opts?.countAttempt ?? null]);
      const milestone = campaign.milestones[campaign.currentMilestone];
      campaign.state = "executing";
      if (milestone && script.submitRuns) {
        milestone.status = "running";
        milestone.startedAtMs ??= Date.now();
        milestone.attemptStartedAtMs = Date.now();
        milestone.taskId = taskManager.submit(campaign.chatId, campaign.channelType, "sprint", { campaignId: campaign.id }).id;
        milestone.taskIds = [...(milestone.taskIds ?? []), milestone.taskId];
      }
      manager.persist(campaign);
    };
    manager.enqueueSettle = (_id: string, work: () => Promise<void>) => void work();
    manager.handleTaskSettled = async (id: string, status: string, output: string) => void log.push(["part", "settled", id, status, output]);
    manager.onDraftSettled = async (c: any, status: string, output: string) => void log.push(["part", "draftSettled", c.id, status, output]);
    manager.onMilestoneOutcome = async (c: any, m: any, status: string, output: string, o: any) =>
      void log.push(["part", "outcome", c.id, m.id, status, output, o?.countAttempt ?? null]);
    manager.projectRevision = () => "abc123";
    manager.ensureLedger = async (c: any) => (log.push(["part", "ensureLedger", c.id]), { changed: script.ledgerChanged === true, ...(script.ledgerNote ? { note: script.ledgerNote } : {}) });
    manager.ensureLedgerRead = (c: any) => (log.push(["part", "ensureLedgerRead", c.id]), { changed: script.ledgerChanged === true, ...(script.ledgerNote ? { note: script.ledgerNote } : {}) });
    manager.completeLedgerPassAfterSubmit = async (id: string) => void log.push(["part", "completeLedger", id]);
    manager.amendApprovedGdd = (id: string) => (log.push(["part", "amend", id]), script.amend ?? undefined);
    manager.gatherIndependentReview = async (c: any) => void log.push(["part", "review", c.id]);
    manager.buildDeliveryReport = (c: any) => (log.push(["part", "report", c.id]), "REPORT");
    manager.findNewestGddPath = () => (log.push(["part", "findNewest"]), script.newest ?? undefined);
    manager.readNamedGdd = (named: string) => (log.push(["part", "readNamed", named]), script.named[named] ?? { refusal: `cannot read ${named}` });
    manager.persistSuppliedGdd = (text: string, name: string, held?: boolean) => {
      log.push(["part", "persistSupplied", text, name, held ?? null]);
      return script.persisted ?? undefined;
    };
    manager.recordCampaignHistory = () => {};
    return manager;
  };
  let manager = make();
  const message = (chatId: string, userId: string, text: string, more: object = {}) => ({ channelType: "telegram", chatId, userId, text, timestamp: new Date(now), ...more });
  const rows = () => side.prepare("SELECT * FROM campaigns ORDER BY rowid").all();
  const fill = (s: string) => s.replace(/\{id(\d+)\}/g, (_, n) => (rows() as any[])[Number(n) - 1]?.id ?? "none");
  const steps: unknown[] = [];
  const lines: unknown[] = [];
  for (const step of scenario.steps) {
    log = [];
    logged = [];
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
      } else if (op === "file") {
        mkdirSync(dirname(join(project, a)), { recursive: true });
        writeFileSync(join(project, a), b);
      } else if (op === "remove") rmSync(join(project, a), { force: true });
      else if (op === "set") script[a] = b;
      else if (op === "quota") ProviderHealthRegistry.getInstance().recordQuotaExhausted(a, "429 quota exhausted");
      else if (op === "sql") side.exec(fill(a));
      else if (op === "onTell") onTell = { contains: a, sql: fill(b) };
      else if (op === "task") tasks.set(a, { id: a, chatId: "c1", prompt: "sprint", createdAt: now, progress: [], ...tasks.get(a), ...b });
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
        await manager.resumeActive();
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
    steps.push({ result, log, rows: rows() });
    lines.push(logged);
  }
  side.close();
  const near = (n: number) => Math.abs(n - T0) < 1e10;
  const masked = (v: any): any =>
    typeof v === "number" ? (near(v) ? `@${v - T0}` : v)
    : typeof v === "string" ? v.split(root).join("<root>").replace(/\d{1,2}:\d{2}:\d{2}(\s?[AP]M)?/g, "<clock>").replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<iso>").replace(/, \d{4}-\d\d-\d\d\)/g, ", <day>)").replace(/(?<!\d)1[78]\d{11}(?!\d)/g, (n) => (near(Number(n)) ? `@${Number(n) - T0}` : n))
    : Array.isArray(v) ? v.map(masked)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, masked(x)]))
    : v;
  const out = masked(JSON.parse(JSON.stringify(steps)));
  scenario.logs = masked(lines);
  rmSync(root, { recursive: true, force: true });
  return out;
}

for (const scenario of scenarios) {
  await record.caseAsync(scenario.name, "scenario", scenario, () => play(scenario));
}
record.write();

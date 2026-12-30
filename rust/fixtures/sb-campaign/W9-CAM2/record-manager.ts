// Records CampaignManager (campaign-manager.ts) over scripted scenarios: a fake task system,
// planner and messenger, the methods of parts 2 to 4 replaced, a real campaign store and a
// clock that only the scenario moves. After each step: what was called, and the stored rows.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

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

const scenarios = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), "scenarios.json"), "utf8"));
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
  const taskManager: any = {
    on() {},
    off() {},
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
      ...scenario.options,
    });
    manager.submitCurrentMilestone = (campaign: any, opts?: { countAttempt?: boolean }) => {
      log.push(["part", "submit", campaign.id, campaign.currentMilestone, opts?.countAttempt ?? null]);
      const milestone = campaign.milestones[campaign.currentMilestone];
      campaign.state = "executing";
      if (milestone && script.submitRuns) {
        milestone.status = "running";
        milestone.taskId = taskManager.submit(campaign.chatId, campaign.channelType, "sprint", { campaignId: campaign.id }).id;
        milestone.taskIds = [...(milestone.taskIds ?? []), milestone.taskId];
      }
      manager.persist(campaign);
    };
    manager.enqueueSettle = (_id: string, work: () => Promise<void>) => void work();
    manager.handleTaskSettled = async () => {};
    manager.onDraftSettled = async (c: any, status: string, output: string) => void log.push(["part", "draftSettled", c.id, status, output]);
    manager.onMilestoneOutcome = async (c: any, m: any, status: string, output: string, o: any) =>
      void log.push(["part", "outcome", c.id, m.id, status, output, o?.countAttempt ?? null]);
    manager.projectRevision = () => "abc123";
    manager.ensureLedger = async (c: any) => (log.push(["part", "ensureLedger", c.id]), { changed: false, ...(script.ledgerNote ? { note: script.ledgerNote } : {}) });
    manager.ensureLedgerRead = (c: any) => (log.push(["part", "ensureLedgerRead", c.id]), { changed: false, ...(script.ledgerNote ? { note: script.ledgerNote } : {}) });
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
  const rows = () => side.prepare("SELECT * FROM campaigns ORDER BY rowid").all();
  const fill = (s: string) => s.replace(/\{id(\d+)\}/g, (_, n) => (rows() as any[])[Number(n) - 1]?.id ?? "none");
  const steps: unknown[] = [];
  for (const step of scenario.steps) {
    log = [];
    const [op, a, b, c, d] = step;
    let result: unknown = null;
    try {
      if (op === "msg") {
        result = await manager.tryHandleIncoming({ channelType: "telegram", chatId: a, userId: b, text: c, timestamp: new Date(now), ...(d ? { attachments: d.map((x: any) => ({ type: x.type, name: x.name, data: Buffer.from(x.b64, "base64") })) } : {}) });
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
      } else if (op === "cancelCmd") result = await manager.cancelByCommand(a, b);
      else if (op === "reviveCmd") result = await manager.reviveByCommand(a, b);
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
  }
  side.close();
  const near = (n: number) => Math.abs(n - T0) < 1e10;
  const masked = (v: any): any =>
    typeof v === "number" ? (near(v) ? `@${v - T0}` : v)
    : typeof v === "string" ? v.split(root).join("<root>").replace(/\d{1,2}:\d{2}:\d{2}(\s?[AP]M)?/g, "<clock>").replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<iso>").replace(/(?<!\d)1[78]\d{11}(?!\d)/g, (n) => (near(Number(n)) ? `@${Number(n) - T0}` : n))
    : Array.isArray(v) ? v.map(masked)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, masked(x)]))
    : v;
  const out = masked(JSON.parse(JSON.stringify(steps)));
  rmSync(root, { recursive: true, force: true });
  return out;
}

for (const scenario of scenarios) {
  await record.caseAsync(scenario.name, "scenario", scenario, () => play(scenario));
}
record.write();

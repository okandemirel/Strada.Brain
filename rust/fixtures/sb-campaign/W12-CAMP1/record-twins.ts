// A damaged ladder holds two milestones with one id, and the second is the current one: which of
// them the original acts on when its task ends. Every title and text is invented.
import { EventEmitter } from "node:events";
import { mkdirSync, mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

createLogger("error", "twins.log");
const record = recorder("sb-campaign/W12-CAMP1 (twin milestones)");

const CASES = [
  { name: "completed", status: "completed", error: undefined },
  { name: "failed", status: "failed", error: "the build broke" },
];
for (const one of CASES) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "twins-")));
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  const storage = new CampaignStorage(join(root, "campaigns.db"));
  const tasks = new Map<string, Record<string, unknown>>();
  const submitted: string[] = [];
  const task = { id: "t1", status: "executing", createdAt: Date.now(), updatedAt: Date.now() };
  tasks.set("t1", task);
  const taskManager = Object.assign(new EventEmitter(), {
    submit: (_c: string, _k: string, prompt: string) => {
      const next = { id: `task_${submitted.push(prompt)}`, status: "executing", createdAt: Date.now(), updatedAt: Date.now() };
      tasks.set(next.id, next);
      return next;
    },
    getStatus: (id: string) => tasks.get(id) ?? null,
    findLatestLineageTask: (id: string) => tasks.get(id) ?? null,
    findLineageRootId: (id: string) => id,
    isInLineage: (a: string, b: string) => a === b,
    priorProgressSummary: () => "",
    listTasks: () => [],
    listLiveInLineage: () => [],
    lineageHasDeliberateStop: () => false,
    resumeTask: () => null,
    cancel: () => {},
  });
  const ladder = [
    { id: "m1", title: "First twin", prompt: "build the dock", status: "green", attempts: 1 },
    { id: "m1", title: "Second twin", prompt: "build the ferry", status: "running", attempts: 1, taskId: "t1" },
    { id: "m2", title: "Third", prompt: "build the lake", status: "pending", attempts: 0 },
  ];
  storage.save({ id: "c1", chatId: "chat", channelType: "cli", userId: "u", projectRoot: project, state: "executing", milestones: ladder, currentMilestone: 1, draftAttempts: 0, createdAt: Date.now(), updatedAt: Date.now() } as never);
  const manager = new CampaignManager({
    storage, taskManager: taskManager as never, projectRoot: project,
    planner: { complete: async () => JSON.stringify({ rows: [] }), auditCoverage: async () => [], resolveCoverageGaps: async () => ({ open: [], closed: [] }) } as never,
    messenger: async () => {}, completedSettleDelayMs: 0, retryAdoptionGraceMs: 10, maxMilestoneAttempts: 2,
    verifyCompile: async () => ({ ok: true, ran: true, errors: 0, detail: "compiles" }),
  });
  manager.attachEvents();
  task.status = one.status;
  Object.assign(task, { result: "the ferry stops at the pier", error: one.error, verification: { testsGreen: true, detail: "12 passed", unfiltered: true } });
  taskManager.emit(`task:${one.status}`, "t1", "the ferry stops at the pier");
  const started = Date.now();
  while (submitted.length === 0) {
    if (Date.now() - started > 60_000) throw new Error("no submit");
    await new Promise((r) => setTimeout(r, 5));
  }
  await new Promise((r) => setTimeout(r, 200));
  const campaign = storage.get("c1")!;
  record.case(one.name, "settle", { ladder, status: one.status, error: one.error ?? "" }, () => ({
    current: campaign.currentMilestone,
    milestones: campaign.milestones.map((m) => [m.title, m.status, m.attempts, m.taskId ?? "", m.resultExcerpt ?? ""]),
  }));
  await manager.dispose();
  storage.close();
}
record.write();

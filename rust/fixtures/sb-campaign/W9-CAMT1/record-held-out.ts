// The checker's cases of W9-CAMT1: the manager of src/campaign/campaign-manager.ts driven through
// invented campaigns the original's test file does not have, over the fakes that file builds. At
// every "look": what was submitted, said, cancelled and asked since the last one, and the stored
// row as it stands. Replayed by tests_camt1_heldout.rs.
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-campaign/W9-CAMT1/record-held-out.ts rust/fixtures/sb-campaign/W9-CAMT1/held-out.json
import { execFileSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { setLiveChainMemberNames } from "../../../../src/agents/providers/provider-outage.js";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { SYSTEM_INTERRUPTION_MARKER } from "../../../../src/tasks/interruption.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W9-CAMT1");
const pause = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
const FINISHED = ["completed", "cancelled", "failed"];

/** FakeTaskManager of the original's test file, as it behaves. */
class FakeTasks extends EventEmitter {
  submitted: string[] = [];
  resumed: string[] = [];
  cancelled: string[] = [];
  count = 0;
  statuses = new Map<string, string>();
  parents = new Map<string, string>();
  results = new Map<string, string>();
  prompts = new Map<string, string>();
  createdAts = new Map<string, number>();
  updatedAts = new Map<string, number>();
  verifications = new Map<string, unknown>();
  reasons = new Map<string, string | undefined>();
  onCompleted: () => void = () => {};

  submit(chatId: string, _channel: string, prompt: string, opts?: { parentId?: string }) {
    const id = `task_${++this.count}`;
    this.submitted.push(prompt);
    this.prompts.set(id, prompt);
    this.statuses.set(id, "executing");
    this.createdAts.set(id, Date.now());
    if (opts?.parentId) this.parents.set(id, opts.parentId);
    return { id, chatId, status: "executing" };
  }
  listTasks(chatId: string, limit = 10) {
    return [...this.statuses.entries()].slice(-limit).map(([id, status]) => ({ id, status, chatId, prompt: this.prompts.get(id) ?? "" }));
  }
  getStatus(id: string) {
    const status = this.statuses.get(id);
    return status
      ? {
          id, status, result: this.results.get(id),
          createdAt: this.createdAts.get(id) ?? Date.now(), updatedAt: this.updatedAts.get(id) ?? Date.now(),
          verification: this.verifications.get(id),
          ...(this.parents.has(id) ? { parentId: this.parents.get(id) } : {}),
          ...(this.reasons.has(id) ? { cancelReason: this.reasons.get(id) } : {}),
        }
      : null;
  }
  cancel(id: string, opts?: { reason?: string }): void {
    const current = this.statuses.get(id);
    if (current !== undefined && FINISHED.includes(current)) {
      if (current === "cancelled" && this.reasons.get(id) === "superseded" && opts?.reason === "user") {
        this.reasons.set(id, "user");
        this.cancelled.push(id);
      }
      return;
    }
    this.cancelled.push(id);
    this.reasons.set(id, opts?.reason);
    this.statuses.set(id, "cancelled");
  }
  addRetry(parentId: string, status: string): void {
    const id = `task_${++this.count}`;
    this.statuses.set(id, status);
    this.parents.set(id, parentId);
    const inherited = this.prompts.get(parentId);
    if (inherited) this.prompts.set(id, inherited);
  }
  isInLineage(root: string, id: string): boolean {
    for (let at: string | undefined = id; at; at = this.parents.get(at)) if (at === root) return true;
    return false;
  }
  findLineageRootId(id: string): string {
    let at = id;
    while (this.parents.has(at)) at = this.parents.get(at)!;
    return at;
  }
  lineageHasDeliberateStop(id: string): boolean {
    const root = this.findLineageRootId(id);
    return [...this.statuses].some(([at, status]) => status === "cancelled" && this.reasons.get(at) === "user" && this.isInLineage(root, at));
  }
  listLiveInLineage(id: string) {
    const root = this.findLineageRootId(id);
    return [...this.statuses].filter(([at, status]) => !FINISHED.includes(status) && this.isInLineage(root, at)).map(([at]) => ({ id: at }));
  }
  findLatestLineageTask(root: string) {
    let latest = root;
    for (const [child, parent] of this.parents) if (this.isInLineage(root, parent)) latest = child;
    return this.getStatus(latest);
  }
  priorProgressSummary(): string {
    return "";
  }
  resumeTask(id: string) {
    this.resumed.push(id);
    return this.submit("cli-local", "cli", `resumed:${id}`);
  }
  settle(event: string, id: string, text?: string): void {
    this.statuses.set(id, event);
    if (event === "completed") {
      this.results.set(id, text ?? "");
      this.onCompleted();
    }
    this.emit(`task:${event}`, id, text);
  }
}

const LADDER = {
  milestones: [
    { title: "Sprint 1 — Ovens", prompt: "build the harbour ovens, verify compile" },
    { title: "Sprint 2 — Ferries", prompt: "build the bread ferries, PlayMode green" },
    { title: "Sprint 3 — Opening day", prompt: "integrate, full suite, DELIVERY REPORT" },
  ],
};
const GREEN = "All 42 tests passed (unfiltered — the whole PlayMode suite)";

type Step = [string, ...any[]];

/** What a run decides by itself: its folders, ids, times and digests. */
const mask = (roots: string[]) => (text: string): string => {
  for (const root of roots) text = text.split(root).join("<dir>");
  return text
    .replace(/campaign_\d+_[0-9a-z]+/g, "<campaign>")
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z/g, "<iso>")
    .replace(/\b[0-9a-f]{64}\b/g, "<sha256>")
    .replace(/\b[0-9a-f]{40}\b/g, "<sha1>")
    .replace(/as `[0-9a-f]{7,}`/g, "as `<sha>`")
    .replace(/\b\d{1,2}:\d\d:\d\d\s[AP]M\b/g, "<clock>")
    .replace(/\b[12]\d{12}(?:\.\d+)?\b/g, "<ms>");
};

async function play(steps: Step[]): Promise<unknown> {
  const dir = mkdtempSync(join(tmpdir(), "camt1-"));
  const root = join(dir, "project");
  const put = (rel: string, text: string): string => {
    const path = join(root, rel);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
    return path;
  };
  const verdict = (rel: string, ok: boolean, extra: object): void => {
    put(rel, JSON.stringify({
      ok, reasons: ok ? [] : ["session 1 never ended after 60 actions (phases seen: Playing)"],
      record: { scene: "Entry", session: 1, autoStarted: false, actions: 12, outcome: ok ? "Won" : "None", reachedOutcome: ok },
      frames: { count: 5, flat: 0, maxMotionShare: 0.3 }, measuredAt: new Date().toISOString(), ...extra,
    }));
  };
  const EDITOR = "Recordings/playthrough/playthrough-verdict.json";
  put("docs/Game_GDD.md", "# Test GDD\n\nUnlock table: ...");
  verdict(EDITOR, true, {});
  const storage = new CampaignStorage(join(dir, "campaigns.db"));
  const tasks = new FakeTasks();
  let runRecord: object | null = { total: 42, passed: 42, failed: 0, skipped: 0, unfiltered: true };
  const writeRun = (more: object): void => {
    if (runRecord) put("Recordings/tests/playmode-last.json", JSON.stringify({ measuredAt: new Date().toISOString(), ...runRecord, ...more }));
  };
  tasks.onCompleted = () => {
    if (existsSync(join(root, EDITOR))) utimesSync(join(root, EDITOR), new Date(), new Date());
    writeRun({});
  };
  let compile: any = { ok: true, ran: true };
  // In the order the build tool's verdict is read in (src/core/bootstrap-stages/stage-runtime.ts).
  let build: any = { ran: true, ok: true, target: "StandaloneOSX", durationMs: 120_000, scenes: 2, artifactPath: "/nowhere/Builds/Harbour.app", sizeBytes: 88_000_000 };
  let player: boolean | null = true;
  let duringPlay = (): void => {};
  const audits: string[][] = [];
  let closes = false;
  const built: unknown[] = [], played: unknown[] = [], audited: unknown[] = [], resolved: unknown[] = [];
  const messages: string[] = [];
  ProviderHealthRegistry.resetInstance();
  ProviderHealthRegistry.clearFailureLog();
  const registry = ProviderHealthRegistry.getInstance();
  setLiveChainMemberNames([]);
  const manager = new CampaignManager({
    storage,
    runPlaymodeSuite: async (_root: string, runId: string) => { writeRun({ runId }); },
    verifyCompile: async () => compile,
    buildPlayer: async (_root: string, target?: string) => { built.push(target ?? null); return build; },
    runPlayer: async (_root: string, artifact: string) => {
      played.push(artifact);
      if (player !== null) verdict("Recordings/player-playthrough/playthrough-verdict.json", player, {
        perf: { medium: "player", bootSeconds: 1.1, playSeconds: 10, playFrames: 600, avgFps: 60, worstFrameMs: 40 },
        record: { medium: "player", scene: "Entry", session: 1, autoStarted: false, actions: 12, outcome: player ? "Won" : "None", reachedOutcome: player },
      });
      duringPlay();
    },
    visionProvider: { provider: { chat: async () => ({ text: "" }), capabilities: { vision: true } }, name: "vision" },
    attach: async () => {},
    planner: {
      planMilestones: async () => LADDER,
      auditCoverage: async (_gdd: string, ladder: any[]) => { audited.push(ladder.map((m) => m.title)); return audits.shift() ?? []; },
      resolveCoverageGaps: async (_gdd: string, names: readonly string[]) => {
        resolved.push([...names]);
        return closes ? { closed: [...names], open: [] } : { closed: [], open: [...names] };
      },
    },
    taskManager: tasks,
    messenger: async (_chat: string, text: string) => { messages.push(text); },
    projectRoot: root,
    retryAdoptionGraceMs: 10,
    completedSettleDelayMs: 0,
    milestoneTimeBoxMs: 60 * 60_000,
    implementationReviveDelayMs: 10,
  } as any);
  manager.attachEvents();

  const ctx = { chatId: "cli-local", channelType: "cli", userId: "u1" };
  const db = new Database(join(dir, "campaigns.db"), { readonly: true });
  const row = (): any => db.prepare("SELECT * FROM campaigns").get();
  let id = "";
  const until = async (what: string, ok: () => boolean): Promise<void> => {
    for (const end = Date.now() + 20_000; !ok(); await pause(20)) if (Date.now() > end) throw new Error(`never happened: ${what}`);
  };
  const clean = mask([realpathSync(dir), dir]);
  const cleanAll = (value: any): any =>
    typeof value === "string" ? clean(value)
      : typeof value === "number" && value > 1e12 ? "<ms>"
      : Array.isArray(value) ? value.map(cleanAll)
      : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, cleanAll(v)]))
      : value;
  const seen = { submitted: 0, messages: 0, cancelled: 0, resumed: 0, built: 0, played: 0, audited: 0, resolved: 0 };
  const fresh = (key: keyof typeof seen, all: unknown[]): unknown[] => { const out = all.slice(seen[key]); seen[key] = all.length; return out; };
  const log: unknown[] = [];
  const run: Record<string, (...args: any[]) => unknown> = {
    start: (gdd: string) => { id = manager.startFromGdd(ctx, gdd, "docs/Game_GDD.md").id; },
    idea: (text: string) => { id = manager.startFromIdea(ctx, text).id; },
    submitted: (n: number) => until(`${n} submissions`, () => tasks.submitted.length === n),
    messages: (n: number) => until(`${n} messages`, () => messages.length === n),
    state: (state: string) => until(`state ${state}`, () => row().state === state),
    reported: () => until("the report", () => storage.get(id)!.deliveryReported === true),
    settle: (text: string, task?: string) => {
      const at = task ?? `task_${tasks.submitted.length}`;
      tasks.verifications.set(at, { testsGreen: true, detail: GREEN, unfiltered: true });
      tasks.settle("completed", at, text);
    },
    emit: (event: string, task: string, text?: string) => tasks.settle(event, task, text?.replace("<marker>", SYSTEM_INTERRUPTION_MARKER)),
    mark: (task: string, status: string) => { tasks.statuses.set(task, status); },
    retry: (parent: string, status: string) => tasks.addRetry(parent, status),
    submit: (before: string, milestone: number, after: string) => { tasks.submit("cli-local", "cli", `${before}${storage.get(id)!.milestones[milestone]!.prompt}${after}`); },
    cancel: (task: string, reason: string | null) => tasks.cancel(task, reason === null ? undefined : { reason }),
    updatedAgo: (task: string, minutes: number) => { tasks.updatedAts.set(task, Date.now() - minutes * 60_000); },
    patch: (change: any) => {
      const c: any = storage.get(id)!;
      if (change.state) c.state = change.state;
      if ("reported" in change) c.deliveryReported = change.reported;
      const m = c.milestones[change.m ?? 0];
      if ("attempts" in change) m.attempts = change.attempts;
      if ("hoursAgo" in change) m.startedAtMs = Date.now() - change.hoursAgo * 3_600_000;
      if ("taskId" in change) m.taskId = change.taskId;
      if (change.forget) m.taskIds = undefined;
      if ("prompt" in change) m.prompt = change.prompt;
      if ("append" in change) m.prompt += change.append;
      storage.save(c);
    },
    resume: () => manager.resumeActive(),
    revive: async (chat: string, text: string) => { log.push(["revive", await manager.tryHandleRevive(chat, text)]); },
    approve: async (chat: string, text: string) => { log.push(["approve", await manager.tryHandleApproval(chat, text)]); },
    compile: (answer: object) => { compile = answer; },
    build: (answer: object) => { build = answer; },
    player: (ok: boolean | null) => { player = ok; },
    runRecord: (answer: object | null) => { runRecord = answer; },
    editorVerdict: (ok: boolean) => verdict(EDITOR, ok, {}),
    quiet: () => { tasks.onCompleted = () => {}; },
    audit: (gaps: string[], close: boolean) => { audits.push(gaps); closes = close; },
    put: (rel: string, text: string) => { put(rel, text); },
    remove: (rel: string) => rmSync(join(root, rel), { recursive: true }),
    read: (rel: string) => { log.push(["read", rel, clean(readFileSync(join(root, rel), "utf8"))]); },
    git: (args: string[], keep: boolean) => {
      const out = execFileSync("git", ["-C", root, ...args], { encoding: "utf8" });
      if (keep) log.push(["git", args[0], clean(out)]);
    },
    chain: (names: string[]) => setLiveChainMemberNames(names),
    overloaded: () => registry.recordOverloaded("oven-line", "quota wall"),
    recovered: () => registry.clearProviderState("oven-line"),
    autoRevive: (ms: number) => (manager as any).scheduleAutoRevive(id, ms),
    newGenerationDuringPlay: () => {
      duringPlay = () => {
        const live: any = storage.get(id)!;
        live.stopGeneration = (live.stopGeneration ?? 0) + 1;
        live.state = "executing";
        storage.save(live);
        duringPlay = () => {};
      };
    },
    generation: (n: number) => until(`generation ${n}`, () => storage.get(id)!.stopGeneration === n),
    sleep: (ms: number) => pause(ms),
    look: async () => {
      const shape = () => JSON.stringify([tasks.submitted.length, messages.length, tasks.cancelled.length, built.length, played.length, audited.length, resolved.length, row()]);
      for (let calm = 0, last = shape(); calm < 8; ) {
        await pause(50);
        const now = shape();
        calm = now === last ? calm + 1 : 0;
        last = now;
      }
      log.push(["look", cleanAll({
        submitted: fresh("submitted", tasks.submitted), messages: fresh("messages", messages), cancelled: fresh("cancelled", tasks.cancelled).map((at: any) => [at, tasks.reasons.get(at) ?? null]),
        resumed: fresh("resumed", tasks.resumed), built: fresh("built", built), played: fresh("played", played), audited: fresh("audited", audited), resolved: fresh("resolved", resolved), statuses: [...tasks.statuses], row: row(),
      })]);
    },
  };
  try {
    for (const [name, ...args] of steps) await run[name]!(...args);
    return log;
  } finally {
    await manager.dispose();
    db.close();
    storage.close();
    // Windows removes no folder a store still holds open; the recorder's own folder goes with it.
  try { rmSync(dir, { recursive: true, force: true }); } catch { /* left behind */ }
  }
}

const WALK: Step[] = [["submitted", 1], ["settle", "ovens done"], ["submitted", 2], ["settle", "ferries done"], ["submitted", 3]];
const NO_BELL = "EVIDENCE UNAVAILABLE — no tool for it in this run: unity_generate_audio (the Unity bridge is not connected). That work is NOT done.";
const scenes = (...enabled: Array<[string, number]>): string =>
  `%YAML 1.1\nEditorBuildSettings:\n  m_Scenes:\n${enabled.map(([path, on]) => `  - enabled: ${on}\n    path: ${path}`).join("\n")}\n`;
const REPO: Step[] = [["git", ["init", "-q"], false], ["git", ["config", "user.email", "b@b"], false], ["git", ["config", "user.name", "b"], false]];

const cases: Array<[string, Step[]]> = [
  ["a delivered campaign's sweep over a mixed lineage, then again", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["retry", "task_1", "blocked"], ["retry", "task_1", "executing"], ["retry", "task_2", "paused"],
    ["retry", "task_3", "failed"], ["cancel", "task_4", "user"], ["submit", "", 0, "\n\nand something of my own"], ["mark", "task_1", "blocked"],
    ["patch", { state: "done", reported: true }], ["resume"], ["look"], ["resume"], ["look"],
  ]],
  ["a sweep of a campaign from before ownership: what opens with its prompt, and what does not", [
    ["start", "# Crumb Harbour"], ["submitted", 1],
    ["submit", " \n ", 0, " And tidy up."], ["submit", "Explain, do not run: ", 0, ""], ["submit", "", 0, "?"], ["submit", "", 1, ""], ["submit", "", 0, ""], ["submit", "", 2, ""],
    ["patch", { m: 1, taskId: "task_gone_three", prompt: "ferries: build the docks" }],
    ["patch", { m: 2, taskId: "task_gone_too", prompt: "opening: invite the town!" }], ["submit", "", 1, ""], ["submit", "", 2, ""],
    ["mark", "task_4", "failed"], ["mark", "task_6", "completed"], ["retry", "task_3", "executing"],
    ["patch", { m: 0, taskId: "task_gone", forget: true, append: " \n" }],
    ["patch", { state: "done", reported: true }], ["resume"], ["look"],
  ]],
  ["a delivered campaign whose report never left says it at the next start", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["patch", { state: "done", reported: false }], ["resume"], ["reported"], ["look"], ["resume"], ["look"],
  ]],
  ["the time box: narrowed twice, then charged, then a changed approach", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["patch", { hoursAgo: 3 }], ["emit", "failed", "task_1", "the ovens still do not compile"], ["submitted", 2], ["look"],
    ["patch", { hoursAgo: 26 }], ["emit", "blocked", "task_2", "which oven do you want?"], ["submitted", 3], ["look"],
    ["patch", { hoursAgo: 2 }], ["emit", "failed", "task_3", "Transient failure — the ovens again"], ["submitted", 4], ["look"],
    ["patch", { hoursAgo: 2 }], ["emit", "failed", "task_4", "the ovens for ever"], ["submitted", 5], ["look"],
  ]],
  ["a paused sprint and an adopted retry, inside and past the time box", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["retry", "task_1", "executing"], ["emit", "blocked", "task_1", "Auto-retry 1/10 in ~30s."], ["look"],
    ["patch", { hoursAgo: 5 }], ["retry", "task_2", "pending"], ["emit", "blocked", "task_2", "Reaped: no progress signal for 60 minutes."], ["submitted", 2], ["look"],
    ["mark", "task_4", "paused"], ["resume"], ["submitted", 3], ["look"],
  ]],
  ["outages: parked while the chain cools, not charged once it has recovered", [
    ["chain", ["oven-line"]], ["start", "# Crumb Harbour"], ["submitted", 1], ["overloaded"], ["updatedAgo", "task_1", 30],
    ["emit", "blocked", "task_1", "Blocked:\n[goal_7] blocked:provider_unavailable. Auto-retry 3/10 in ~45s."], ["state", "failed"], ["look"],
    ["recovered"], ["autoRevive", 20], ["submitted", 2], ["look"],
    ["emit", "failed", "task_2", "All providers are in cooldown; nothing was baked."], ["submitted", 3], ["look"],
    ["emit", "failed", "task_3", "The quota of flour is wrong."], ["submitted", 4], ["look"], ["chain", []],
  ]],
  ["interruptions: the system's own, one with a gap, and a quoted one", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["updatedAgo", "task_1", 30],
    ["emit", "blocked", "task_1", "<marker> The task was stopped before it finished (shutting down)."], ["submitted", 2],
    ["patch", { hoursAgo: 9, attempts: 2 }], ["emit", "failed", "task_2", "<marker> stopped again"], ["submitted", 3], ["look"],
    ["patch", { attempts: 1 }], ["emit", "failed", "task_3", `The log quotes <marker> and the bell menu is broken.\n\n${NO_BELL}`], ["submitted", 4], ["look"],
  ]],
  ["a spent sprint that keeps failing: every stop and every cancel", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["retry", "task_1", "blocked"], ["updatedAgo", "task_2", 30], ["emit", "failed", "task_1", "error CS0103: Oven"], ["submitted", 2], ["look"],
    ["emit", "failed", "task_3", "error CS0103: Oven"], ["submitted", 3], ["emit", "failed", "task_4", "error CS0103: Oven"], ["submitted", 4],
    ["emit", "failed", "task_5", "error CS0246: Ferry"], ["submitted", 5], ["emit", "failed", "task_6", "error CS0246: Ferry"], ["submitted", 6],
    ["emit", "failed", "task_7", "error CS0246: Ferry"], ["state", "failed"], ["look"],
    ["revive", "someone-else", "kampanya devam"], ["revive", "cli-local", "how is the campaign?"], ["revive", "cli-local", "Kampanya devam!"], ["submitted", 7], ["look"],
  ]],
  ["a person's stop beside a live retry ends the campaign, and a sentence starts it again", [
    ["start", "# Crumb Harbour"], ["submitted", 1], ["retry", "task_1", "executing"], ["cancel", "task_1", "user"], ["emit", "cancelled", "task_1"], ["state", "failed"], ["look"],
    ["resume"], ["look"], ["revive", "cli-local", "kampanya devam"], ["submitted", 2], ["look"],
  ]],
  ["the delivery gate: several proofs missing at once, one at a time, then none", [
    ["remove", "Recordings"], ["runRecord", null], ["start", "# Crumb Harbour\n\nIt must boot in under 2 seconds."], ...WALK, ["look"],
    ["compile", { ok: false, ran: false, detail: "the bridge is asleep" }], ["emit", "completed", "task_3", "open for business"], ["submitted", 4], ["look"],
    ["compile", { ok: false, ran: true, errors: 7, detail: "Headless compile failed with 7 error(s)." }], ["runRecord", { total: 9, passed: 8, failed: 1, failedNames: ["Harbour.Tests.Oven_Heats"], unfiltered: true }],
    ["settle", "open, really"], ["submitted", 5], ["look"],
    ["compile", { ok: true, ran: true, errors: 0 }], ["runRecord", { total: 9, passed: 9, failed: 0, skipped: 0, unfiltered: true }], ["editorVerdict", true], ["player", null],
    ["settle", "open now"], ["submitted", 6], ["look"],
    ["player", true], ["settle", "open at last"], ["reported"], ["look"], ["read", "HOW_TO_RUN.md"],
  ]],
  ["a play-through older than the last bounce is asked for again", [
    ["quiet"], ["start", "# Crumb Harbour"], ["submitted", 1], ["editorVerdict", true], ["sleep", 400], ["settle", "ovens done"], ["submitted", 2],
    ["sleep", 400], ["settle", "ferries done"], ["submitted", 3], ["editorVerdict", true], ["player", false], ["sleep", 2600], ["settle", "open"], ["submitted", 4], ["look"],
    ["player", true], ["settle", "open again"], ["submitted", 5], ["look"],
  ]],
  ["scenes: an entry named like a test, one empty, one with a silent bell; delivered with what was found", [
    ["put", "ProjectSettings/EditorBuildSettings.asset", scenes(["Assets/Scenes/FerryTestScene.unity", 1], ["Assets/Scenes/Quay.unity", 1], ["Assets/Scenes/Old.unity", 0], ["Assets/Scenes/Gone.unity", 1])],
    ["put", "ProjectSettings/ProjectVersion.txt", "m_EditorVersion: 6000.3.2f1\n"],
    ["put", "Assets/Scenes/FerryTestScene.unity", "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Ferry\n--- !u!212 &2\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {fileID: 21300000, guid: 44444444444444444444444444444444, type: 3}\n--- !u!82 &3\nAudioSource:\n  m_Enabled: 1\n  m_audioClip: {fileID: 0}\n"],
    ["put", "Assets/Scenes/Quay.unity", "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Quay\n"], ["put", "Assets/Art/ferry.png", "pixels"], ["put", "Assets/Art/ferry.png.meta", "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\n"],
    ["start", "# Crumb Harbour\n\nCore loop: bake bread before the ferry leaves.\n"], ...WALK, ["look"], ["retry", "task_3", "executing"], ["settle", "open", "task_3"], ["reported"], ["look"], ["read", "HOW_TO_RUN.md"],
  ]],
  ["no scene is enabled: refused twice, then stopped", [
    ["put", "ProjectSettings/EditorBuildSettings.asset", scenes(["Assets/Scenes/Quay.unity", 0])], ["start", "# Crumb Harbour"], ...WALK,
    ["settle", "open"], ["submitted", 4], ["look"], ["settle", "open"], ["submitted", 5], ["look"], ["retry", "task_5", "executing"], ["settle", "open", "task_5"], ["state", "failed"], ["look"],
    ["retry", "task_5", "blocked"], ["resume"], ["look"],
  ]],
  ["a delivery the store refused: nothing announced, nothing of the new generation cancelled", [
    ["start", "# Crumb Harbour"], ...WALK, ["retry", "task_3", "executing"], ["newGenerationDuringPlay"], ["settle", "open", "task_3"], ["generation", 1], ["sleep", 1500], ["look"],
  ]],
  ["a gap the audit finds and a tool that was missing: repaired, then delivered", [
    ["audit", ["Harbour bell: nothing rings it", "Night ferry: no sprint built it"], false], ["start", "# Crumb Harbour"], ["submitted", 1], ["settle", `${NO_BELL}\n\novens done`], ["submitted", 2],
    ["settle", "ferries done"], ["submitted", 3], ["settle", "open"], ["submitted", 4], ["look"],
    ["audit", [], true], ["settle", "the bell rings"], ["submitted", 5], ["look"], ["settle", "the bell rings, frames captured"], ["submitted", 6], ["look"],
  ]],
  ["a draft: not written, written, commented on, approved", [
    ["remove", "docs/Game_GDD.md"], ["idea", "a harbour where bread leaves by ferry"], ["look"], ["emit", "completed", "task_1", "here is the design, in chat"], ["submitted", 2], ["look"],
    ["put", "docs/Harbour_GDD.md", "# Crumb Harbour\n\nBake before the tide.\n"], ["emit", "completed", "task_2", "wrote docs/Harbour_GDD.md"], ["state", "awaiting-approval"], ["look"],
    ["approve", "elsewhere", "evet"], ["approve", "cli-local", "make the tide slower"], ["submitted", 3], ["look"],
    ["emit", "completed", "task_3", "wrote docs/Harbour_GDD.md again"], ["state", "awaiting-approval"], ["approve", "cli-local", "evet"], ["submitted", 4], ["look"],
  ]],
  ["a sprint without work, then with odd file names, committed", [
    ["put", ".gitignore", "Recordings/\n/.strada\n"], ["put", "Assets/old crumb.txt", "o"], ["put", "Assets/ferry.txt", "f"], ...REPO, ["git", ["add", "-A"], false], ["git", ["commit", "-qm", "seed"], false], ["sleep", 1100],
    ["start", "# Crumb Harbour"], ["submitted", 1], ["settle", "ovens done, honest"], ["submitted", 2], ["look"],
    ["remove", "Assets/old crumb.txt"], ["put", "Assets/fırın \u{1F35E}.txt", "loaf"], ["put", "Assets/ferry.txt", "ferry"], ["put", "Recordings/x/frame_1.png", "x"],
    ["settle", "ovens done"], ["submitted", 3], ["look"], ["git", ["log", "--format=%s%n%b", "--name-status"], true], ["git", ["status", "--porcelain"], true],
  ]],
];
for (const [name, steps] of cases) await record.caseAsync(name, "scenario", { steps }, () => play(steps));
record.write();
process.exit(0);

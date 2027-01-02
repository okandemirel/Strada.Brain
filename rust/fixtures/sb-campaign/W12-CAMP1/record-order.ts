// Records the order of the collaborator calls of one final settle (suite, compile, build, player
// run, audit, report), with a second campaign settling beside it (campaign-manager.ts). Both are
// the original whole: real tickets, real git, a real store. Every collaborator call is held until
// the script lets it answer, and one campaign moves at a time, so nothing races.
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import crypto from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

// The run ids are counted; the project lock's token is not one of them.
let runs = 0;
const uuid = crypto.randomUUID.bind(crypto);
crypto.randomUUID = () => {
  const from = new Error().stack ?? "";
  return (from.includes("project-write-lock") ? uuid() : `run-${++runs}`) as ReturnType<typeof crypto.randomUUID>;
};
syncBuiltinESMExports();

const record = recorder("sb-campaign/W12-CAMP1 (order)");

export const GDD = "# Lighthouse — Game Design Document\n\n## Loop\nThe keeper lights the lamp before the ships arrive, every night, and trims the wick.\n\n## Controls\nMouse and keyboard. Click to light, hold to trim. Escape opens the pause menu.\n\n## Win\nThree nights without a wreck.\n";
const scene = "%YAML 1.1\n" + [1, 2, 3, 4, 5, 6, 7, 8].map((n) => `--- !u!1 &${n}\nGameObject:\n  m_Name: Obj${n}\n`).join("");
const files: [string, string][] = [
  [".gitignore", "Builds/\nRecordings/\n.strada/\n"],
  ["docs/GDD.md", GDD],
  ["ProjectSettings/EditorBuildSettings.asset", "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: 0\n"],
  ["Assets/Scenes/Main.unity", scene],
];
const verdict = { ok: true, reasons: [], record: { scene: "Main", session: 1, outcome: "Won", reachedOutcome: true, startAccepted: true, autoStarted: false, actions: 12, sessionCount: 1 }, frames: { count: 30, flat: 0, maxMotionShare: 0.4 } };
const ladder = { milestones: [{ title: "Sprint 1", prompt: "Build the whole game.", coveredSections: ["Loop"], deliverables: ["a scene"] }], excluded: [], uncoveredSections: [], totalSections: 3, minMilestones: 1, maxMilestones: 4 };
const input = { files, verdict, ladder };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function until(what: string, reached: () => boolean): Promise<void> {
  for (const deadline = Date.now() + 120_000; !reached(); await sleep(5)) {
    if (Date.now() > deadline) throw new Error(`never reached: ${what}`);
  }
}

async function play(): Promise<unknown> {
  runs = 0;
  const root = mkdtempSync(join(tmpdir(), "w12-order-"));
  const project = join(root, "project");
  const write = (rel: string, text: string) => {
    mkdirSync(dirname(join(project, rel)), { recursive: true });
    writeFileSync(join(project, rel), text);
  };
  for (const [rel, text] of files) write(rel, text);
  const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], { cwd: project, stdio: "ignore", env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" } });
  git("init", "-q", "-b", "main");
  for (const [key, value] of [["user.name", "t"], ["user.email", "t@example.test"], ["commit.gpgsign", "false"]]) git("config", key!, value!);
  git("add", "-A");
  git("commit", "-qm", "baseline");

  const dbPath = join(root, "campaigns.db");
  const storage = new CampaignStorage(dbPath);
  const side = new Database(dbPath);
  const trace: string[] = [];
  const held: { who: string; release: () => void }[] = [];
  // Whose turn it is: what is called now is that campaign's.
  let who = "";
  let gating = false;
  const campaigns = (): any[] => side.prepare("SELECT * FROM campaigns ORDER BY rowid").all();
  const named = (text: string) => campaigns().reduce((t, row, i) => t.split(row.id).join(`<campaign ${"AB"[i]}>`), text);
  const ledger = (): string => {
    const at = join(project, ".strada", "campaign-evidence.db");
    if (!existsSync(at)) return "";
    const db = new Database(at, { readonly: true });
    const rows = db.prepare("SELECT run_id, campaign_id, kind, state FROM campaign_evidence_runs ORDER BY rowid").all() as any[];
    db.close();
    return named(rows.map((r) => `${r.run_id}:${r.campaign_id}:${r.kind}:${r.state}`).join(" "));
  };
  const said = (line: string) => {
    if (gating) trace.push(`${who} ${named(line)}`);
  };
  /** A collaborator call: noted with the tickets as they stand, and held until let go. */
  const call = async (line: string): Promise<void> => {
    if (!gating) return;
    const mine = who;
    said(`${line} | ${ledger()}`);
    await new Promise<void>((release) => held.push({ who: mine, release }));
  };

  const tasks = new Map<string, any>();
  let next = 0;
  const listeners: [string, (...args: string[]) => void][] = [];
  const taskManager: any = {
    on: (event: string, listener: (...args: string[]) => void) => void listeners.push([event, listener]),
    off: () => {},
    submit(chatId: string) {
      const task = { id: `t${++next}`, chatId, status: "pending", prompt: "sprint", createdAt: Date.now(), updatedAt: Date.now(), progress: [] };
      tasks.set(task.id, task);
      said(`submit ${task.id} ${chatId}`);
      return { ...task };
    },
    getStatus: (id: string) => (tasks.has(id) ? { ...tasks.get(id) } : null),
    findLatestLineageTask: (id: string) => (tasks.has(id) ? { ...tasks.get(id) } : null),
    findLineageRootId: (id: string) => (tasks.has(id) ? id : null),
    isInLineage: (rootId: string, id: string) => rootId === id,
    retryTask: () => null,
    priorProgressSummary: () => "",
    lineageHasDeliberateStop: () => false,
    listLiveInLineage: () => [],
    listTasks: (chatId: string) => [...tasks.values()].filter((t) => t.chatId === chatId).reverse(),
    cancel(id: string) {
      said(`cancel ${id}`);
      const task = tasks.get(id);
      if (task) task.status = "cancelled";
      return !!task;
    },
    resumeTask: () => null,
  };
  const manager: any = new CampaignManager({
    storage,
    taskManager,
    projectRoot: project,
    completedSettleDelayMs: 1,
    planner: {
      planMilestones: async () => structuredClone(ladder),
      auditCoverage: async () => (said("audit"), []),
      resolveCoverageGaps: async (_text: string, asked: string[]) => ({ closed: [...asked], open: [], unasked: [] }),
    } as any,
    messenger: async (chatId: string) => void (await call(`tell ${chatId}`)),
    verifyCompile: async (_root: string, runId?: string) => {
      await call(`compile ${runId}`);
      return { ok: true, ran: true };
    },
    runPlaymodeSuite: async (_root: string, runId?: string) => {
      await call(`playmode ${runId}`);
      write("Recordings/tests/playmode-last.json", JSON.stringify({ total: 9, passed: 9, failed: 0, skipped: 0, unfiltered: true, measuredAt: new Date().toISOString(), runId }));
    },
    buildPlayer: async (_root: string, target?: string, runId?: string) => {
      await call(`build ${target ?? "-"} ${runId}`);
      write("Builds/game.bin", "player bytes");
      return { ran: true, ok: true, artifactPath: join(project, "Builds/game.bin"), sizeBytes: 12 };
    },
    runPlayer: async (_root: string, _artifact: string, _spec: unknown, dispatch?: { runId?: string }) => {
      await call(`play ${dispatch?.runId}`);
      write("Recordings/player-playthrough/playthrough-verdict.json", JSON.stringify(verdict));
      return undefined;
    },
  });
  manager.projectHistory = (entry: any) => said(`history ${entry.kind} ${entry.summary}`);

  manager.attachEvents();
  await manager.tryHandleIncoming({ channelType: "telegram", chatId: "c1", userId: "u1", text: "Build the game from the GDD at docs/GDD.md", timestamp: new Date() });
  await until("the first sprint", () => tasks.size === 1 && campaigns()[0].milestones_json.includes("\"taskId\""));
  // The second campaign: the first one's row again, its own chat and its own sprint task.
  const other: any = structuredClone(storage.get(campaigns()[0].id)!);
  other.id = "campaign_beside";
  other.chatId = "c2";
  other.milestones[0].taskId = "tb";
  other.milestones[0].taskIds = ["tb"];
  storage.save(other);
  tasks.set("tb", { ...tasks.get("t1"), id: "tb", chatId: "c2" });
  await sleep(20);
  write("Recordings/playthrough/playthrough-verdict.json", JSON.stringify(verdict));

  gating = true;
  const ids = campaigns().map((row) => row.id);
  const done = (at: number) => campaigns()[at].delivery_reported === 1;
  const waiting = (name: string) => held.some((h) => h.who === name);
  // Each campaign's sprint ends; each is taken to its first call before the next is heard.
  for (const [at, name] of ["A", "B"].entries()) {
    who = name;
    // Its sprint left work in the tree.
    write(`Assets/Scripts/Lamp${name}.cs`, `public class Lamp${name} {}\n`);
    const task = tasks.get(["t1", "tb"][at]!);
    task.status = "completed";
    for (const [event, listener] of [...listeners]) if (event === "task:completed") listener(task.id, "Sprint finished.");
    await until(`${name}'s first call`, () => waiting(name));
  }
  // Then in turn: one call answers, and that campaign runs to its next call, or to its end.
  for (let turn = 0; held.length > 0; turn++) {
    const name = "AB"[turn % 2]!;
    const at = held.findIndex((h) => h.who === name);
    if (at < 0) continue;
    who = name;
    held.splice(at, 1)[0]!.release();
    await until(`${name}'s next call or end`, () => waiting(name) || done(turn % 2));
    // What the end still writes has been written.
    if (!waiting(name)) await manager.settleChains.get(ids[turn % 2]);
  }
  const states = campaigns().map((row) => [row.state, row.delivery_reported]);
  const tickets = ledger();
  gating = false;
  await manager.dispose();
  side.close();
  rmSync(root, { recursive: true, force: true });
  return { trace, states, tickets };
}

await record.caseAsync("one final settle beside another", "order", input, play);
record.write();

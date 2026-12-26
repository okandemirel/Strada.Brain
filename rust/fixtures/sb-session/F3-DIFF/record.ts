// Records F3-DIFF 3: the trajectory phase-signal retriever over the real learning store.
// Everything is invented.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TrajectoryPhaseSignalRetriever } from "../../../../src/agent-core/routing/trajectory-phase-signal-retriever.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-session/F3-DIFF");
const NOW = 1_800_000_000_000;
pin({ now: NOW, seed: 1 });
const rand = random(Number(process.env.SB_SEED ?? 3301));
const pick = <T>(list: readonly T[]): T => list[Math.floor(rand() * list.length)]!;
const some = <T>(odds: number, key: string, value: T): Record<string, T> => (rand() < odds ? { [key]: value } : {});

const TASK = "Fix the ferry crash during level generation";
const TASKS = [TASK, "Analyze why the ferry crashes while creating 100 levels", "Write the lantern save system", "Fix the ferry crash", ""];
const WORLD = "root harbour ferry modules lantern systems 9";
const PHASES = ["planning", "executing", "synthesis", "completion-review"];

const phase = () => ({
  phase: pick(PHASES), role: pick(["planner", "executor", "reviewer"]), provider: pick(["alpha", "beta", " Gamma ", ""]),
  source: "tool-turn-affinity", timestamp: NOW - Math.floor(rand() * 9) * 86_400_000,
  ...some(0.8, "status", pick(["approved", "continued", "replanned", "blocked", "failed"])),
  ...some(0.5, "verifierDecision", pick(["approve", "continue", "replan"])),
  ...some(0.2, "phaseVerdict", pick(["clean", "retry", "failure"])),
  ...some(0.2, "phaseVerdictScore", pick([0, 0.25, 0.9, 1, 1.5])),
  ...some(0.3, "retryCount", pick([0, 1, 4])),
  ...some(0.3, "rollbackDepth", pick([0, 2])),
});

const trajectory = (i: number) => ({
  id: `traj_${i}`, sessionId: "session-1", taskDescription: pick(TASKS),
  steps: [], appliedInstinctIds: [], createdAt: NOW - Math.floor(rand() * 60) * 86_400_000, processed: rand() < 0.5,
  outcome: {
    success: rand() < 0.7, totalSteps: 3, hadErrors: false, errorCount: 0, durationMs: 1000, completionRate: 0.8,
    ...some(0.9, "replayContext", {
      ...some(0.7, "projectWorldFingerprint", pick([WORLD, "another world"])),
      phaseTelemetry: Array.from({ length: Math.floor(rand() * 4) }, phase),
    }),
  },
});

const verdict = (i: number, trajectories: number) => ({
  id: `verdict_${i}`, trajectoryId: `traj_${Math.floor(rand() * trajectories)}`, judgeType: pick(["human", "hybrid", "automated", "self"]),
  judgeId: "judge", score: pick([0, 0.1, 0.5, 0.95, 1]), dimensions: { accuracy: 0.5 }, createdAt: NOW - pick([0, 1000, 2000]),
});

for (let world = 0; world < 30; world++) {
  const trajectories = Array.from({ length: 1 + Math.floor(rand() * 12) }, (_, i) => trajectory(i));
  const verdicts = Array.from({ length: Math.floor(rand() * 8) }, (_, i) => verdict(i, trajectories.length));
  const queries = PHASES.map((p) => ({ taskDescription: pick([TASK, TASK, "  ", "save the lantern"]), phase: p, ...some(0.7, "projectWorldFingerprint", WORLD) }));
  const limit = pick([undefined, undefined, 1, 3]);
  const data = JSON.parse(JSON.stringify({ trajectories, verdicts, queries, ...(limit === undefined ? {} : { limit }) }));
  const dir = mkdtempSync(join(tmpdir(), "f3t-"));
  const storage = new LearningStorage(join(dir, "learning.db"));
  storage.initialize();
  for (const t of data.trajectories) storage.createTrajectory(t);
  storage.flush();
  for (const v of data.verdicts) storage.recordVerdict(v);
  const retriever = new TrajectoryPhaseSignalRetriever(storage, limit === undefined ? undefined : { maxTrajectories: limit });
  record.case(`world ${world}`, "signals", data, () => data.queries.map((q: any) => retriever.getSignalsForTask(q)));
  storage.close();
  rmSync(dir, { recursive: true, force: true });
}
record.write();

// The functions of this unit that keep nothing in a database.
import * as verdict from "../../../../src/tasks/test-verdict.js";
import { parseDurationToTimestamp, parseDurationWindow, DURATION_FORMAT_HINT } from "../../../../src/metrics/parse-duration.js";
import { LearningMetrics } from "../../../../src/learning/learning-metrics.js";
import * as replay from "../../../../src/learning/trajectory-replay-match.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { START, DAY, chance, int, pick, plain, setNow, some } from "./world.js";

const record = recorder("sb-records/W4-REC2/pure");
const call = (name: string, op: string, input: any, fn: () => unknown) =>
  record.case(name, op, input, () => {
    const value = fn();
    return value === undefined ? undefined : plain(value);
  });

const PIECES = [
  "PlayMode verification passed", "PlayMode verification FAILED", "EditMode verification passed", "editmode VERIFICATION failed",
  "3 of 17 tests failed", "1 of 1 test failed", "All 17 tests passed", "All 1 test passed", "0 of 0 tests failed",
  "PlayMode tests all passed, but the game threw 2 exceptions", "(unfiltered — the whole PlayMode suite)", "(filter: A.B.C)", "FILTER : x", "Unfiltered",
  ": Game.Tests.Board.Clears, Game.Tests.Board.Falls, Game.Tests.Score.Adds", "Game.Tests.Score.Resets Game.Tests.Score.Adds N.F.T1 N.F.T2 N.F.T3 N.F.T4", "a.b.c Abc.d Xx._y.z9",
  "Unity account is not linked. Run the Unity Link step once", "Unity account link expired or was revoked — re-run the Unity Link step. Detail: " + "é".repeat(150) + "😀😀😀",
  "Unity account is not linked " + "a".repeat(129) + "😀tail \"quoted\"",
  "$ dotnet test", "  $ echo All 3 tests passed", "# All 9 tests passed", "Exit code: 0", "  duration 3s", "⚠ warning", "--- out", "> All 2 tests passed", "$> x", "command: All 4 tests passed",
  "", "  ", "x".repeat(195) + " All 5 tests passed", "y".repeat(190) + "😀😀😀😀😀😀 3 of 4 tests failed", "\ufeff\u00a0All 6 tests passed\r", "\ud800", "noise only",
];
const TOOLS = [undefined, "", " ", "unity_test_run", "mcp__unity__unity_test_run", "  Unity_PlayMode_Verify  ", "unity_verify_change", "dotnet_test", "run_tests", "run_test", "my-run_tests", "xrun_tests",
  "shell_exec", "mcp__x__BASH", "batch_execute", "execute_command", "file_read", "unity_test_results__", "__bash", "a___bash", "unity_playthrough", "unity_editmode_test"];
const NOTE = (await import("../../../../src/agents/autonomy/constants.js")).OTHER_TREE_NOTE_PREFIX;
const text = () => (chance(0.05) ? NOTE : "") + some(PIECES, 5).join(pick(["\n", "\n", " "]));
const evidence = () => ({ content: text(), ...(chance(0.3) ? { isError: chance(0.7) } : {}), ...(TOOLS[int(TOOLS.length)] !== undefined ? { toolName: pick(TOOLS.slice(1) as string[]) } : {}) });

for (let i = 0; i < 500; i++) {
  const list = Array.from({ length: int(4) }, evidence);
  call(`derive ${i}`, "derive", list, () => verdict.deriveTestVerdict(list));
}
for (let i = 0; i < 150; i++) {
  const t = text();
  call(`lines ${i}`, "lines", t, () => verdict.findTestRunLines(t));
  call(`echo ${i}`, "echo", t, () => verdict.withoutEchoedCommand(t));
}
TOOLS.forEach((t, i) => call(`tool ${i}`, "tool", t ?? null, () => [verdict.isGenericRunner(t), verdict.isTestCapableTool(t), verdict.TEST_CAPABLE_TOOL_RE.test(t ?? "")]));

const KEYS = ["done", "task_stuck", "max_steps_reached", "token_budget_exceeded", "cut_short", "error", "provider_quota", "provider_abort", "provider_ask_user", "interrupted"];
for (let i = 0; i < 150; i++) {
  const nodes = Array.from({ length: int(5) }, () => ({
    status: pick(["ok", "failed", "skipped", "cancelled"]), model: pick(["", "  ", "unknown", "m1", "m2"]),
    ...(chance(0.4) ? { terminalKey: pick(KEYS) } : {}), ...(chance(0.4) ? { infrastructureFault: true } : {}),
  }));
  const unverified = pick([undefined, 0, 2, -1, 1.5]);
  call(`nodes ${i}`, "nodes", [nodes, unverified ?? null], () => verdict.runIntegrityOfNodes(nodes as any, unverified));
}
const REASONS = [undefined, "", "task_stuck", "max steps reached", "token budget exceeded", "timeout", "cost cap", "shutting down", "cancelled by user", "provider quota", "ask_user", "nothing known", "[strada:interrupted=system] x"];
let n = 0;
for (const reason of REASONS) for (const status of ["completed", "failed", "blocked"] as const) {
  const model = pick([undefined, "", "unknown", "m"]);
  call(`run ${n++}`, "run", { status, reason, model }, () => verdict.runIntegrityOfRun({ status, reason, model }));
}
const RAW = [null, 5, "x", [], {}, { terminalKeys: [] }, { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [] },
  { terminalKeys: ["done", "error"], worst: "done", source: "legacy-stamp", workerModels: ["a"], nodes: 3, unverifiedNodes: 0, infrastructureErrors: 2, extra: 1 },
  { terminalKeys: ["done"], worst: "bad", source: "spine", workerModels: [] }, { terminalKeys: ["done"], worst: "done", source: "other", workerModels: [] },
  { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [1] }, { terminalKeys: "done", worst: "done", source: "spine", workerModels: [] },
  { terminalKeys: [], worst: "cut_short", source: "spine", workerModels: [], nodes: -1, unverifiedNodes: "1", infrastructureErrors: 0 }];
RAW.forEach((raw, i) => call(`parse ${i}`, "parse", raw, () => verdict.parseRunIntegrity(raw)));

const DURATIONS = ["1d", "7d", "12h", "30m", "0m", "007h", "1w", "", "d", "-1d", "1.5h", "1d ", " 1d", "1D", "١d", "20000d", "30000d", "99999999999999999999d", "104249991d", "104249992d", "9007199254740993m", "150119987579m", "1d\n", DURATION_FORMAT_HINT];
for (const now of [START, 1000]) DURATIONS.forEach((d, i) => call(`duration ${now} ${i}`, "duration", [now, d], () => { setNow(now); return [parseDurationWindow(d), parseDurationToTimestamp(d)]; }));

for (let i = 0; i < 15; i++) {
  const steps = Array.from({ length: int(i === 0 ? 200 : 40) }, () => pick<any>([
    ["done"], ["override"], ["consensus", chance(i === 0 ? 0 : 0.5), pick(["s", "é"]), pick(["r", "why"])], ["outcome", chance(0.5), int(4)], ["now", START + int(100)],
  ]));
  call(`learning ${i}`, "learning", steps, () => {
    setNow(START);
    LearningMetrics.reset();
    const m = LearningMetrics.getInstance();
    for (const [op, a, b, c] of steps) {
      if (op === "done") m.recordReflectionDone();
      else if (op === "override") m.recordReflectionOverride();
      else if (op === "consensus") m.recordConsensusResult({ agreed: a, strategy: b, reasoning: c });
      else if (op === "outcome") m.recordOutcome({ success: a, instinctCount: b });
      else setNow(a);
    }
    const same = LearningMetrics.getInstance() === m;
    return [same, m.getReflectionStats(), m.getConsensusStats(), m.getOutcomeStats()];
  });
}

const WORDS = ["Fix", "the", "BOARD", "clear-bug", "İstanbul", "ſtraße", "K", "42", "éé", "a_b", "\u00a0", "\ufeff", "\u2028", "Ω", "😀", "\ud800", "...", "Ⅻ", "\u1c89", "ﬁ"];
const phrase = () => some(WORDS, 7).join(pick([" ", " ", "  ", "-", "\n"]));
for (let i = 0; i < 120; i++) {
  const value = phrase();
  call(`normalize ${i}`, "normalize", value, () => replay.normalizeTrajectoryReplayText(value));
}
for (let i = 0; i < 80; i++) {
  const l = pick(["", "a b c", "a a b", " a", "a  b", "c d"]), r = pick(["", "a b c", "a", "  ", "d c b a"]);
  call(`similarity ${i}`, "similarity", [l, r], () => replay.tokenSimilarity(l, r));
}
for (let i = 0; i < 300; i++) {
  const task = phrase();
  const world = pick([undefined, "", "w1", " w1 ", "w2", "  "]);
  const context = chance(0.7) ? { ...(chance(0.7) ? { projectWorldFingerprint: pick(["", "w1", " w1\n", "  ", "w2"]) } : {}), ...(chance(0.5) ? { verifierSummary: pick(["", "ok"]) } : {}) } : undefined;
  const createdAt = START - pick([0, DAY, 29 * DAY, 30 * DAY, 45 * DAY, -DAY, int(40 * DAY)]);
  const normalized = replay.normalizeTrajectoryReplayText(chance(0.5) ? task : phrase());
  const options = pick<any>([undefined, {}, { minimumTaskSimilarity: 0 }, { minimumTaskSimilarity: 0.9 }, { recencyWindowDays: 0 }, { recencyWindowDays: 1, minimumTaskSimilarity: 0.5 }]);
  call(`match ${i}`, "match", { task, world: world ?? null, context: context ?? null, createdAt, normalized, options: options ?? null }, () => {
    setNow(START);
    const found = replay.buildTrajectoryReplayMatch({ taskDescription: task, createdAt, outcome: { replayContext: context } as any }, normalized, world, options);
    // `JSON` would turn a NaN score into null.
    return found && { ...found, recencyScore: String(found.recencyScore) };
  });
}
record.write();

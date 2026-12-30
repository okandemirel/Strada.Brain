// Records the pure functions of the task front on inputs drawn from small word pools.
// SB_SEED draws other inputs than the committed ones.
import { recorder, random } from "../../../crates/sb-replay/node/recorder.mjs";
import * as auto from "../../../../src/tasks/auto-resume.js";
import { parseRecoveryIntent } from "../../../../src/tasks/orchestrator-intent-parser.js";
import { isBareRecoveryMessage, reportsRepair } from "../../../../src/tasks/recovery-phrasing.js";
import { terminalMessage, taggedTerminalMessage } from "../../../../src/tasks/terminal-message.js";
import { summariseNodeOutcomes } from "../../../../src/tasks/node-outcome-summary.js";
import { formatPriorProgress } from "../../../../src/tasks/prior-progress.js";
import { buildProviderBenchNotice } from "../../../../src/tasks/provider-bench-notice.js";
import { isReplayPrompt } from "../../../../src/tasks/task-manager.js";

const rand = random(Number(process.env.SB_SEED ?? 7));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(xs: readonly T[]): T => xs[int(xs.length)]!;
const some = <T>(xs: readonly T[], min: number, max: number): T[] =>
  Array.from({ length: min + int(max - min + 1) }, () => pick(xs));

const WORDS = [
  "tekrar dene", "yeniden başlat", "try again", "retry", "Retry", "rerun", "devam et", "devam", "continue",
  "resume", "kaldığın yerden", "where you left off", "bütçeyi artırdım", "arttırdım", "i raised the budget",
  "increased the limit", "budget", "bütçe", "limit", "token", "tokens", "500k", "500 K", "1,5k", "2.5k", "200000",
  "1_000_000 tok", "12 tk", "please", "lütfen", "the task", "it", "and", "then", "İŞE", "ı", "and continue",
  "fixed it", "i fixed the bug", "düzelttim", "hallettim", "it works now", "I’ve", "topped up", "kota",
  "can you", "you", "new feature", "add a menu", "sahne ekle", "?", "!", ",", "\n", "  ", "😀", "\ud800",
  "working on it", "okay", "go ahead", "the previous task", "3", "7m", "x",
];
const sentence = () => some(WORDS, 0, 6).join(pick([" ", " ", ", ", "", ". "]));

const r = recorder("W8-TSK1");
for (let i = 0; i < 600; i++) {
  const ctx = {
    message: sentence(),
    hasPendingCheckpoint: rand() < 0.6,
    lastCheckpointStage: pick([undefined, "budget_exceeded", "provider_failed", "manual_pause"]),
  };
  r.case(`intent ${i}`, "intent", ctx, () => parseRecoveryIntent(ctx as any));
}
const PHRASES = ["retry", "try again", "devam et", "continue", "tekrar dene", "i raised the budget", "bütçeyi artırdım", "resume", ""];
for (let i = 0; i < 300; i++) {
  const input = { message: sentence(), phrases: some(PHRASES, 0, 4) };
  r.case(`bare ${i}`, "bare", input, () => [isBareRecoveryMessage(input.message, input.phrases), reportsRepair(input.message)]);
}
const COUNTS = [0, 1, 2, 3, 4, 5, 9, 10, 11, 2.5, -1];
for (let i = 0; i < 120; i++) {
  const input = { attempts: pick(COUNTS), replans: pick(COUNTS), previousSucceeded: pick(COUNTS), succeeded: pick(COUNTS), budget: rand() < 0.3 };
  r.case(`auto ${i}`, "auto", input, () => ({
    decide: auto.decideAutoResume(input, input.succeeded),
    keep: auto.decideMissionKeepAlive(input.attempts, { budgetExceeded: input.budget }),
    backoff: auto.missionRetryBackoffMs(input.succeeded),
  }));
}
const RETRY = [
  "Auto-retry 3/10 in ~120s", "Transient failure: socket hang up.", "Reaped: no progress signal for 60 minutes.",
  "keep-alive re-armed after restart", "Last blocker: disk full", "Automatic retry 1 of 3", "Partial work: two files",
  "The automatic retry above could not be started", "\n\n", " ", "— ", "I will try again shortly.", "Waiting 30s before retrying.",
  "Retrying the failed steps (1/3).", "Planning a new approach (2/2).", "done", "ü𝔘",
];
for (let i = 0; i < 200; i++) {
  const text = some(RETRY, 0, 5).join(pick([" ", "\n", ". ", "\n\n"]));
  r.case(`strip ${i}`, "strip", { text }, () => auto.stripRetryMachinery(text));
}
for (let i = 0; i < 40; i++) {
  const next = pick([undefined, { action: "resume", attempt: 1 + int(3) }, { action: "replan", attempt: 1 + int(2) }]);
  const input = { message: pick(["", "  ", "blocked: x", "Takıldım."]), next: next ?? null, request: pick(["fix the build", "derlemeyi düzelt lütfen", ""]) };
  r.case(`goal resume ${i}`, "goalResume", input, () => auto.withGoalResume(input.message, next as any, input.request));
}
const REASONS = [null, "", " ", "tag:one", "goal-failed", "A sentence here.", "Not_A_tag", "a-b:c-d:e"];
const OUTPUTS = [null, "", " out ", "Task completed without a final response.", "I could not complete the task.", "tag:one", "text\nmore"];
for (let i = 0; i < 160; i++) {
  const input = { reason: pick(REASONS), output: pick(OUTPUTS), fallback: pick(["fallback", ""]) };
  r.case(`terminal ${i}`, "terminal", input, () => [
    terminalMessage(input.reason, input.output, input.fallback),
    taggedTerminalMessage(input.reason, input.output, input.fallback),
  ]);
}
for (let i = 0; i < 80; i++) {
  const nodes = Array.from({ length: int(4) }, (_, n) => ({
    nodeId: `n${n}`,
    status: pick(["ok", "failed", "skipped"]),
    provider: pick(["alpha", "beta"]),
    output: some(["line", " ", "", "x".repeat(250), "last 😀".repeat(40)], 0, 4).join("\n"),
    ...(rand() < 0.4 ? { blockedReason: pick(["", "  ", " needs a key ", "y".repeat(219) + "😀"]) } : {}),
  }));
  r.case(`nodes ${i}`, "nodes", { nodes }, () => summariseNodeOutcomes(nodes as any));
}
for (let i = 0; i < 60; i++) {
  const touched = some(["a.ts", "dir/b c.cs", "Ünity.asmdef", ""], 0, 4);
  const tail = some(RETRY, 0, 3).join("\n");
  r.case(`prior ${i}`, "prior", { touched, tail }, () => formatPriorProgress(touched, tail));
}
for (let i = 0; i < 80; i++) {
  const prompt = pick(["fix the build", "derlemeyi düzelt ve testleri çalıştır lütfen", "", "Sahne ekle"]);
  const event = {
    provider: pick(["alpha", "beta"]),
    benchedForMs: pick([0, 29_999, 30_000, 90_000, 3_569_999, 3_599_999, 3_600_000, 5_400_000, 86_400_000]),
    reason: pick(["401 unauthorized", "anahtar reddedildi"]),
    continuingOn: pick([undefined, null, "gamma"]),
  };
  r.case(`bench ${i}`, "bench", { prompt, event }, () => buildProviderBenchNotice(prompt, event as any));
}
const PREFACES = [
  "Previous background execution was interrupted.", "The previous plan was attempted and then attempted again",
  "Previous background execution failed or stalled.", "previous background execution was interrupted.", "Original request:",
];
for (let i = 0; i < 30; i++) {
  const prompt = pick(["", " ", "\n\t", "\ufeff", "x "]) + pick(PREFACES) + pick(["", " more"]);
  r.case(`replay ${i}`, "replay", { prompt }, () => isReplayPrompt(prompt));
}
r.write();

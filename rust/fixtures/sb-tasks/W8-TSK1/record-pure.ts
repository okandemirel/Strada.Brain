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
import * as question from "../../../../src/tasks/pending-question.js";
import { BlockAnnouncementHold } from "../../../../src/tasks/block-announcement.js";
import { completedWorkLines } from "../../../../src/tasks/replan-context.js";
import { lineageCancelled } from "../../../../src/tasks/lineage-state.js";
import { staleWakeReason } from "../../../../src/tasks/mission-wake.js";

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

// Unusual strings: casings, marks, spaces and digits of other scripts, lone surrogates.
const CHARS = [
  "İ", "ı", "I", "i\u0307", "\u0307", "K", "ſ", "ß", "ΑΣ", "ﬁ", "é", "e\u0301", "５００", "٣", "²", "\u00a0", "\u0085", "\ufeff",
  "\u180e", "\u200b", "\u2028", "\u3000", "\t", "\r\n", "\0", "\ud83d", "\ude00", "’", "'", "_", "-", ".", ",", "1", "0", "k", "K", "—",
];
const CASES: ((s: string) => string)[] = [
  (s) => s, (s) => s, (s) => s.toUpperCase(), (s) => s.toLocaleUpperCase("tr"), (s) => s.normalize("NFD"), (s) => s.normalize("NFKC"),
  (s) => { const at = int(s.length + 1); return s.slice(0, at) + pick(CHARS) + s.slice(at); },
  (s) => s.replace(/ /g, pick(["\u00a0", "  ", "\n", "-", "\u3000"])),
];
const SPOKEN = [
  ...WORDS, "tekrar başlat", "baştan dene", "tekrar çalıştır", "run it again", "re-run", "kaldığımız yerden", "sürdür", "keep going",
  "daha fazla token", "bütçeyi güncelledim", "limiti yükselttim", "more tokens", "bigger budget", "api key", "anahtarı yeniledim",
  "i've renewed the api keys", "we have topped up my credits", "krediyi biraz daha yükledim", "added some more credits", "bakiye",
  "sorted out the new key", "abonelik limitini güncelledim", "çalışmaya", "durduğumuz yerden", "let's", "go on", "0k", "0,0 k", "999 tokens",
  "1000 tokens", "1,000,000 tokens", "9".repeat(400) + "k", "12_ tok", "1.2.3k", "500km", "tekrar deneyin", "harika", "the job",
];
const odd = (pool: readonly string[], max: number) =>
  some(pool, 0, max).map((s) => pick(CASES)(s)).join(pick([" ", " ", " ", "", ", ", "\u00a0"]));
for (let i = 0; i < 150; i++) {
  const ctx = { message: odd(SPOKEN, 5), hasPendingCheckpoint: rand() < 0.6, lastCheckpointStage: pick([undefined, "budget_exceeded"]) };
  r.case(`odd intent ${i}`, "intent", ctx, () => parseRecoveryIntent(ctx as any));
}
for (let i = 0; i < 60; i++) {
  const input = { message: odd(SPOKEN, 18), phrases: some(PHRASES, 0, 9) };
  r.case(`odd bare ${i}`, "bare", input, () => [isBareRecoveryMessage(input.message, input.phrases), reportsRepair(input.message)]);
}
const MACHINERY = [
  ...RETRY, "Restart re-arm — failure retries still at 8/10.", "could not resubmit after backoff — keep-alive re-armed after restart — later.",
  "KEEP-ALIVE RE-ARMED AFTER RESTART", "Reaped: no end", "Transient failure — worker crashed.", "Auto-retry 10/10 in ~600s.",
  "Retrying automatically now (automatic retry 1); finished steps are kept.", "İş otomatik olarak yeniden deneniyor (otomatik deneme 2)",
  "Son deneme yeni bir adım bitirmediği için", "The last retry finished no new step, so", ".", "-", "— — .", "\r",
];
for (let i = 0; i < 80; i++) {
  const text = odd(MACHINERY, 6);
  r.case(`odd strip ${i}`, "strip", { text }, () => auto.stripRetryMachinery(text));
}
for (let i = 0; i < 50; i++) {
  const word = () => pick([null, "", "blocked", "blocked:ask_user", "blocked:ask user", "a:", "a::b", "Blocked:x", "a1_-:_-9", "tag:one", odd(["tag:one", "words"], 2)]);
  const input = { reason: word(), output: word(), fallback: pick(["fallback", " "]) };
  r.case(`odd terminal ${i}`, "terminal", input, () => [
    terminalMessage(input.reason, input.output, input.fallback),
    taggedTerminalMessage(input.reason, input.output, input.fallback),
  ]);
}
for (let i = 0; i < 40; i++) {
  const prompt = pick(["fix the build", "derlemeyi düzelt lütfen", "\ud800", "İŞ"]);
  const event = {
    provider: pick(["alpha", "", "ü😀"]),
    benchedForMs: pick([-1, 0.5, 45_000, 90_000.5, 3_600_000.5, 5_399_999, 1e21, NaN, Infinity]),
    reason: pick(["", "\ud800 x", "line\nmore"]),
    continuingOn: pick([undefined, null, "", "gamma"]),
  };
  r.case(`odd bench ${i}`, "bench", { prompt, event }, () => buildProviderBenchNotice(prompt, event as any));
}

const NOTICES = [question.QUESTION_NOTICE, question.GATE_QUESTION_NOTICE, question.CAMPAIGN_QUESTION_NOTICE];
for (let i = 0; i < 40; i++) {
  const input = {
    campaignId: pick([undefined, "", "k1"]),
    gate: rand() < 0.5,
    reason: pick([undefined, "", "blocked", "blocked:question", "blocked:ask_user", "Blocked:question", "blocked:question "]),
    result: pick([undefined, "", "text", ...NOTICES.map((n) => `Which?\n\n${n}`), NOTICES[0]!.slice(0, -1), NOTICES[0]!.toUpperCase()]),
    line: pick(["n1 blocked on a: blocked:question", "ASK_USER", "Blocked:Quest\u0131on", "blocked: question", ""]),
  };
  r.case(`question ${i}`, "question", input, () => [
    question.questionNoticeFor({ campaignId: input.campaignId }, input.gate),
    question.awaitsAnswer(input.reason),
    question.stoppedOnQuestion(input.result),
    question.unattendedNote({ result: input.result }),
    question.QUESTION_CODE_RE.test(input.line),
  ]);
}
for (let i = 0; i < 30; i++) {
  const nodes = Array.from({ length: int(16) }, (_, n) => ({
    id: `n${n}`, task: pick(["step", "\ud800", ""]) + n, status: pick(["completed", "completed", "failed", "pending"]),
    ...(rand() < 0.6 ? { result: pick(["", "ok", "r".repeat(159) + "😀", " "]) } : {}),
  }));
  const input = { root: pick(["n0", "n1", "other"]), nodes: rand() < 0.1 ? null : nodes };
  r.case(`completed ${i}`, "completed", input, () =>
    completedWorkLines(input.nodes === null ? null : ({ rootId: input.root, nodes: new Map(nodes.map((n) => [n.id, n])) } as any)));
}
for (let i = 0; i < 50; i++) {
  const steps = Array.from({ length: 1 + int(6) }, (_, n) => ({
    do: pick(["block", "block", "notice", "open", "openThrows", "close"]), id: pick(["a", "a", "b"]), text: `t${n}`,
  }));
  const input = { steps, failAt: pick([-1, -1, 0, 1, 2]) };
  r.case(`hold ${i}`, "hold", input, () => {
    const said: string[] = [];
    let sent = 0;
    const hold = new BlockAnnouncementHold((id, text) => {
      said.push(`${id} ${text}`);
      if (sent++ === input.failAt) throw new Error(`emit ${text}`);
    });
    // "open" runs the steps up to its "close" inside a scope.
    const run = (at: number): number => {
      for (; at < steps.length; at++) {
        const step = steps[at]!;
        if (step.do === "close") return at;
        try {
          if (step.do === "open" || step.do === "openThrows") {
            hold.once(step.id, () => {
              at = run(at + 1);
              if (step.do === "openThrows") throw new Error(`inside ${step.text}`);
            });
          } else hold.announce(step.id, step.text, step.do as "block");
        } catch (error: any) {
          said.push(`threw ${error.message}`);
        }
      }
      return at;
    };
    run(0);
    return said;
  });
}
const STATUSES = [undefined, "pending", "executing", "paused", "blocked", "completed", "failed", "cancelled", "odd"];
const optional = (row: object) => Object.fromEntries(Object.entries(row).filter(([, value]) => value !== undefined));
for (let i = 0; i < 60; i++) {
  const count = pick([1, 1, 2, 2, 3, 3, 5, 5, 49, 50, 51, 52]);
  const last = pick([undefined, "", "gone", "r0", "bad"]);
  const rows = Array.from({ length: count }, (_, n) => optional({
    id: `r${n}`,
    status: n === count - 1 ? pick(STATUSES) : pick(count > 5 ? ["failed"] : STATUSES),
    parentId: n + 1 < count ? `r${n + 1}` : last,
    cancelReason: pick([undefined, "superseded", "user"]),
    ...(rand() < 0.2 ? { result: pick(["", "r"]) } : {}),
    ...(rand() < 0.2 ? { error: pick(["", "e"]) } : {}),
  }));
  const read = new Map(rows.map((row: any) => [row.id, row]));
  const manager = {
    getStatus(id: string) {
      if (id === "bad") throw new Error("unreadable");
      return read.get(id) ?? null;
    },
  };
  const input: any = {
    rows,
    manager: rand() < 0.9,
    task: optional({ id: pick(["r0", "r0", "r1", "gone", "bad"]), status: pick([undefined, undefined, "cancelled", "blocked"]), parentId: pick([undefined, undefined, "r1", ""]), cancelReason: pick([undefined, "superseded"]) }),
    tip: pick([null, null, optional({ id: pick(["", "r0", "r9"]), status: pick(STATUSES), result: pick([undefined, "", "r"]), error: pick([undefined, "", "e"]) })]),
    tipThrows: rand() < 0.05,
  };
  r.case(`lineage ${i}`, "lineage", input, () => [
    lineageCancelled(input.manager ? manager : undefined, input.task, () => {
      if (input.tipThrows) throw new Error("no tip");
      return input.tip;
    }),
    staleWakeReason(input.manager ? manager : undefined, input.task, input.tip),
  ]);
}
for (const submit of ["task", "null", "throws"]) {
  for (const failing of ["", "explain", "report"]) {
    const input = { submit, failing };
    r.case(`promised ${submit} ${failing}`, "promised", input, () => {
      const said: string[] = [];
      const started = auto.submitPromisedResume(
        () => {
          if (submit === "throws") throw new Error("no slot");
          return submit === "task" ? {} : null;
        },
        (notice) => { said.push(notice); if (failing === "explain") throw new Error("x"); },
        (error: any) => { said.push(`report ${error.message}`); if (failing === "report") throw new Error("x"); },
      );
      return [started, ...said];
    });
  }
}
r.write();

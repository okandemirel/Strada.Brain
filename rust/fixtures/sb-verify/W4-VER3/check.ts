// The independent check's cases that `record.ts` does not reach: the instant a log line's text
// is read as, a failed path and its answer in many spellings, the notices of more than 512 runs.
// `$T` is the world's folder; `$T/link` is a link to the project `$T/p`.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { buildAutonomyDeflectionGate, collectCompletionReviewEvidence, shouldRunCompletionReview } from "../../../../src/agents/autonomy/completion-review.js";
import { settleFailureReport } from "../../../../src/agents/autonomy/failure-settlement.js";
import { planVerifierPipeline, resetNoWorkEvidenceGates } from "../../../../src/agents/autonomy/verifier-pipeline.js";
import {
  recordUnverifiedNotice, resetUnverifiableState, takeUnverifiedNotice, unverifiableRunKey, withUnverifiedNotice,
} from "../../../../src/agents/autonomy/verifier-pipeline-unverifiable.js";
import { decideInteractionBoundary } from "../../../../src/agents/autonomy/visibility-boundary.js";
import { maskDir, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-verify/W4-VER3");
const verification = {
  pendingFiles: [], touchedFiles: [], hasCompilableChanges: false, lastBuildOk: null, lastVerificationAt: null,
  unityConsoleErrors: [], unityErrorResolutionAttempts: 0, buildGateExhausted: false,
};
const sets = () => ({ ...verification, pendingFiles: new Set<string>(), touchedFiles: new Set<string>() }) as never;
const evidenceOf = ({ verificationState: _state, recentFailureRetries: _retries, ...rest }: any) => rest;

// A line is read from its own instant on: at the instant it is in, a millisecond later it is out.
const stamps = [
  "2026-01-02T03:04:05.6789Z", "2026-01-02T03:04:05+03:00", "2026-01-02 03:04:05 +0300", "2026-01-02 03:04:05 GMT+3", "2026-01-02",
  "2 January 2026 10:00 UTC", "Fri, 02 Jan 2026 03:04:05 GMT", "Fri Jan 02 2026 03:04:05 GMT+0300 (Türkiye)", "2026", "2026-01",
  "2026-02-30T00:00:00Z", "2026-13-01T00:00:00Z", "2026-01-02T24:00:00Z", "2026-01-02T24:00:01Z", "2026-01-02T3:04:05Z", "2026-01-02 03:04:05Z",
  "2026-01-02 03:04:05 EST", "2026-01-02 12:00 AM UTC", "2026-01-02 13:00 PM UTC", "2026-01-02 03:04:05,678Z", "-000001-01-01T00:00:00Z",
  "-000000-01-01T00:00:00Z", "+275760-09-13T00:00:00.001Z", "", "2026-01-02t03:04:05z", "2026-01-02\u00a003:04:05Z", "Ocak 2 2026", "12:30",
];
stamps.forEach((timestamp, i) => {
  const at = Date.parse(timestamp);
  for (const startedAt of Number.isNaN(at) ? [-8.64e15] : [at, at + 1]) {
    const logs = [{ timestamp, level: "error", message: "x chat-1" }];
    record.case(`stamp-${i}-${startedAt}`, "evidence", ["t", [], verification, logs, startedAt, "", ""], () => {
      const evidence = collectCompletionReviewEvidence({
        state: { taskDescription: "t", stepResults: [] } as never, verificationState: sets(), logEntries: logs as never, chatId: "chat-1", taskStartedAtMs: startedAt,
      });
      return [evidenceOf(evidence), shouldRunCompletionReview(evidence, "", ""), buildAutonomyDeflectionGate("", evidence, ""), []];
    });
  }
});

type Entry = readonly [kind: "file" | "dir", path: string, content?: string];
const tree: Entry[] = [["file", "README.md", "# p\n"], ["dir", "notes"], ["file", "inner/README.md", "x"]];
const build = (root: string, entries: readonly Entry[]) => {
  for (const [kind, path, content = ""] of entries) {
    const full = join(root, path);
    mkdirSync(kind === "dir" ? full : dirname(full), { recursive: true });
    if (kind === "file") writeFileSync(full, content);
  }
};
const step = (targetPath: string, success: boolean, timestamp: number) =>
  ({ toolName: "file_write", success, summary: success ? "ok" : "Error: ENOTDIR", timestamp, targetPath, inputSignature: String(timestamp) });
const failed = [
  "README.md/lantern.txt", "README.md\\x\\lantern.txt", "$T/link/README.md/lantern.txt", "notes/../README.md//lantern.txt", " ./README.md/lantern.txt ",
  "inner/README.md/lantern.txt", "gone/lantern.txt", "README.md/x/../../lantern.txt",
];
const answers = ["notes/lantern.txt", "a\\lantern.txt", "$T/link/notes/lantern.txt", "$T/p/./lantern.txt", "lantern.txt/", "../lantern.txt"];
const before = [undefined, "$T/link/README.md", "x/../README.md", "$T/elsewhere/a", "inner"];
const tasks = [
  "Create notes/lantern.txt", "Create it", "(notes/lantern.txt).", "$T/link/notes/lantern.txt", "énotes/lantern.txt", "docs/lantern.txt, notes/lantern.txt",
  "notes/lantern.txt-x", "./lantern.txt", "LANTERN.TXT",
];
let number = 0;
const pathCase = (failure: string, answer: string, earlier: string | undefined, task: string) => {
  const call = {
    prompt: "Create it", draft: "Wrote it.", taskDescription: task,
    steps: [...(earlier === undefined ? [] : [step(earlier, true, 1000)]), step(failure, false, 1001), step(answer, true, 1002)],
    verification, type: "implementation", buildGate: null, conformanceGate: null, logs: [], chatId: "c", startedAt: 1000, buildTools: null,
    tools: ["file_read", "file_write"], projectPath: number % 3 === 0 ? "link" : "p", toolsRoot: null,
  };
  record.case(`path-${number++}`, "pipeline", [tree, [call]], () => {
    resetNoWorkEvidenceGates();
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "w4ver3-")));
    try {
      build(join(dir, "p"), tree);
      symlinkSync("p", join(dir, "link"));
      const placed = (text: string) => text.split("$T").join(dir);
      const state = { taskDescription: placed(task), stepResults: call.steps.map((s) => ({ ...s, targetPath: placed(s.targetPath) })) };
      const plan = planVerifierPipeline({
        prompt: call.prompt, draft: call.draft, state: state as never, task: { type: call.type } as never, verificationState: sets(), buildVerificationGate: null,
        conformanceGate: null, logEntries: [], chatId: "c", taskStartedAtMs: 1000, availableToolNames: call.tools, projectPath: `${dir}/${call.projectPath}`,
      });
      const notice = takeUnverifiedNotice("c", 1000);
      const boundary = decideInteractionBoundary({
        prompt: call.prompt, workerDraft: call.draft, visibleDraft: call.draft, task: { type: call.type } as never, evidence: plan.evidence, canInspectLocally: true,
        terminalFailureReported: plan.evidence.hasTerminalFailureReport,
      });
      const settled = settleFailureReport({ ...plan, decision: plan.initialDecision }, call.draft, boundary);
      const { evidence, ...rest } = plan;
      const result = { ...rest, evidence: evidenceOf(evidence), notice: notice ?? null, again: null, final: withUnverifiedNotice(call.draft, notice), settled };
      return [JSON.parse(maskDir(JSON.stringify(result), dir))];
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
};
for (const failure of failed) for (const answer of answers) pathCase(failure, answer, undefined, "Create it");
for (const earlier of before) for (const task of tasks) pathCase(failed[0]!, answers[0]!, earlier, task);

// Set, set again, cleared and taken, over more runs than are kept.
const notices: string[][] = [];
for (let i = 0; i < 520; i++) {
  notices.push(["set", `r${i}`, `n${i}`]);
  if (i % 7 === 0) notices.push(["set", `r${i >> 1}`, "again"]);
  if (i % 50 === 0) notices.push(["clear", `r${i >> 2}`], ["take", `r${i >> 3}`]);
}
notices.push(["set", "r599", "last"]);
record.case("notices", "notices", [notices], () => {
  resetUnverifiableState();
  const out: (string | null)[] = [];
  for (const [what, run, notice] of notices as [string, string, string?][]) {
    if (what === "take") out.push(takeUnverifiedNotice(run, 1) ?? null);
    else recordUnverifiedNotice(unverifiableRunKey(run, 1), notice);
  }
  for (let i = 0; i < 600; i++) out.push(takeUnverifiedNotice(`r${i}`, 1) ?? null);
  resetUnverifiableState();
  return out;
});

record.write();

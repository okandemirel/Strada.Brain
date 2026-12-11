/**
 * A shell_exec step counts as a check by the command it ran, never by the
 * words of its output (#100).
 *
 * The completion review's verificationStepCount feeds the unverifiable-exit
 * table's "a check already ran in this run" row. Its shell branch read the
 * first 200 characters of the output, and those carry the error recovery's
 * own "Check stack trace … re-run to verify" hint and temp paths such as
 * "strada-vitest-…": a crashed `node app.js` with a short stderr counted as a
 * check (verdict: failed), and the same crash with a long trace did not.
 *
 * Each step goes the way a run records it: the tool result as the
 * orchestrator hands it on (the error recovery's injection appended), then
 * recordStepResultsAndCheckReflection, then collectCompletionReviewEvidence.
 */
import { describe, expect, it } from "vitest";
import { AgentPhase, type AgentState } from "../agent-state.js";
import { recordStepResultsAndCheckReflection } from "../orchestrator-loop-utils.js";
import { appendToSanitizedToolResult } from "../orchestrator-runtime-utils.js";
import type { ToolCall, ToolResult } from "../providers/provider-core.interface.js";
import { collectCompletionReviewEvidence } from "./completion-review.js";
import { ErrorRecoveryEngine } from "./error-recovery.js";

/** What the old reading counted as a check in a step's summary. */
const OUTPUT_WORDS_RE = /\b(?:test|build|check|lint|typecheck|verify|compile|tsc|eslint|vitest|jest|pytest)\b/iu;

function emptyState(): AgentState {
  return {
    phase: AgentPhase.EXECUTING,
    taskDescription: "Make app.js print LANTERN",
    iteration: 0,
    plan: null,
    stepResults: [],
    failedApproaches: [],
    reflectionCount: 0,
    lastReflection: null,
    consecutiveErrors: 0,
    learnedInsights: [],
  };
}

/** shell_exec's own result format: the echo, the footer, then the streams. */
function shellOutput(command: string, exitCode: number, streams: { stdout?: string; stderr?: string }): string {
  const parts = [`$ ${command}`, `Exit code: ${exitCode} | Duration: 40ms`];
  if (streams.stdout) parts.push(`\n--- stdout ---\n${streams.stdout}`);
  if (streams.stderr) parts.push(`\n--- stderr ---\n${streams.stderr}`);
  return parts.join("\n");
}

interface ShellRun {
  readonly input: Record<string, unknown>;
  readonly content: string;
  readonly isError: boolean;
}

const shellRun = (command: string, exitCode: number, streams: { stdout?: string; stderr?: string }): ShellRun => ({
  input: { command },
  content: shellOutput(command, exitCode, streams),
  isError: exitCode !== 0,
});

/** The result as the orchestrator hands it on: the error recovery's injection appended (orchestrator-tool-execution). */
function asHandedOn(call: ToolCall, result: ToolResult): ToolResult {
  const analysis = new ErrorRecoveryEngine().analyze(call.name, result);
  return analysis ? { ...result, content: appendToSanitizedToolResult(result.content, analysis.recoveryInjection) } : result;
}

function recorded(runs: readonly ShellRun[]): AgentState {
  const toolCalls: ToolCall[] = runs.map((run, i) => ({ id: `call_${i}`, name: "shell_exec", input: run.input }));
  const toolResults = runs.map((run, i) =>
    asHandedOn(toolCalls[i]!, { toolCallId: `call_${i}`, content: run.content, isError: run.isError }));
  return recordStepResultsAndCheckReflection({
    agentState: emptyState(),
    toolCalls,
    toolResults,
    reflectInterval: 3,
  }).agentState;
}

function verificationStepCount(state: AgentState): number {
  return collectCompletionReviewEvidence({
    state,
    verificationState: {
      pendingFiles: new Set(),
      touchedFiles: new Set(),
      hasCompilableChanges: false,
      lastBuildOk: null,
      lastVerificationAt: null,
    },
    logEntries: [],
    chatId: "chat-lantern",
    taskStartedAtMs: 0,
  }).verificationStepCount;
}

/** A program run whose short stderr makes the error recovery append "Check stack trace … re-run to verify". */
const CRASH_WITH_RECOVERY_HINT = shellRun("node app.js", 1, { stderr: "ReferenceError: lantern is not defined\n" });
/** A program run whose trace names the test run's temp root. */
const CRASH_IN_TEMP_ROOT = shellRun("node app.js", 1, {
  stderr: "/tmp/strada-vitest-k3/app.js:1\nconsole.log(lantern.glow)\n            ^\n\nReferenceError: lantern is not defined\n",
});

describe("a shell_exec step is a check by the command it ran (#100)", () => {
  it.each([
    ["a crash with a short stderr, and the error recovery's hint", CRASH_WITH_RECOVERY_HINT],
    ["a crash whose trace names a strada-vitest temp path", CRASH_IN_TEMP_ROOT],
  ])("%s is not a check", (_label, run) => {
    const state = recorded([run]);
    const summary = state.stepResults[0]?.summary ?? "";
    // The fixture is the case: the head a step keeps carries the words the old reading counted.
    expect(summary).toMatch(OUTPUT_WORDS_RE);
    expect(state.stepResults[0]?.command).toBe("node app.js");
    expect(verificationStepCount(state)).toBe(0);
  });

  it.each([
    ["ls tests/", "lantern.test.js\nglow.test.js\n"],
    ["mkdir build", ""],
    ["cat check.log", "lint ok, build ok, test ok\n"],
    ["grep test src/app.js", "// test the lantern glow\n"],
    ["echo npm test", "npm test\n"],
  ])("%j names a check word but runs no check", (command, stdout) => {
    const state = recorded([shellRun(command, 0, stdout ? { stdout } : {})]);
    expect(state.stepResults[0]?.summary).toMatch(OUTPUT_WORDS_RE);
    expect(verificationStepCount(state)).toBe(0);
  });

  it.each([
    ["npm test", "Tests  12 passed (12)\n"],
    ["pytest", "============ 4 passed in 0.12s ============\n"],
    ["cd app && npm test", "Tests  12 passed (12)\n"],
    ["npm run typecheck", ""],
    ["npm run lint", ""],
    ["npm run build", "built in 1.2s\n"],
    ["npx vitest run", "Tests  12 passed (12)\n"],
    ["npx jest", "Tests:       3 passed, 3 total\n"],
    ["npx tsc --noEmit", ""],
    ["tsc", ""],
    ["python -m pytest -q", "4 passed in 0.12s\n"],
    ["python -m unittest", "Ran 4 tests in 0.002s\n\nOK\n"],
    ["python manage.py test", "Ran 4 tests in 0.010s\n\nOK\n"],
    ["go test ./...", "ok  \tlantern\t0.01s\n"],
    ["go vet ./...", ""],
    ["go build ./...", ""],
    ["cargo test", "test result: ok. 4 passed; 0 failed\n"],
    ["cargo check", "Finished dev [unoptimized] target(s) in 0.4s\n"],
    ["make test", "4 passed\n"],
    ["dotnet build", "Build succeeded.\n    0 Warning(s)\n    0 Error(s)\n"],
    ["dotnet test", "Passed!  - Failed: 0, Passed: 4, Skipped: 0, Total: 4\n"],
  ])("%j is a check", (command, stdout) => {
    const state = recorded([shellRun(command, 0, stdout ? { stdout } : {})]);
    expect(verificationStepCount(state)).toBe(1);
  });

  it("a failing check still counts: it ran and answered red", () => {
    const state = recorded([shellRun("npm test", 1, { stdout: "Tests  1 failed | 11 passed (12)\n" })]);
    expect(verificationStepCount(state)).toBe(1);
  });

  it("a shell step with no recorded command is not a check, whatever its summary says", () => {
    const state: AgentState = {
      ...emptyState(),
      stepResults: [
        { toolName: "shell_exec", success: true, summary: "$ npm test\nExit code: 0 | Duration: 900ms\n\n--- stdout ---\nTests  12 passed (12)", timestamp: 1 },
      ],
    };
    expect(verificationStepCount(state)).toBe(0);
  });

  it("only shell_exec steps record a command", () => {
    const state = recordStepResultsAndCheckReflection({
      agentState: emptyState(),
      toolCalls: [
        { id: "a", name: "file_write", input: { path: "app.js", content: "x", command: "npm test" } },
        { id: "b", name: "shell_exec", input: { command: 42 } },
      ],
      toolResults: [
        { toolCallId: "a", content: "written" },
        { toolCallId: "b", content: "Error: 'command' must be a string, got number", isError: true },
      ],
      reflectInterval: 3,
    }).agentState;
    expect(state.stepResults.map((step) => "command" in step)).toEqual([false, false]);
  });
});

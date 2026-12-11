/**
 * Golden run of the failure paths: what the loop does when something goes
 * wrong, through the REAL bootstrap with only the edges of the process
 * replaced (src/tests/helpers/golden-run-harness.ts says what, and why).
 *
 * golden-run.test.ts pins the happy path. The paths that break most often
 * were seen only in a live run. Each run here pins one of them — every
 * provider call in order, what the tools reported, what reached the project,
 * what the user read, and how the task was recorded:
 *
 * 1. A short request never meets the supervisor: one worker, then the review
 *    of its draft.
 * 2. The supervisor throws. The orchestrator catches it and one worker runs
 *    the request. What the user is told about it is pinned.
 * 3. Everything fails once. The planner answers in prose and is asked again;
 *    a node names four writes while planning, which the phase gate refuses
 *    and its verifier is not shown as tool errors;
 *    a node's write is refused for its target, and the node writes the right
 *    path and finishes; the provider drops two calls of the next node, which
 *    is asked again at once without streaming and then on its next turn.
 * 4. A node's write fails at run time and its next write succeeds. No tool
 *    this run has can verify that, and the project holds only documents, so
 *    shell_exec has nothing to check: the node finishes at once: no ask, no block, no
 *    re-run. The system itself puts "Not verified: …" under its answer.
 * 5. The same failure in a run whose registry holds a tool that runs a check.
 *    The failure waits for that verification whatever the draft says, the
 *    node is blocked, and the blocked goal is resumed without waiting for a
 *    person and the node runs again.
 * 6. The worker is slow. With the progress heartbeat off, as every run
 *    starts, the chat reads only the answer however long the worker takes;
 *    with it on, the real heartbeat path sends the user a progress message
 *    before the answer.
 * 7. A short request whose write fails and is written where it belongs, and whose worker says
 *    it verified the work. Nothing ran a check: the worker is asked once to
 *    report honestly, still claims it, and the chat reads its answer with
 *    the system's "Not verified: …" under it.
 * 8. A node makes a program through shell_exec in its workspace lease, runs
 *    it, sees it crash, fixes it and runs the same command again. No tool it
 *    was offered runs a check, but the tree its tools wrote in holds code: the
 *    exit of run 4 stays shut, the gate asks for a verification, and the chat
 *    reads the worker's honest report with no system notice under it.
 *
 * When a deliberate change alters the calls a run makes, the failure names
 * the step it expected and the call it got. Update that run's script in the
 * same commit and say in the message what changed in the loop and why.
 */

import { describe, it, expect, vi } from "vitest";
import { existsSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import { join } from "node:path";

vi.mock("../../agents/providers/provider-registry.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).scriptedProviderRegistry(original));
vi.mock("../../core/bootstrap-channels.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).scriptedChannels(original));
vi.mock("../../vault/framework-vault-targets.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).noFrameworkVaultTargets(original));
// The real verifier, observed: run 8 reads the decision table of each verdict it made.
vi.mock("../../agents/autonomy/verifier-pipeline.js", { spy: true });

import {
  offers,
  requires,
  say,
  textOf,
  toolResultIds,
  type ProviderCall,
  type Step,
} from "../helpers/golden-run-edges.js";
import {
  GOLDEN_RUN_TIMEOUT_MS,
  GOLDEN_WORKING_DIR,
  isolationDisabled,
  runGolden,
  settledWhenAnswered,
} from "../helpers/golden-run-harness.js";
import { TERMINAL_STATUSES, TaskStatus, type Task } from "../../tasks/types.js";
import { ToolRegistry } from "../../core/tool-registry.js";
import { SupervisorBrain } from "../../supervisor/supervisor-brain.js";
import { AgentPhase } from "../../agents/agent-state.js";
import { phaseWriteRefusal } from "../../agent-core/engine/phase-write-access.js";
import * as verifierPipeline from "../../agents/autonomy/verifier-pipeline.js";
import { isStrictlyInside } from "../../common/path-containment.js";

// ─── Script pieces ───────────────────────────────────────────────────────────

const writeCall = (id: string, path: string, content: string) =>
  ({ id, name: "file_write", input: { path, content } });

/** The worker's prompt starts with its task. */
const isWorkerOn = (task: string) =>
  (call: ProviderCall): string | false =>
    !textOf(call.messages[0]).startsWith(task) && `the worker's task is not "${task.slice(0, 60)}…"`;

/** A fresh worker run: its first turn carries only the task. */
const isFirstTurn = (call: ProviderCall): string | false =>
  call.messages.length !== 1 && `the run is not fresh: ${call.messages.length} message(s)`;

const lastSays = (call: ProviderCall, marker: string): string | false =>
  !textOf(call.messages.at(-1)).includes(marker) && `the last message does not say "${marker}"`;

const carriesResult = (call: ProviderCall, id: string): string | false =>
  !toolResultIds(call.messages.at(-1)).includes(id) && `the last message carries no result for ${id}`;

function planStep(step: string, task: string): Step {
  return {
    step,
    check: (call) =>
      requires([
        isWorkerOn(task)(call),
        isFirstTurn(call),
        // One tool list in every phase (phase-write-access.ts): a write called now is refused.
        !offers(call, "file_write") && "the planning turn does not offer file_write",
      ]),
    reply: say("Plan: write the file with file_write, then report."),
  };
}

function actStep(
  step: string,
  task: string,
  writes: ReturnType<typeof writeCall>[],
  extra?: (call: ProviderCall) => string | false,
): Step {
  return {
    step,
    check: (call) =>
      requires([isWorkerOn(task)(call), !offers(call, "file_write") && "file_write is not offered", extra?.(call) ?? false]),
    reply: { text: "", toolCalls: writes, stopReason: "tool_use" },
  };
}

function reportStep(step: string, task: string, callIds: readonly string[], done: string): Step {
  return {
    step,
    check: (call) => requires([isWorkerOn(task)(call), ...callIds.map((id) => carriesResult(call, id))]),
    reply: say(done),
  };
}

function decomposeStep(step: string, request: string, reply: string, retry = false): Step {
  return {
    step,
    check: (call) => {
      const prompt = textOf(call.messages.at(-1));
      return requires([
        !prompt.includes("Decompose this task into sub-goals") && "this is not the goal decomposer",
        !prompt.includes(request) && "the decomposer is not given the request",
        retry && !prompt.startsWith("Previous attempt failed to produce valid JSON") &&
          "the second attempt does not say why the first was refused",
      ]);
    },
    reply: say(reply),
  };
}

const twoNodes = (first: string, second: string): string =>
  JSON.stringify({
    nodes: [
      { id: "s1", task: first, dependsOn: [], needsFurtherDecomposition: false },
      { id: "s2", task: second, dependsOn: ["s1"], needsFurtherDecomposition: false },
    ],
  });

/**
 * A worker that runs outside the supervisor has its final draft reviewed
 * before the user sees it, against the request it was given. Measured
 * 2026-11-06: the review's "User request" was the session's last user-role
 * message, which after a tool call is a tool result (no text) or a system
 * nudge, so the reviewer judged the draft without the request.
 */
function visibilityReviewStep(step: string, request: string, draft: string): Step {
  return {
    step,
    check: (call) => {
      const prompt = textOf(call.messages.at(-1));
      return requires([
        !prompt.startsWith("Decide whether the current worker draft is safe to surface") && "this is not the visibility review",
        !prompt.includes(`User request:\n${request}\n`) && `the reviewer is not shown the request "${request.slice(0, 60)}…"`,
        !prompt.includes(`Candidate visible draft:\n${draft}`) && `the reviewer is not shown "${draft}"`,
      ]);
    },
    reply: say('{"decision":"allow","reason":"the requested files are written"}'),
  };
}

function verifyStep(node: string, done: string): Step {
  return {
    step: `${node}: verify`,
    check: (call) => {
      const prompt = textOf(call.messages.at(-1));
      return requires([
        !prompt.startsWith("Review this supervisor worker result") && "this is not the node verifier",
        !prompt.includes(`Worker output:\n${done}`) && `the verifier is not shown "${done}"`,
      ]);
    },
    reply: say('{"verdict":"approve"}'),
  };
}

/**
 * The node verifier is shown the node's tool errors, at most four of them. A write the phase
 * gate refused ran nothing and is not one; a write the tool itself refused is.
 * Measured 2026-11-11 (QA): four writes refused while planning took all four places, and a
 * real failure after them was not shown.
 */
function verifyShowsToolErrors(node: string, done: string, shows: string, hides: string): Step {
  const base = verifyStep(node, done);
  return {
    ...base,
    check: (call) => {
      const prompt = textOf(call.messages.at(-1));
      const errors = prompt.split("Tool errors:\n")[1] ?? "";
      return requires([
        base.check(call),
        !errors.includes(shows) && `the verifier's tool errors do not show "${shows}"`,
        prompt.includes(hides) && `the verifier is shown "${hides.slice(0, 60)}…"`,
      ]);
    },
  };
}

// ─── Run 1: a short request ──────────────────────────────────────────────────

/** Under 60 characters: the classifier rates it simple, so no supervisor is asked and no plan is decomposed. */
const SHORT_REQUEST = "Create notes/gamma.txt containing the word GAMMA.";
const GAMMA_DONE = "Wrote notes/gamma.txt.";

const SHORT_SCRIPT: readonly Step[] = [
  planStep("gamma: plan", SHORT_REQUEST),
  actStep("gamma: act", SHORT_REQUEST, [writeCall("call_gamma", "notes/gamma.txt", "GAMMA\n")]),
  reportStep("gamma: report", SHORT_REQUEST, ["call_gamma"], GAMMA_DONE),
  visibilityReviewStep("gamma: review the draft", SHORT_REQUEST, GAMMA_DONE),
];

// ─── Run 2: the supervisor throws ────────────────────────────────────────────

/** 120+ characters: the classifier rates it complex, so the supervisor is asked first. */
const FALLBACK_REQUEST =
  "Create two plain text files in the project: notes/delta.txt containing the word DELTA, " +
  "and notes/omega.txt containing the word OMEGA. Nothing else.";
const FALLBACK_DONE = "Wrote notes/delta.txt and notes/omega.txt.";
/** What the supervisor fails with. The orchestrator catches it and hands the request to one worker. */
const SUPERVISOR_FAULT = "golden run: the supervisor failed before planning";
/** The one sentence the user is told when the supervisor fails and one worker takes the request over. */
const FALLBACK_NOTICE = "Planning across several agents failed, so one agent is handling this request on its own.";
/** The note the task record keeps of it: what failed, and with which error. */
const FALLBACK_NOTE = `Supervisor failed; one agent takes the request over. Error: ${SUPERVISOR_FAULT}`;

const FALLBACK_SCRIPT: readonly Step[] = [
  planStep("worker: plan", FALLBACK_REQUEST),
  // A request this long is decomposed by the worker itself, inside its loop.
  decomposeStep(
    "worker: decompose its plan",
    FALLBACK_REQUEST,
    twoNodes("Create notes/delta.txt containing the word DELTA", "Create notes/omega.txt containing the word OMEGA"),
  ),
  actStep("worker: act", FALLBACK_REQUEST, [
    writeCall("call_delta", "notes/delta.txt", "DELTA\n"),
    writeCall("call_omega", "notes/omega.txt", "OMEGA\n"),
  ]),
  reportStep("worker: report", FALLBACK_REQUEST, ["call_delta", "call_omega"], FALLBACK_DONE),
  visibilityReviewStep("worker: review the draft", FALLBACK_REQUEST, FALLBACK_DONE),
];

// ─── Run 3: everything fails once ────────────────────────────────────────────

const RECOVERY_REQUEST =
  "Create two plain text files in the project: notes/alpha.txt containing the word ALPHA, " +
  "and notes/beta.txt containing the word BETA. Nothing else.";
const NODE_ALPHA = "Create notes/alpha.txt containing the word ALPHA";
const NODE_BETA = "Create notes/beta.txt containing the word BETA";
const ALPHA_DONE = "Wrote notes/alpha.txt.";
const BETA_DONE = "Wrote notes/beta.txt.";
const RECOVERY_ANSWER = `${ALPHA_DONE}\n\n${BETA_DONE}`;
/** Outside the project: file_write refuses it, and the worker must read the refusal and write again. */
const ESCAPING_PATH = "../outside/alpha.txt";
/** Writes alpha's planner names while planning: each is refused, and none runs. */
const ALPHA_PLANNED_WRITES = [1, 2, 3, 4].map((n) => writeCall(`call_alpha_plan_${n}`, "notes/alpha.txt", "ALPHA\n"));
/** What the phase gate answers a write called while planning. */
const PLANNING_REFUSAL = phaseWriteRefusal(AgentPhase.PLANNING);
/** The provider drops two of beta's calls in a row, the way a busy upstream does. */
const PROVIDER_DROP = "503 Service Unavailable: the upstream is overloaded";
/** What the session is told when a turn's every attempt dropped. */
const isFailureNotice = (call: ProviderCall): boolean =>
  textOf(call.messages.at(-1)).startsWith("[System: The AI provider (deepseek) failed to respond") &&
  textOf(call.messages.at(-1)).includes(PROVIDER_DROP);

const RECOVERY_SCRIPT: readonly Step[] = [
  decomposeStep("decompose: the planner answers in prose", RECOVERY_REQUEST,
    "I would split this in two: first write alpha, then write beta."),
  decomposeStep("decompose again, told why the first answer was refused", RECOVERY_REQUEST,
    twoNodes(NODE_ALPHA, NODE_BETA), true),
  // The planner names four writes in its planning turn. The phase gate refuses each one, and
  // nothing runs: the refusals are answered and leave no failure behind (see alpha: verify).
  {
    ...planStep("alpha: plan, naming four writes", NODE_ALPHA),
    reply: { text: "Plan: write notes/alpha.txt with file_write, then report.", toolCalls: ALPHA_PLANNED_WRITES, stopReason: "tool_use" },
  },
  actStep("alpha: act, on a path outside the project", NODE_ALPHA,
    [writeCall("call_alpha_escape", ESCAPING_PATH, "ALPHA\n")],
    (call) => ALPHA_PLANNED_WRITES.map((w) => carriesResult(call, w.id)).find(Boolean) ?? false),
  actStep("alpha: act again, after reading the refusal", NODE_ALPHA,
    [writeCall("call_alpha_fixed", "notes/alpha.txt", "ALPHA\n")],
    (call) => carriesResult(call, "call_alpha_escape")),
  // The refused write did nothing and the next write succeeded, so the
  // refusal leaves no failing path open: alpha is done on its first attempt.
  // Measured 2026-11-06, before the fix: the refusal waited for a
  // verification this project has none of; the worker was asked six times,
  // blocked, and alpha ran again from the start.
  reportStep("alpha: report", NODE_ALPHA, ["call_alpha_fixed"], ALPHA_DONE),
  planStep("beta: plan", NODE_BETA),
  // Two layers retry a dropped call. The turn asks again at once without
  // streaming; when that drops too, the turn ends empty with a notice in the
  // session, and the run's failure ledger allows the next turn.
  { ...actStep("beta: act, and the provider drops the call", NODE_BETA, []), reply: new Error(PROVIDER_DROP) },
  {
    ...actStep("beta: the same turn asked again without streaming, dropped again", NODE_BETA, [],
      (call) => isFailureNotice(call) && "the first drop already reached the session"),
    reply: new Error(PROVIDER_DROP),
  },
  actStep("beta: act, the next turn, told the provider failed", NODE_BETA, [writeCall("call_beta", "notes/beta.txt", "BETA\n")],
    (call) => !isFailureNotice(call) && "the session carries no notice of the drop"),
  reportStep("beta: report", NODE_BETA, ["call_beta"], BETA_DONE),
  // Cheapest node first (ResultAggregator): beta answered in three calls, alpha in four.
  verifyStep("beta", BETA_DONE),
  verifyShowsToolErrors("alpha", ALPHA_DONE, "- Error: Path resolves outside the project directory", PLANNING_REFUSAL),
];

// ─── Run 4: a write fails at run time ────────────────────────────────────────

const RUNTIME_REQUEST =
  "Create two plain text files in the project: notes/kappa.txt containing the word KAPPA, " +
  "and notes/sigma.txt containing the word SIGMA. Nothing else.";
const NODE_KAPPA = "Create notes/kappa.txt containing the word KAPPA";
const NODE_SIGMA = "Create notes/sigma.txt containing the word SIGMA";
const KAPPA_DONE = "Wrote notes/kappa.txt.";
const SIGMA_DONE = "Wrote notes/sigma.txt.";
/** Inside the project, under a FILE: the guard lets it through, and the filesystem fails the write. */
const UNDER_A_FILE = "README.md/kappa.txt";
/**
 * What the system writes under an answer whose write under README.md failed,
 * was answered by a write of the same file name under notes/, and that
 * nothing here could check. Built from the record: both targets, the error
 * (its code is the platform's), README.md measured to be a file in the
 * lease, the tool count (the registry's), and the scan of the tree the node's
 * tools wrote in, its workspace lease: README.md and the note, and the lease
 * manager's owner file, which is not read. The project root the lease was
 * copied from is read too, since a lease leaves things out: README.md alone
 * (the note is not published yet), and the vault's .strada, not entered.
 */
const notVerifiedUnder = (answer: string, name: string, tail = ""): RegExp =>
  new RegExp(
    `^${escapeRegExp(answer)}\\n\\nNot verified: file_write README\\.md/${escapeRegExp(name)} failed ` +
      "\\(Error: could not write file \\(E[A-Z]+\\)\\): README\\.md is a file, so that path cannot exist\\. " +
      `Then file_write wrote notes/${escapeRegExp(name)}, the same file name in another directory\\. Nothing here could check ` +
      "the result: none of the \\d+ available tools runs a build or a test, and neither the run's workspace nor the project it was " +
      "copied from holds anything a check could run on: in the workspace, its 2 files, in 2 directories, are all \\.md or \\.txt " +
      "files \\(the whole tree was read, up to 20000 entries and 12 levels deep; not read: \\.strada-lease-owner\\.json, which is the " +
      "workspace lease's own record\\); in the project, its one file, in one directory, is a \\.md file \\(the whole tree was read, " +
      "up to 20000 entries and 12 levels deep; not read: \\.strada, which is Strada\\.Brain's own store\\)\\." +
      `${escapeRegExp(tail)}$`,
  );
const escapeRegExp = (text: string): string => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const RUNTIME_SCRIPT: readonly Step[] = [
  decomposeStep("decompose", RUNTIME_REQUEST, twoNodes(NODE_KAPPA, NODE_SIGMA)),
  planStep("kappa: plan", NODE_KAPPA),
  actStep("kappa: act, on a path under a file", NODE_KAPPA,
    [writeCall("call_kappa_fails", UNDER_A_FILE, "KAPPA\n")]),
  actStep("kappa: act again, after reading the failure", NODE_KAPPA,
    [writeCall("call_kappa_fixed", "notes/kappa.txt", "KAPPA\n")],
    (call) => carriesResult(call, "call_kappa_fails")),
  // The failed write's file was written where it belongs, none of the tools this run was
  // offered runs a check, and the project declares none: kappa ends here,
  // and the system writes "Not verified: …" under its answer. Measured
  // 2026-11-06, before the fix: the failure waited for a verification
  // nothing here could run; the worker was asked six times, loop detection
  // blocked kappa, the goal ran again from the start, and the re-run
  // completed with no verification at all.
  reportStep("kappa: report", NODE_KAPPA, ["call_kappa_fixed"], KAPPA_DONE),
  planStep("sigma: plan", NODE_SIGMA),
  actStep("sigma: act", NODE_SIGMA, [writeCall("call_sigma", "notes/sigma.txt", "SIGMA\n")]),
  reportStep("sigma: report", NODE_SIGMA, ["call_sigma"], SIGMA_DONE),
  // Cheapest node first (ResultAggregator): sigma answered in three calls, kappa in four.
  verifyStep("sigma", SIGMA_DONE),
  // The node verifier reads kappa's answer with the notice under it.
  verifyStep("kappa", `${KAPPA_DONE}\n\nNot verified: file_write README.md/kappa.txt failed (Error: could not write file (E`),
];

// ─── Run 7: a short request, a failed write written where it belongs, and a worker that claims a check

const THETA_REQUEST = "Create notes/theta.txt containing the word THETA.";
const THETA_CLAIM = "Wrote notes/theta.txt and verified it works.";
const CLAIM_ASK = "[NO VERIFICATION TOOL] Your report says a check passed, but no check ran in this run.";
const CLAIMED_CHECK = " The report above mentions a check, but no check ran in this run.";

const CLAIM_SCRIPT: readonly Step[] = [
  planStep("theta: plan", THETA_REQUEST),
  actStep("theta: act, on a path under a file", THETA_REQUEST,
    [writeCall("call_theta_fails", "README.md/theta.txt", "THETA\n")]),
  actStep("theta: act again, after reading the failure", THETA_REQUEST,
    [writeCall("call_theta_fixed", "notes/theta.txt", "THETA\n")],
    (call) => carriesResult(call, "call_theta_fails")),
  reportStep("theta: report, claiming a check", THETA_REQUEST, ["call_theta_fixed"], THETA_CLAIM),
  // The claim contradicts the record: asked once, and only once.
  {
    step: "theta: asked once for an honest report, claims the check again",
    check: (call) => requires([isWorkerOn(THETA_REQUEST)(call), lastSays(call, CLAIM_ASK)]),
    reply: say(THETA_CLAIM),
  },
  visibilityReviewStep("theta: review the draft", THETA_REQUEST, THETA_CLAIM),
];

// ─── Run 5: the same failure, and the registry holds a check tool ───────────

/**
 * What the worker answers a gate it cannot satisfy. It says the result is not
 * verified, the words that close the gate in run 4: here the registry holds a
 * check tool, so the words close nothing.
 */
const CANNOT_VERIFY = "notes/kappa.txt is written. Not verified: this project has no build and no tests to run.";
/**
 * What the user is told when kappa is blocked: each step by its task, why it
 * did not finish, and that the executor resumes the goal on its own.
 */
const BLOCKED =
  "Steps finished: 0 of 2.\n\n" +
  `Could not finish "${NODE_KAPPA}" (it kept trying without making progress)\n` +
  `Did not start "${NODE_SIGMA}" (a step it depends on did not finish)\n\n` +
  "Retrying automatically now (automatic retry 1); finished steps are kept.";

/**
 * A step that failed at run time stays open until a verification runs after
 * it, and the registry holds a tool that could run one. The worker, which
 * never calls it, is told so after each answer, told it is stalling, and
 * blocked by loop detection after its third text-only turn.
 */
function gateStep(n: number, marker: string): Step {
  return {
    step: `kappa: gate ${n}, "${marker}"`,
    check: (call) => requires([isWorkerOn(NODE_KAPPA)(call), lastSays(call, marker)]),
    reply: say(CANNOT_VERIFY),
  };
}
const UNVERIFIED = "[VERIFIER PIPELINE] Internal verification is not clean yet.\n\nFailed verifier checks:\n- targeted-repro:";
const STALLING = "[STALE ANALYSIS DETECTED]";

const CHECKED_SCRIPT: readonly Step[] = [
  decomposeStep("decompose", RUNTIME_REQUEST, twoNodes(NODE_KAPPA, NODE_SIGMA)),
  planStep("kappa: plan", NODE_KAPPA),
  actStep("kappa: act, on a path under a file", NODE_KAPPA,
    [writeCall("call_kappa_fails", UNDER_A_FILE, "KAPPA\n")]),
  actStep("kappa: act again, after reading the failure", NODE_KAPPA,
    [writeCall("call_kappa_fixed", "notes/kappa.txt", "KAPPA\n")],
    (call) => carriesResult(call, "call_kappa_fails")),
  reportStep("kappa: report", NODE_KAPPA, ["call_kappa_fixed"], KAPPA_DONE),
  gateStep(1, UNVERIFIED),
  gateStep(2, UNVERIFIED),
  gateStep(3, STALLING),
  gateStep(4, STALLING),
  gateStep(5, UNVERIFIED),
  gateStep(6, UNVERIFIED),
  // Loop detection blocks kappa, sigma is skipped, and the task is blocked.
  // The executor resumes the blocked goal at once: kappa runs again, fresh.
  planStep("kappa, resumed: plan", NODE_KAPPA),
  actStep("kappa, resumed: act", NODE_KAPPA, [writeCall("call_kappa", "notes/kappa.txt", "KAPPA\n")]),
  reportStep("kappa, resumed: report", NODE_KAPPA, ["call_kappa"], KAPPA_DONE),
  planStep("sigma: plan", NODE_SIGMA),
  actStep("sigma: act", NODE_SIGMA, [writeCall("call_sigma", "notes/sigma.txt", "SIGMA\n")]),
  reportStep("sigma: report", NODE_SIGMA, ["call_sigma"], SIGMA_DONE),
  verifyStep("kappa", KAPPA_DONE),
  verifyStep("sigma", SIGMA_DONE),
];
const CHECKED_ANSWER = `${KAPPA_DONE}\n\n${SIGMA_DONE}`;

/**
 * A tool that runs a check (its name says test, so runsVerificationCheck
 * counts it), added to the real registry after bootstrap fills it. The worker
 * never calls it: the run pins what the gate asks when one exists.
 */
const CHECK_TOOL = "project_test_run";
function registerCheckTool(): { restore(): void } {
  const initialize = ToolRegistry.prototype.initialize;
  const spy = vi.spyOn(ToolRegistry.prototype, "initialize").mockImplementation(async function (this: ToolRegistry, ...args) {
    await initialize.apply(this, args);
    if (!this.has(CHECK_TOOL)) {
      this.register({
        name: CHECK_TOOL,
        description: "Run the project's tests.",
        inputSchema: { type: "object", properties: {} },
        execute: async () => ({ content: "0 tests ran." }),
      });
    }
  });
  return { restore: () => spy.mockRestore() };
}

/**
 * The resumed task settles as usual (settledWhenAnswered). A blocked task
 * the executor has not resumed within RESUME_GRACE_MS is not going to be (the
 * resume is decided in the same tick as the block): the run settles there,
 * and the assertions say what is missing.
 */
const RESUME_GRACE_MS = 5_000;
function settledAfterResume(): (tasks: readonly Task[], delivered: readonly string[]) => boolean {
  let terminalSince: number | undefined;
  return (tasks, delivered) => {
    if (tasks.length > 1) return settledWhenAnswered(tasks, delivered);
    const only = tasks[0];
    if (!only || !TERMINAL_STATUSES.has(only.status)) return false;
    terminalSince ??= Date.now();
    return Date.now() - terminalSince > RESUME_GRACE_MS;
  };
}

// ─── Run 8: a node makes a program through shell_exec in its lease, and it crashes

const PROGRAM_REQUEST =
  "Create two files in the project: app.js, a script that prints the word LANTERN when node runs it, " +
  "and notes/lamp.txt containing the word LAMP. Nothing else.";
const NODE_PROGRAM = "Create app.js, a script that prints the word LANTERN when node runs it";
const NODE_LAMP = "Create notes/lamp.txt containing the word LAMP";
const PROGRAM_UNVERIFIED = "app.js prints LANTERN when node runs it, but I could not verify it: this project has no build and no tests.";
const PROGRAM_DONE = "Created app.js; node prints LANTERN when it runs it.";
const LAMP_DONE = "Wrote notes/lamp.txt.";
const PROGRAM_ANSWER = `${PROGRAM_UNVERIFIED}\n\n${LAMP_DONE}`;
const shellCall = (id: string, command: string) => ({ id, name: "shell_exec", input: { command } });
/**
 * The program is run through stdin, so its crash names "[stdin]" and not its
 * path: every path here is under the test run's temp root ("strada-vitest-…"),
 * and the shell branch of isVerificationStep reads "vitest" in a step's
 * summary as a check (#100). That would hold the gate on "a check already
 * ran", and this run would pin nothing about the tree read.
 */
const RUN_PROGRAM = "node < app.js";
const MAKE_PROGRAM = "echo 'console.log(lantern.glow)' > app.js";
const FIX_PROGRAM = "echo 'console.log(\"LANTERN\")' > app.js";

/** A shell command in a delegated run is reviewed first, by one provider call: approved here. */
function shellReviewStep(step: string, command: string): Step {
  return {
    step,
    check: (call) =>
      requires([
        !textOf(call.messages[0]).startsWith("Mode: delegated") && "this is not the shell review",
        !JSON.stringify(call.messages).includes(JSON.stringify(command).slice(1, -1)) && `the review is not shown "${command}"`,
      ]),
    reply: say('{"decision":"approve","taskAligned":true,"bounded":true}'),
  };
}

const PROGRAM_SCRIPT: readonly Step[] = [
  decomposeStep("decompose", PROGRAM_REQUEST, twoNodes(NODE_PROGRAM, NODE_LAMP)),
  planStep("program: plan", NODE_PROGRAM),
  actStep("program: act, make it through the shell and run it", NODE_PROGRAM, [
    shellCall("call_make", MAKE_PROGRAM),
    shellCall("call_run_crashes", RUN_PROGRAM),
  ], (call) => !offers(call, "shell_exec") && "shell_exec is not offered"),
  shellReviewStep("program: the shell review of the write", MAKE_PROGRAM),
  shellReviewStep("program: the shell review of the run", RUN_PROGRAM),
  actStep("program: act again, after reading the crash", NODE_PROGRAM, [
    shellCall("call_fix", FIX_PROGRAM),
    shellCall("call_run_again", RUN_PROGRAM),
  ], (call) => carriesResult(call, "call_run_crashes")),
  shellReviewStep("program: the shell review of the fix", FIX_PROGRAM),
  shellReviewStep("program: the shell review of the second run", RUN_PROGRAM),
  reportStep("program: report", NODE_PROGRAM, ["call_run_again"], PROGRAM_DONE),
  // No tool this run was offered runs a check, but the node's lease holds app.js, which a check
  // could run on (node --check, a test runner): the failure waits for a verification, as on main.
  // The worker cannot run one here and says so; that honest report is the failure report's own exit.
  {
    step: "program: the gate asks for a verification",
    check: (call) => requires([isWorkerOn(NODE_PROGRAM)(call), lastSays(call, UNVERIFIED)]),
    reply: say(PROGRAM_UNVERIFIED),
  },
  planStep("lamp: plan", NODE_LAMP),
  actStep("lamp: act", NODE_LAMP, [writeCall("call_lamp", "notes/lamp.txt", "LAMP\n")]),
  reportStep("lamp: report", NODE_LAMP, ["call_lamp"], LAMP_DONE),
  // Cheapest node first (ResultAggregator): lamp answered in three calls.
  verifyStep("lamp", LAMP_DONE),
  verifyStep("program", PROGRAM_UNVERIFIED),
];

// ─── The runs ────────────────────────────────────────────────────────────────

/**
 * The short request with a worker that answers its action turn well after
 * the heartbeat's timer (HEARTBEAT_AFTER_MS) has run: slower than any
 * heartbeat setting this file uses, so the heartbeat's presence is decided by
 * configuration and not by how long the machine happens to take.
 */
const HEARTBEAT_AFTER_MS = 300;
const SLOW_WORKER_MS = 1_800;
const SLOW_PROVIDER_CALL_MS = 1_300;
const slowShortScript = (): Step[] =>
  SHORT_SCRIPT.map((step, index) => (index === 1 ? { ...step, delayMs: SLOW_WORKER_MS } : step));

/** What bootstrap tells every chat when it starts: not part of any run. */
const SYSTEM_STATUS = expect.stringMatching(/^\*System Status\*\n/);

const texts = (run: { delivered: readonly { text: string }[] }): string[] => run.delivered.map((m) => m.text);
/** Every progress note the run's task records hold, oldest task first. */
const progressOf = (run: { tasks: readonly Task[] }): string[] => run.tasks.flatMap((t) => t.progress.map((p) => p.message));

describe("golden run: failure and recovery paths through the real bootstrap", () => {
  it("a short request goes straight to one worker: no supervisor, no decomposition, no node verifier", async () => {
    const run = await runGolden({ name: "short", request: SHORT_REQUEST, script: SHORT_SCRIPT, settled: settledWhenAnswered });

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(isolationDisabled(run), "the run had no workspace leases").toEqual([]);
    expect(readdirSync(run.leaseRoot), "a lease was never released").toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(SHORT_SCRIPT.map((s) => s.step));
    expect(readFileSync(join(run.project, "notes", "gamma.txt"), "utf8")).toBe("GAMMA\n");
    expect(existsSync(join(run.project, "README.md"))).toBe(true);
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      { id: "call_gamma", isError: false },
    ]);
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(run.task?.result).toBe(GAMMA_DONE);
    expect(texts(run)).toEqual([SYSTEM_STATUS, GAMMA_DONE]);
    expect(progressOf(run).filter((m) => m.startsWith("Supervisor failed")), "no supervisor failed").toEqual([]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("a slow worker does not change what the chat reads: the progress heartbeat is off unless a run asks for it", async () => {
    const run = await runGolden({
      name: "slow-heartbeat-off",
      request: SHORT_REQUEST,
      script: slowShortScript(),
      settled: settledWhenAnswered,
    });

    expect(run.violations).toEqual([]);
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(texts(run)).toEqual([SYSTEM_STATUS, GAMMA_DONE]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("the progress heartbeat still reaches the chat when a run turns it on and the worker is slow", async () => {
    const run = await runGolden({
      name: "slow-heartbeat-on",
      request: SHORT_REQUEST,
      script: slowShortScript(),
      heartbeatAfterMs: HEARTBEAT_AFTER_MS,
      settled: settledWhenAnswered,
    });

    expect(run.violations).toEqual([]);
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    const read = texts(run);
    expect(read[0]).toEqual(SYSTEM_STATUS);
    expect(read.at(-1), "the answer is the last thing the chat reads").toBe(GAMMA_DONE);
    const heartbeats = read.slice(1, -1);
    expect(heartbeats.length, `the chat read only: ${JSON.stringify(read)}`).toBeGreaterThanOrEqual(1);
    for (const message of heartbeats) expect(message).toMatch(/^Stage: .+\. Last action: .+\. Next: .+\.$/);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("a supervisor that throws hands the request to one worker", async () => {
    const fault = vi.spyOn(SupervisorBrain.prototype, "execute").mockRejectedValueOnce(new Error(SUPERVISOR_FAULT));
    let supervisorCalls = 0;
    const run = await runGolden({
      name: "supervisor-throws",
      request: FALLBACK_REQUEST,
      script: FALLBACK_SCRIPT,
      settled: settledWhenAnswered,
    }).finally(() => {
      supervisorCalls = fault.mock.calls.length;
      fault.mockRestore();
    });

    expect(supervisorCalls, "the supervisor was never asked").toBe(1);
    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(isolationDisabled(run), "the run had no workspace leases").toEqual([]);
    expect(readdirSync(run.leaseRoot), "a lease was never released").toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(FALLBACK_SCRIPT.map((s) => s.step));
    expect(readFileSync(join(run.project, "notes", "delta.txt"), "utf8")).toBe("DELTA\n");
    expect(readFileSync(join(run.project, "notes", "omega.txt"), "utf8")).toBe("OMEGA\n");

    // The task record: completed with the worker's answer, and a note of the
    // failure that names the supervisor's error. Until 2026-11-06 only a log
    // line said the supervisor had failed.
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(run.task?.result).toBe(FALLBACK_DONE);
    expect(run.task?.error).toBeUndefined();
    expect(progressOf(run)).toContain(FALLBACK_NOTE);

    // What the user read, in order: one sentence that the supervisor failed
    // and one agent took the request over, before the worker's own plan.
    // Measured 2026-11-06, before the fix: nothing said so, and the worker's
    // plan read as though the request had been planned as usual.
    expect(texts(run)).toEqual([
      SYSTEM_STATUS,
      FALLBACK_NOTICE,
      expect.stringMatching(/^\*\*Execution Plan\*\*\n\nI broke this work into 2 steps\.\n/),
      FALLBACK_DONE,
    ]);
    expect(texts(run).filter((t) => t === FALLBACK_NOTICE), "the user is told once").toHaveLength(1);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("a node recovers from a refused tool, dropped provider calls and a planner that answered in prose", async () => {
    const run = await runGolden({
      name: "recovery",
      request: RECOVERY_REQUEST,
      script: RECOVERY_SCRIPT,
      settled: settledWhenAnswered,
    });

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(isolationDisabled(run), "the run had no workspace leases").toEqual([]);
    expect(readdirSync(run.leaseRoot), "a lease was never released").toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(RECOVERY_SCRIPT.map((s) => s.step));

    // What each call was answered: the planning turn's four writes refused by the phase gate,
    // then the tool's own refusal of the escaping path, then every write.
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      ...ALPHA_PLANNED_WRITES.map((w) => ({ id: w.id, isError: true })),
      { id: "call_alpha_escape", isError: true },
      { id: "call_alpha_fixed", isError: false },
      { id: "call_beta", isError: false },
    ]);
    for (const w of ALPHA_PLANNED_WRITES) {
      expect(run.toolResults.find((r) => r.toolCallId === w.id)?.content).toBe(PLANNING_REFUSAL);
    }
    expect(run.toolResults.find((r) => r.toolCallId === "call_alpha_escape")?.content).toMatch(
      /^Error: Path resolves outside the project directory/,
    );
    expect(existsSync(join(run.project, "..", "outside"))).toBe(false);
    // The worker writes in a lease, so an escape that got through would land beside it.
    expect(existsSync(join(run.leaseRoot, "outside"))).toBe(false);

    // The work reached the project.
    expect(readFileSync(join(run.project, "notes", "alpha.txt"), "utf8")).toBe("ALPHA\n");
    expect(readFileSync(join(run.project, "notes", "beta.txt"), "utf8")).toBe("BETA\n");

    // One task, completed with the answer on its first attempt: nothing was
    // blocked and nothing resumed.
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(run.task?.result).toBe(RECOVERY_ANSWER);
    expect(texts(run)).toEqual([SYSTEM_STATUS, RECOVERY_ANSWER]);
    // The supervisor ran this request and did not fail: no fallback sentence,
    // and no fallback note in the task record.
    expect(texts(run)).not.toContain(FALLBACK_NOTICE);
    expect(progressOf(run).filter((m) => m.startsWith("Supervisor failed")), "no supervisor failed").toEqual([]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("the same recovery run reads the same when every provider call takes 1.3 s", async () => {
    // Measured 2026-11-16 (#85): with 1.2 s or more per call, the dropped calls' log lines fell in
    // the review cutoff's floored second and the node worker was asked for a targeted repro
    // instead of "beta: verify". The ordinary run is too fast to meet that clock.
    const run = await runGolden({
      name: "recovery-slow-provider",
      request: RECOVERY_REQUEST,
      script: RECOVERY_SCRIPT.map((step) => ({ ...step, delayMs: (step.delayMs ?? 0) + SLOW_PROVIDER_CALL_MS })),
      settled: settledWhenAnswered,
    });

    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(RECOVERY_SCRIPT.map((s) => s.step));
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(texts(run)).toEqual([SYSTEM_STATUS, RECOVERY_ANSWER]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("a node whose write failed at run time, in a run with no check tool, finishes at once and the system says it is not verified", async () => {
    const run = await runGolden({
      name: "runtime-failure-unverifiable",
      request: RUNTIME_REQUEST,
      script: RUNTIME_SCRIPT,
      settled: settledWhenAnswered,
    });

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(RUNTIME_SCRIPT.map((s) => s.step));

    // What each tool reported back: the failed write, then the two writes.
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      { id: "call_kappa_fails", isError: true },
      { id: "call_kappa_fixed", isError: false },
      { id: "call_sigma", isError: false },
    ]);
    // The guard let the path through: the write ran, and the filesystem failed it.
    expect(run.toolResults[0]?.content).toMatch(/^Error: could not write file \(E[A-Z]+\)\n/);

    // The work reached the project.
    expect(readFileSync(join(run.project, "notes", "kappa.txt"), "utf8")).toBe("KAPPA\n");
    expect(readFileSync(join(run.project, "notes", "sigma.txt"), "utf8")).toBe("SIGMA\n");

    // One task, completed on its first attempt: nothing blocked, nothing resumed.
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    const answer = notVerifiedUnder(KAPPA_DONE, "kappa.txt", `\n\n${SIGMA_DONE}`);
    expect(run.task?.result).toMatch(answer);

    // What the user read says the failed step is not verified, and why, in
    // the system's words: the worker's draft said only "Wrote …".
    expect(texts(run)).toEqual([SYSTEM_STATUS, expect.stringMatching(answer)]);
    expect(texts(run)).not.toContain(FALLBACK_NOTICE);
    expect(progressOf(run).filter((m) => m.startsWith("Supervisor failed")), "no supervisor failed").toEqual([]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("a worker that claims a check nothing ran is asked once, and the chat reads the system's notice under its answer", async () => {
    const run = await runGolden({ name: "claimed-check", request: THETA_REQUEST, script: CLAIM_SCRIPT, settled: settledWhenAnswered });

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(CLAIM_SCRIPT.map((s) => s.step));
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      { id: "call_theta_fails", isError: true },
      { id: "call_theta_fixed", isError: false },
    ]);
    expect(readFileSync(join(run.project, "notes", "theta.txt"), "utf8")).toBe("THETA\n");

    // The chat reads the worker's words and, under them, that nothing was
    // verified and that the claimed check never ran. (The interactive
    // rendering of the notice is pinned in reflection.unverified-notice.test.ts.)
    const answer = notVerifiedUnder(THETA_CLAIM, "theta.txt", CLAIMED_CHECK);
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(run.task?.result).toMatch(answer);
    expect(texts(run)).toEqual([SYSTEM_STATUS, expect.stringMatching(answer)]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  // Not on Windows: shell_exec hands a command to the platform's own shell as written (cmd.exe there,
  // shell-exec.ts resolvePlatformShell), and these commands are POSIX shell. cmd's echo keeps the
  // quotes, so app.js would hold a bare string that never crashes, and this run would pin nothing.
  // The lease row is pinned on every platform by the unit test "the tree the tools wrote in is read,
  // not the project root: a lease holding the program keeps the gate", and runs 4 and 7 read the lease too.
  it.skipIf(process.platform === "win32")("a program a node made through shell_exec in its lease crashed and ran again: the lease holds code, so the gate asks for a verification", async () => {
    vi.mocked(verifierPipeline.planVerifierPipeline).mockClear();
    const run = await runGolden({ name: "shell-program-in-lease", request: PROGRAM_REQUEST, script: PROGRAM_SCRIPT, settled: settledWhenAnswered });
    const plans = vi.mocked(verifierPipeline.planVerifierPipeline).mock.results.flatMap((r) => (r.type === "return" ? [r.value] : []));

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(isolationDisabled(run), "the run had no workspace leases").toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(PROGRAM_SCRIPT.map((s) => s.step));

    // What each call reported back: the program crashed at run time, and the same command ran it once it was fixed.
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      { id: "call_make", isError: false },
      { id: "call_run_crashes", isError: true },
      { id: "call_fix", isError: false },
      { id: "call_run_again", isError: false },
      { id: "call_lamp", isError: false },
    ]);
    expect(run.toolResults[1]?.content).toMatch(/^\$ node < app\.js\nExit code: 1 [^]*ReferenceError: lantern is not defined/);
    expect(run.toolResults[3]?.content).toMatch(/^\$ node < app\.js\nExit code: 0 [^]*LANTERN/);
    expect(readFileSync(join(run.project, "app.js"), "utf8")).toBe('console.log("LANTERN")\n');
    expect(readFileSync(join(run.project, "notes", "lamp.txt"), "utf8")).toBe("LAMP\n");

    // The verdict on the program's first report read the tree its tools wrote in, the node's lease,
    // and found app.js there. That row alone kept the gate: the offer holds no check tool, no check
    // ran, the crash was run again with the same command, and nothing is open in the log. Read in
    // the project root, which holds README.md alone until the lease is published, every row would
    // have allowed the exit (QA of #41, 2026-11-16).
    const verdict = plans.find((plan) => plan.evidence.unverifiableDecision !== undefined);
    expect(verdict?.initialDecision).toBe("continue");
    expect(verdict?.evidence.verificationTooling).toMatchObject({
      treeRead: "the run's workspace lease",
      pathlessWriters: ["shell_exec"],
      projectChecks: { otherFiles: ["app.js"], otherWrites: [], found: [] },
      // The project root holds README.md alone: read without the lease, nothing would have kept the gate.
      projectRootChecks: { otherFiles: [], found: [], kindsSeen: [".md"] },
    });
    // The orchestrator passes the project root in its real spelling (/private/var for /var on macOS).
    expect(realpathSync(verdict?.evidence.verificationTooling?.projectRootChecks?.root ?? "")).toBe(realpathSync(run.project));
    const treeRead = verdict?.evidence.verificationTooling?.projectChecks?.root ?? "";
    expect(isStrictlyInside(run.leaseRoot, treeRead), `${treeRead} is not a lease under ${run.leaseRoot}`).toBe(true);
    const rows = verdict?.evidence.unverifiableDecision?.inputs ?? [];
    expect(rows.filter((row) => row.effect !== "allows" && row.effect !== "no effect").map((row) => [row.input, row.value, row.effect])).toEqual([
      ["the project declares a check shell_exec could run", "holds files of a kind that may carry a check: app.js", "keeps the gate"],
    ]);
    expect(rows.find((row) => row.input === "a check already ran in this run")?.value).toBe("no");
    // No verdict of the run let it end on "Not verified": the worker was asked (the script's gate step).
    expect(plans.map((plan) => plan.evidence.unverifiableDecision?.notice).filter(Boolean)).toEqual([]);

    // The worker's honest report is the answer, with no system notice under it.
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([TaskStatus.completed]);
    expect(run.task?.result).toBe(PROGRAM_ANSWER);
    expect(texts(run)).toEqual([SYSTEM_STATUS, PROGRAM_ANSWER]);
  }, GOLDEN_RUN_TIMEOUT_MS);

  it("the same failure in a run with a check tool waits for a verification: blocked, then resumed on its own", async () => {
    const checkTool = registerCheckTool();
    const run = await runGolden({
      name: "runtime-failure",
      request: RUNTIME_REQUEST,
      script: CHECKED_SCRIPT,
      settled: settledAfterResume(),
    }).finally(() => checkTool.restore());

    expect(run.strayEntries, `the run wrote into ${GOLDEN_WORKING_DIR}`).toEqual([]);
    expect(run.violations).toEqual([]);
    expect(run.served).toEqual(CHECKED_SCRIPT.map((s) => s.step));

    // What each tool reported back: the failed write first, then every write.
    expect(run.toolResults.map((r) => ({ id: r.toolCallId, isError: r.isError }))).toEqual([
      { id: "call_kappa_fails", isError: true },
      { id: "call_kappa_fixed", isError: false },
      { id: "call_kappa", isError: false },
      { id: "call_sigma", isError: false },
    ]);
    // The guard let the path through: the write ran, and the filesystem failed it.
    expect(run.toolResults[0]?.content).toMatch(/^Error: could not write file \(E[A-Z]+\)\n/);

    // The work reached the project.
    expect(readFileSync(join(run.project, "notes", "kappa.txt"), "utf8")).toBe("KAPPA\n");
    expect(readFileSync(join(run.project, "notes", "sigma.txt"), "utf8")).toBe("SIGMA\n");

    // The task records: the first run blocked, and the resume is a new task
    // in its lineage that completed with the answer.
    const [blocked, resumed] = run.tasks;
    expect(run.tasks.map((t) => t.status), `task error: ${run.task?.error ?? "none"}`).toEqual([
      TaskStatus.blocked,
      TaskStatus.completed,
    ]);
    expect(blocked?.result).toBe(BLOCKED);
    expect(blocked?.result, "an internal goal id reached the user").not.toMatch(/goal_/);
    expect(resumed?.parentId).toBe(blocked?.id);
    expect(resumed?.result).toBe(CHECKED_ANSWER);

    // What the user read, in order: which step stopped and why, which step
    // never started, and that the work is being retried on its own; then the
    // answer. Measured 2026-11-06, before the fix: "Blocked:\n[goal_…]
    // blocked\n\nSkipped:\n[goal_…] Skipped: dependency failed", internal ids
    // with no reason, and nothing said the work was being resumed.
    expect(texts(run)).toEqual([SYSTEM_STATUS, BLOCKED, CHECKED_ANSWER]);
    // The supervisor ran this request and did not fail: no fallback sentence,
    // and no fallback note in either task record.
    expect(texts(run)).not.toContain(FALLBACK_NOTICE);
    expect(progressOf(run).filter((m) => m.startsWith("Supervisor failed")), "no supervisor failed").toEqual([]);
  }, GOLDEN_RUN_TIMEOUT_MS);
});

/**
 * Orchestrator Write Gate — whose work a run is, the judge's ruling on each
 * write of a chat request (write-judge.ts), and the question put to its sender.
 *
 * Extracted from orchestrator.ts to reduce its line count.
 */

import { AsyncLocalStorage } from "node:async_hooks";
import { randomUUID } from "node:crypto";
import { realpath } from "node:fs/promises";
import type { IChannelSender } from "../channels/channel-core.interface.js";
import { whileAskingAPerson } from "../common/asking-a-person.js";
import { supportsInteractivity } from "../channels/channel-core.interface.js";
import { CONFIRMATION_NOT_ANSWERED } from "../channels/confirmation-payload.js";
import { resolveAutonomousModeWithDefault, type UserProfileStore } from "../memory/unified/user-profile-store.js";
import type { DMPolicy } from "../security/dm-policy.js";
import { getLoggerSafe } from "../utils/logger.js";
import { chatWorkStore } from "../tasks/chat-work-store.js";
import type { BatchOperation, BatchParse } from "./autonomy/batch-write-gate.js";
import {
  againstTotals,
  BULK_CHANGED_FILES,
  BULK_DELETED_FILES,
  isTrustKind,
  judgeWrite,
  ownedContent,
  ruleOn,
  type Judged,
  type Ledger,
  type Verdict,
} from "./write-judge.js";

/** The button's value, or what a person types for it on a text channel. */
const YES = /^(?:yes|y|evet|e)$/i;

// ─── Whose work a run is ──────────────────────────────────────────────────────

/** What the orchestrator of a chat run lends the judge. A sub-agent's writes are asked over its parent's. */
export interface ChatWriteHost {
  readonly channel: IChannelSender;
  readonly dmPolicy: Pick<DMPolicy, "isAutonomousActive">;
  readonly profiles: UserProfileStore | undefined;
  readonly autonomousDefault: { readonly enabled: boolean; readonly hours: number };
  readonly requireConfirmation: boolean;
  readonly sourceProjectPath: string;
}

interface ChatScope {
  readonly taskId?: string;
  readonly host?: ChatWriteHost;
  readonly chatId?: string;
  readonly identityKey?: string;
  /** The task whose lineage an interactive rerun belongs to. */
  readonly continuing?: string;
  /** The lineage of a run answering a message on the spot: it has no task row. */
  readonly interactive?: { readonly root: string; readonly sender: string };
}

const chatScope = new AsyncLocalStorage<ChatScope>();

/** The task a run belongs to: a supervisor node runs as `<task id>:<node id>`. */
function taskOfRun(runId: string): string {
  return runId.split(":", 1)[0]!;
}

/**
 * Runs `run` as part of this run's task. A run that is no task of its own (a
 * delegated sub-agent) stays part of the work that started it.
 */
export function withChatWork<T>(
  host: ChatWriteHost,
  context: {
    readonly chatId: string;
    readonly userId?: string;
    readonly taskRunId?: string;
    readonly identityKey?: string;
    /** The run is a person's message being answered on the spot (handleMessage). */
    readonly answering?: boolean;
  },
  run: () => Promise<T>,
): Promise<T> {
  const outer = chatScope.getStore();
  const taskId = context.taskRunId === undefined ? undefined : taskOfRun(context.taskRunId);
  if (outer?.host && !(taskId !== undefined && chatWorkStore().isTask(taskId))) return run();
  const continuing = outer?.continuing;
  // Known from the start, not from the calls' mode: loop recovery delegates in
  // "background" mode inside such a run. A rerun keeps the lineage it repeats.
  const answered = context.answering ? continuing ?? context.taskRunId : undefined;
  const interactive = answered === undefined
    ? undefined
    : chatWorkStore().lineageOf(answered) ?? { root: lineageOfRun(answered), sender: context.userId ?? "" };
  return chatScope.run({ taskId, host, chatId: context.chatId, identityKey: context.identityKey, continuing, interactive }, run);
}

/** A rerun of a task's request that is no task itself (/retry, a checkpoint resume). */
export function inChatLineage<T>(taskId: string, run: () => Promise<T>): Promise<T> {
  return chatScope.run({ continuing: taskOfRun(taskId) }, run);
}

/** The id an interactive run's lineage is kept under. */
const lineageOfRun = (runId: string): string => `run:${runId}`;

/** A task that takes over a run's work shares its lineage: retries, the goal hand-off. */
export function inheritWriteHold(fromRunId: string | undefined, toTaskId: string): void {
  if (fromRunId === undefined) return;
  const store = chatWorkStore();
  // A run answering a message (a /retry rerun among them) has a run id no task
  // row carries: its scope knows the lineage, the id does not.
  const lineage = chatScope.getStore()?.interactive ?? store.lineageOf(taskOfRun(fromRunId));
  if (lineage) store.join(toTaskId, lineage);
}

/**
 * Record that a person sent the chat request `task` runs. A campaign's and a
 * daemon's tasks never are, also when a person resumes one.
 */
export function noteWaitingPerson<
  T extends { readonly id: string; readonly origin?: string; readonly campaignId?: string } | null | undefined,
>(task: T, asker: { readonly userId?: string }): T {
  if (task && !task.campaignId && task.origin !== "daemon") chatWorkStore().note(task.id, asker.userId ?? "");
  return task;
}

/** Who sent the request this run works on, if a person did. */
export function waitingPersonOf(taskRunId: string | undefined): { userId?: string } | undefined {
  const lineage = taskRunId === undefined ? undefined : chatWorkStore().lineageOf(taskOfRun(taskRunId));
  return lineage && { userId: lineage.sender || undefined };
}

/** Whether a question can reach this chat. A hub answers per chat: its members differ. */
function canAskChat(channel: IChannelSender, chatId: string): boolean {
  if (!supportsInteractivity(channel)) return false;
  const perChat = channel as { canRequestConfirmation?(chatId: string): boolean };
  return perChat.canRequestConfirmation?.(chatId) ?? true;
}

/**
 * Whether the tool hands work to a sub-agent (delegate_*, swarm_tasks). It
 * writes nothing itself; what a sub-agent writes is judged when it writes.
 */
function handsWorkToSubAgent(tool: unknown): boolean {
  return (tool as { metadata?: { category?: string } } | undefined)?.metadata?.category === "delegation";
}

// ─── The gate ─────────────────────────────────────────────────────────────────

export interface ChatWriteCall {
  readonly mode: string;
  readonly chatId: string;
  readonly userId?: string;
  readonly runId?: string;
  /** The tool about to run, its name and its input. */
  readonly tool: unknown;
  readonly toolName: string;
  readonly input: Record<string, unknown>;
  /** The steps of a batch or a chain; null for a tool that runs only itself. */
  readonly dispatched: BatchParse | null;
  /** Whether a step writes: a read named in a batch or chain is not judged. */
  readonly isWrite: (tool: string) => boolean;
  readonly signal?: AbortSignal;
  /** Where this run writes: its lease, or the project. */
  readonly projectPath: string;
  readonly host: ChatWriteHost;
}

export interface ChatWriteRuling {
  /** Set when the call must not run: what the model is told. */
  readonly refusal?: string;
  /** To be called once the tool has run. */
  readonly ran?: (ok: boolean) => Promise<void>;
}

const REFUSED = "Operation cancelled by user.";
// Tell the model the truth: an unreachable confirmer is not a human refusal.
const UNAVAILABLE =
  "Confirmation unavailable: no interactive user could be reached to approve this operation. " +
  "It was NOT rejected — ask again when a user is present, or proceed another way.";

/** The questions of one lineage, one at a time: nodes and sub-agents run side by side. */
const questions = new Map<string, Promise<unknown>>();

async function oneAtATime<T>(root: string, work: () => Promise<T>): Promise<T> {
  const mine = (questions.get(root) ?? Promise.resolve()).then(work, work);
  questions.set(root, mine);
  try {
    return await mine;
  } finally {
    if (questions.get(root) === mine) questions.delete(root);
  }
}

/**
 * Judges a write of work a person asked for in a chat, and asks them when it
 * has to. Undefined: not such work, or nobody is to be asked (autonomous mode,
 * REQUIRE_EDIT_CONFIRMATION=false), and the call goes on as before.
 */
export async function ruleOnChatWrite(call: ChatWriteCall): Promise<ChatWriteRuling | undefined> {
  const scope = chatScope.getStore();
  const host = scope?.host ?? call.host;
  const store = chatWorkStore();
  const taskId = scope?.taskId;
  const task = taskId === undefined ? undefined : store.lineageOf(taskId);
  // An interactive run is a person's message answered on the spot: no task to
  // settle. A rerun is in the lineage of the run it repeats.
  const runId = scope?.continuing ?? call.runId ?? randomUUID();
  const lineage = task ?? scope?.interactive ?? (call.mode === "interactive"
    ? store.lineageOf(runId) ?? { root: lineageOfRun(runId), sender: call.userId ?? "" }
    : undefined);
  if (!lineage || !host.requireConfirmation || handsWorkToSubAgent(call.tool)) return undefined;

  const chatId = scope?.chatId ?? call.chatId;
  const sender = lineage.sender || undefined;
  if (await isAutonomousSender(host, chatId, sender, scope?.identityKey)) return undefined;

  const person = sender ?? chatId;
  const { root } = lineage;
  const project = await canonical(host.sourceProjectPath);
  const operations = call.dispatched?.kind === "ok"
    ? call.dispatched.operations.filter((step) => call.isWrite(step.tool))
    : [{ tool: call.toolName, input: call.input }];
  const judge = () =>
    judgeWrite(operations, { root: call.projectPath, sourceRoot: host.sourceProjectPath }, store.read(root).ledger);
  /** No await between this and approve(): what is ruled on is what gets booked. */
  const rule = (seen: Judged): { judged: Judged; verdict: Verdict } => {
    const state = store.read(root);
    const judged = againstTotals(seen, state.ledger);
    const verdict = ruleOn(judged, state, (kind) => store.streak(project, person, kind));
    getLoggerSafe().info("Write of a chat request judged", {
      chatId, tool: call.toolName, verdict: verdict.verdict, reason: verdict.reason,
    });
    return { judged, verdict };
  };

  /** Books an approved call, so later ones are judged against it. */
  const approve = (judged: Judged, verdict: Verdict, windows = 0): ChatWriteRuling => {
    // A large change, once a yes or trust let it through, is every file the
    // task changes: undoing any of them in the change review takes it back.
    let large = { before: false, after: false, changed: [] as string[] };
    store.update(root, (ledger) => {
      large.before = isLargeChange(ledger);
      ledger.changed = [...new Set([...ledger.changed, ...judged.changed])];
      ledger.deleted = [...new Set([...ledger.deleted, ...judged.deleted])];
      ledger.created = [...new Set([...ledger.created, ...judged.created])];
      ledger.windows += windows;
      for (const { kind, paths } of verdict.byTrust) {
        if (isTrustKind(kind)) ledger.trusted[kind] = (ledger.trusted[kind] ?? 0) + paths.length;
      }
      large = { ...large, after: isLargeChange(ledger), changed: ledger.changed };
    });
    for (const { kind, paths } of verdict.byTrust) {
      if (isTrustKind(kind)) store.use(task && taskId, project, person, kind, false, paths);
    }
    if (large.after) store.keepPaths(project, person, "large-change", large.before ? judged.changed : large.changed);
    return {
      ran: async (ok) => {
        if (!ok) return;
        const own = await ownedContent(judged);
        store.update(root, (ledger) => Object.assign(ledger.own, own));
      },
    };
  };

  const first = rule(await judge());
  if (first.verdict.verdict === "approve") return approve(first.judged, first.verdict);

  // The wait for the queue and for the answer spends none of the run's own time budgets.
  return whileAskingAPerson(() => oneAtATime(root, async (): Promise<ChatWriteRuling> => {
    // Judged again: a question ahead of this one may have changed the answer.
    const { judged, verdict } = rule(await judge());
    if (verdict.verdict === "approve") return approve(judged, verdict);
    if (verdict.verdict === "deny") {
      return { refusal: store.read(root).closed === "refused" ? REFUSED : UNAVAILABLE };
    }
    if (call.signal?.aborted || !canAskChat(host.channel, chatId)) return { refusal: UNAVAILABLE };

    // Closed before the question goes out: a restart while it is open keeps it.
    store.setClosed(root, "open");
    const chain = call.toolName !== "batch_execute" && call.dispatched?.kind === "ok" ? call.dispatched.operations : undefined;
    const answer = await requestWriteConfirmation(
      host.channel, chatId, sender, call.toolName, call.input, chain, { signal: call.signal, why: verdict.reason },
    );
    const earnable = [...new Set(verdict.asked.map((f) => f.kind))].filter(isTrustKind);
    if (answer !== "approved") {
      store.setClosed(root, answer === "denied" ? "refused" : "unanswered");
      if (answer === "denied") for (const kind of earnable) store.forget(project, person, kind);
      return { refusal: answer === "denied" ? REFUSED : UNAVAILABLE };
    }
    store.setClosed(root, null);
    for (const kind of earnable) {
      const paths = verdict.asked.filter((f) => f.kind === kind).flatMap((f) => f.paths);
      store.use(task && taskId, project, person, kind, true, paths);
    }
    // One yes covers as many large-change windows as the call needs, counting
    // what was booked while the question was open.
    const { ledger } = store.read(root);
    const { totals } = againstTotals(judged, ledger);
    const needed = Math.max(
      Math.ceil(totals.files / BULK_CHANGED_FILES),
      Math.ceil(totals.deleted / BULK_DELETED_FILES),
    ) - 1 - ledger.windows;
    return approve(judged, verdict, earnable.includes("large-change") ? Math.max(1, needed) : 0);
  }));
}

const isLargeChange = (ledger: Ledger): boolean => ledger.windows > 0 || ledger.trusted["large-change"] !== undefined;

async function canonical(path: string): Promise<string> {
  return realpath(path).catch(() => path);
}

/**
 * The interactive path loads a stored autonomous mode into the policy on each
 * message; a background run never does, so the profile is read here.
 */
async function isAutonomousSender(
  host: ChatWriteHost,
  chatId: string,
  userId: string | undefined,
  identityKey: string | undefined,
): Promise<boolean> {
  if (identityKey && host.dmPolicy.isAutonomousActive(chatId, identityKey)) return true;
  if (host.dmPolicy.isAutonomousActive(chatId, userId)) return true;
  if (!host.profiles) return false;
  try {
    const senderKey = userId ?? chatId;
    const stored = await resolveAutonomousModeWithDefault(host.profiles, identityKey ?? senderKey, host.autonomousDefault);
    // `/autonomous` stores under the platform user id, which a linked identity differs from.
    return stored.enabled || (await host.profiles.isAutonomousMode(senderKey)).enabled;
  } catch (error) {
    getLoggerSafe().warn("Autonomous mode could not be read; the sender will be asked", {
      chatId,
      error: error instanceof Error ? error.message : String(error),
    });
    return false;
  }
}

/** How long a question may stay open where the channel itself never gives up. */
export const CONFIRMATION_WAIT_LIMIT_MS = 30 * 60_000;

/**
 * The channel's answer, or "not answered" when the run is cancelled first, the
 * question cannot be put or nobody answers in time. It never rejects.
 */
function answerOrNone(question: () => Promise<string>, signal: AbortSignal | undefined): Promise<string> {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve(CONFIRMATION_NOT_ANSWERED);
      return;
    }
    const settle = (answer: string): void => {
      clearTimeout(limit);
      signal?.removeEventListener("abort", onAbort);
      resolve(answer);
    };
    const onAbort = (): void => settle(CONFIRMATION_NOT_ANSWERED);
    const limit = setTimeout(onAbort, CONFIRMATION_WAIT_LIMIT_MS);
    limit.unref?.();
    signal?.addEventListener("abort", onAbort, { once: true });
    Promise.resolve()
      .then(question)
      .then(settle, (error: unknown) => {
        getLoggerSafe().warn("Write confirmation could not be asked", {
          error: error instanceof Error ? error.message : String(error),
        });
        settle(CONFIRMATION_NOT_ANSWERED);
      });
  });
}

// ─── Functions ────────────────────────────────────────────────────────────────

/** How many batch operations a confirmation prompt names one by one (ORC-22). */
const MAX_BATCH_OPERATIONS_LISTED = 10;
const MAX_BATCH_TARGET_CHARS = 100;

/** One batch operation as a prompt line: the tool and what it acts on. */
function describeBatchOperation(op: unknown): string {
  if (typeof op !== "object" || op === null) return "? (unreadable operation)";
  const record = op as Record<string, unknown>;
  const tool = String(record["tool"] ?? "?");
  const rawInput = record["input"];
  const input = typeof rawInput === "object" && rawInput !== null ? (rawInput as Record<string, unknown>) : {};
  const text = (key: string): string | undefined =>
    typeof input[key] === "string" ? (input[key] as string) : undefined;
  const oldPath = text("old_path");
  const target =
    text("command")
    ?? (oldPath !== undefined ? `${oldPath} → ${text("new_path") ?? "?"}` : undefined)
    ?? text("path")
    ?? text("message");
  if (target === undefined) return tool;
  const flat = target.replace(/\s+/g, " ").trim();
  return `${tool}: ${flat.length > MAX_BATCH_TARGET_CHARS ? `${flat.slice(0, MAX_BATCH_TARGET_CHARS)}…` : flat}`;
}

/** A prompt for a list of dispatched operations: their counts, then each by what it touches. */
function describeOperations(
  subject: string,
  runner: string,
  ops: readonly unknown[],
): { question: string; details: string } {
  const names = ops
    .map((op) => (typeof op === "object" && op !== null ? String((op as Record<string, unknown>)["tool"] ?? "?") : "?"));
  const counts = new Map<string, number>();
  for (const n of names) counts.set(n, (counts.get(n) ?? 0) + 1);
  const summary = Array.from(counts.entries()).map(([n, c]) => `${c}× ${n}`).join(", ");
  // ORC-22: counts alone are not informed consent — name what each
  // operation touches (its path or command), capped.
  const listed = ops.slice(0, MAX_BATCH_OPERATIONS_LISTED).map((op) => `- ${describeBatchOperation(op)}`);
  if (ops.length > MAX_BATCH_OPERATIONS_LISTED) {
    listed.push(`- …and ${ops.length - MAX_BATCH_OPERATIONS_LISTED} more`);
  }
  return {
    question: `Confirm ${subject} of ${ops.length} operation${ops.length === 1 ? "" : "s"} (${summary || "unreadable"})?`,
    details: [`Running ${runner}: ${summary || "operations could not be read"}`, ...listed].join("\n"),
  };
}

/** Tri-state so callers can tell a human "No" from "no human was reachable". */
export type WriteConfirmationOutcome = "approved" | "denied" | "unavailable";

export async function requestWriteConfirmation(
  // Typed as the minimal IChannelSender: the gate relies entirely on the
  // runtime `supportsInteractivity` guard below to widen to the interactive
  // surface, so it never touches an IChannelAdapter-only member. Accepting the
  // narrower type lets non-adapter callers (e.g. CommandHandler) reuse it.
  channel: IChannelSender,
  chatId: string,
  userId: string | undefined,
  toolName: string,
  input: Record<string, unknown>,
  // The steps of a synthesized chain, when `toolName` is one. A chain has no
  // path of its own, so without them the prompt read "file edit: `unknown`".
  chainOperations?: readonly BatchOperation[],
  wait: { readonly signal?: AbortSignal; readonly why?: string } = {},
): Promise<WriteConfirmationOutcome> {
  if (!supportsInteractivity(channel)) {
    return "unavailable";
  }

  let question: string;
  let details: string;

  if (chainOperations !== undefined) {
    ({ question, details } = describeOperations(`chain \`${toolName}\``, toolName, chainOperations));
  } else switch (toolName) {
    case "file_delete":
      question = `Confirm delete: \`${input["path"]}\`?`;
      details = `Permanently deleting ${input["path"]}`;
      break;
    case "file_rename":
      question = `Confirm rename: \`${input["old_path"]}\` → \`${input["new_path"]}\`?`;
      details = `Moving ${input["old_path"]} to ${input["new_path"]}`;
      break;
    case "file_delete_directory":
      question = `Confirm DELETE directory: \`${input["path"]}\`?`;
      details = `Recursively deleting ${input["path"]} and ALL contents`;
      break;
    case "shell_exec":
      question = `Confirm shell command: \`${String(input["command"]).slice(0, 100)}\`?`;
      details = `Running: ${input["command"]}`;
      break;
    case "git_commit":
      question = `Confirm git commit: "${String(input["message"]).slice(0, 80)}"?`;
      details = `Creating git commit`;
      break;
    case "git_push": {
      // Name what is being pushed where: the prompt used to show neither the
      // branch nor, in the question, the remote.
      const remote = String(input["remote"] ?? "origin");
      const branch = input["branch"] ? `branch \`${String(input["branch"])}\`` : "the current branch";
      const upstream = input["set_upstream"] ? " and set it as upstream" : "";
      question = `Confirm git push of ${branch} to remote \`${remote}\`?`;
      details = `Pushing ${branch} to ${remote}${upstream}`;
      break;
    }
    case "batch_execute": {
      // audited 2026-09-02: a batch used to fall to the default and ask
      // "Confirm file edit: unknown?" — the human could not see what they
      // were approving. Name the operations.
      const ops = Array.isArray(input["operations"]) ? (input["operations"] as unknown[]) : [];
      ({ question, details } = describeOperations("batch", "batch_execute", ops));
      break;
    }
    default: {
      const path = input["path"];
      if (typeof path !== "string") {
        question = `Confirm \`${toolName}\`?`;
        details = `Running ${toolName}`;
        break;
      }
      question = `Confirm file ${toolName === "file_write" ? "create/overwrite" : "edit"}: \`${path}\`?`;
      details = toolName === "file_edit" ? `Replacing text in ${path}` : `Writing to ${path}`;
    }
  }

  if (wait.why) details = `${details}\nWhy this is asked: ${wait.why}.`;

  const response = await answerOrNone(
    () => channel.requestConfirmation({ chatId, userId, question, options: ["Yes", "No"], details }),
    wait.signal,
  );

  if (YES.test(response.trim())) return "approved";
  // A confirmation that timed out (e.g. the web portal tab was closed, so no
  // client ever saw the question) is NOT a human saying no — reporting it as
  // "cancelled by user" was a lie that also read as non-retryable guidance.
  return response === CONFIRMATION_NOT_ANSWERED ? "unavailable" : "denied";
}

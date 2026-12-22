/**
 * Orchestrator Write Gate — standalone function for requesting user confirmation
 * before executing destructive/write tool operations.
 *
 * Extracted from orchestrator.ts to reduce its line count.
 */

import type { IChannelSender } from "../channels/channel-core.interface.js";
import { supportsInteractivity } from "../channels/channel-core.interface.js";
import { CONFIRMATION_NOT_ANSWERED } from "../channels/confirmation-payload.js";
import { resolveAutonomousModeWithDefault, type UserProfileStore } from "../memory/unified/user-profile-store.js";
import type { DMPolicy } from "../security/dm-policy.js";
import { getLoggerSafe } from "../utils/logger.js";
import type { BatchOperation } from "./autonomy/batch-write-gate.js";

// ─── Who can be asked ─────────────────────────────────────────────────────────

/** A person who asked for a task from a chat and can be asked about what it does. */
export interface WaitingPerson {
  readonly userId?: string;
  /** Nobody is to be asked: what would have been asked about is denied. */
  silent?: boolean;
}

const MAX_WAITING_TASKS = 10_000;
const waitingByTaskId = new Map<string, WaitingPerson>();
const taskOfPerson = new WeakMap<WaitingPerson, string>();

/**
 * The hold on a task: a question of its lineage got no yes (refused, unanswered
 * or still open). It is kept on the task's row, which a continuation inherits,
 * so neither a retry nor a restart forgets it (task-storage.ts).
 */
export interface WriteHolds {
  isWriteWithheld(taskId: string): boolean;
  setWriteWithheld(taskId: string, withheld: boolean): void;
}

let writeHolds: WriteHolds | undefined;

export function keepWriteHoldsIn(store: WriteHolds): void {
  writeHolds = store;
}

export function releaseWriteHolds(store: WriteHolds): void {
  if (writeHolds === store) writeHolds = undefined;
}

/** The task a run belongs to: a supervisor node runs as `<task id>:<node id>`. */
function taskOfRun(runId: string): string {
  return runId.split(":", 1)[0]!;
}

/** A task that takes over work of a held run is held too (the goal hand-off). */
export function inheritWriteHold(fromRunId: string | undefined, toTaskId: string): void {
  if (fromRunId !== undefined && writeHolds?.isWriteWithheld(taskOfRun(fromRunId))) {
    writeHolds.setWriteWithheld(toTaskId, true);
  }
}

/**
 * Record that a person sent the chat request `task` runs. Kept by task id, in
 * memory: an automatic retry or resume and a task found after a restart are not
 * recorded, so nothing waits for a person on them. A campaign's and a daemon's
 * tasks never are, also when a person resumes one.
 */
export function noteWaitingPerson<
  T extends { readonly id: string; readonly origin?: string; readonly campaignId?: string } | null | undefined,
>(task: T, asker: { readonly userId?: string }): T {
  if (task && !task.campaignId && task.origin !== "daemon") {
    const person: WaitingPerson = { userId: asker.userId };
    taskOfPerson.set(person, task.id);
    waitingByTaskId.set(task.id, person);
    if (waitingByTaskId.size > MAX_WAITING_TASKS) {
      waitingByTaskId.delete(waitingByTaskId.keys().next().value!);
    }
  }
  return task;
}

export function waitingPersonOf(taskRunId: string | undefined): WaitingPerson | undefined {
  return taskRunId === undefined ? undefined : waitingByTaskId.get(taskRunId);
}

/** Whether a question can reach this chat. A hub answers per chat: its members differ. */
function canAskChat(channel: IChannelSender, chatId: string): boolean {
  if (!supportsInteractivity(channel)) return false;
  const perChat = channel as { canRequestConfirmation?(chatId: string): boolean };
  return perChat.canRequestConfirmation?.(chatId) ?? true;
}

/**
 * Whether the tool hands work to a sub-agent (delegate_*, swarm_tasks). It
 * writes nothing itself, so there is nothing to ask; what a sub-agent writes,
 * it writes without asking anybody.
 */
function handsWorkToSubAgent(tool: unknown): boolean {
  return (tool as { metadata?: { category?: string } } | undefined)?.metadata?.category === "delegation";
}

export interface BackgroundAsk {
  readonly mode: string;
  readonly chatId: string;
  readonly userId?: string;
  /** The tool about to run. */
  readonly tool: unknown;
  /** The running task's ids. A supervisor node has a run id of its own. */
  readonly run: { readonly taskRunId?: string; readonly identityKey?: string } | undefined;
  readonly channel: IChannelSender;
  readonly dmPolicy: Pick<DMPolicy, "isAutonomousActive">;
  readonly profiles: UserProfileStore | undefined;
  readonly autonomousDefault: { readonly enabled: boolean; readonly hours: number };
}

/**
 * Whom a write in this run answers to. The sender, when it is their chat
 * request's own run and the channel can ask. A silent stand-in, which denies
 * what would be asked about, when the task is held and nobody is to be asked
 * (an automatic retry or resume, a supervisor node). Otherwise undefined: the
 * run goes on without a question, as autonomous mode always does.
 */
export async function waitingPersonToAsk(ask: BackgroundAsk): Promise<WaitingPerson | undefined> {
  if (ask.mode !== "background" && ask.mode !== "delegated") return undefined;
  const runId = ask.run?.taskRunId;
  if (runId === undefined) return undefined;
  const held = writeHolds?.isWriteWithheld(taskOfRun(runId)) ?? false;
  const own = ask.mode === "background" ? waitingByTaskId.get(runId) : undefined;
  const sender = own && canAskChat(ask.channel, ask.chatId) ? own : undefined;

  let person: WaitingPerson | undefined;
  if (handsWorkToSubAgent(ask.tool)) person = held ? { silent: true } : undefined;
  else person = sender ?? (held ? { silent: true } : undefined);
  if (!person) return undefined;
  return (await isAutonomousSender(ask, sender?.userId ?? ask.userId)) ? undefined : person;
}

/**
 * The interactive path loads a stored autonomous mode into the policy on each
 * message; a background run never does, so the profile is read here.
 */
async function isAutonomousSender(ask: BackgroundAsk, userId: string | undefined): Promise<boolean> {
  const identityKey = ask.run?.identityKey;
  if (identityKey && ask.dmPolicy.isAutonomousActive(ask.chatId, identityKey)) return true;
  if (ask.dmPolicy.isAutonomousActive(ask.chatId, userId)) return true;
  if (!ask.profiles) return false;
  try {
    const senderKey = userId ?? ask.chatId;
    const stored = await resolveAutonomousModeWithDefault(ask.profiles, identityKey ?? senderKey, ask.autonomousDefault);
    // `/autonomous` stores under the platform user id, which a linked identity differs from.
    return stored.enabled || (await ask.profiles.isAutonomousMode(senderKey)).enabled;
  } catch (error) {
    getLoggerSafe().warn("Autonomous mode could not be read; the sender will be asked", {
      chatId: ask.chatId,
      error: error instanceof Error ? error.message : String(error),
    });
    return false;
  }
}

/**
 * The channel's answer, or "not answered" when the run is cancelled first or
 * the question cannot be put. It never rejects and never outlives the run.
 */
function answerOrNone(question: () => Promise<string>, signal: AbortSignal | undefined): Promise<string> {
  return new Promise((resolve) => {
    if (signal?.aborted) {
      resolve(CONFIRMATION_NOT_ANSWERED);
      return;
    }
    const settle = (answer: string): void => {
      signal?.removeEventListener("abort", onAbort);
      resolve(answer);
    };
    const onAbort = (): void => settle(CONFIRMATION_NOT_ANSWERED);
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

const CONTENT_FIELDS = ["content", "new_string", "new_text", "text", "body", "data"] as const;
const OLD_FIELDS = ["old_string", "old_text"] as const;

function lineCount(value: unknown): number | null {
  if (typeof value !== "string") return null;
  if (value.length === 0) return 0;
  return value.split("\n").length;
}

/**
 * How many lines a write would change, derived from the tool input.
 *
 * audited 2026-09-02: the confirmation gate used to hand DMPolicy a stub diff
 * with `totalChanges: 1`, so the SMART line threshold compared 1 >= 50 on every
 * write ever made and could never fire. This derives a real count where one
 * exists and says `known: false` where it does not, so the caller can treat
 * an unmeasurable write as exceeding the threshold rather than as one line.
 */
export function estimateWriteChangeLines(
  toolName: string,
  input: Record<string, unknown>,
): { totalChanges: number; known: boolean } {
  if (toolName === "batch_execute") {
    return estimateOperationsChangeLines(Array.isArray(input["operations"]) ? (input["operations"] as unknown[]) : []);
  }
  if (toolName === "file_delete" || toolName === "file_delete_directory" || toolName === "file_rename") {
    // Destructive by classification; the prompt fires on that, not on size.
    return { totalChanges: 0, known: true };
  }
  let newest: number | null = null;
  for (const field of CONTENT_FIELDS) {
    const n = lineCount(input[field]);
    if (n !== null) { newest = n; break; }
  }
  if (newest === null) return { totalChanges: 0, known: false };
  let oldest = 0;
  for (const field of OLD_FIELDS) {
    const n = lineCount(input[field]);
    if (n !== null) { oldest = n; break; }
  }
  return { totalChanges: Math.max(newest, oldest), known: true };
}

/**
 * The lines a list of dispatched operations would change: a batch's operations
 * array, or a synthesized chain's plan. A chain's own input says nothing about
 * what its steps write, so it is sized by its steps, as a batch is.
 */
export function estimateOperationsChangeLines(ops: readonly unknown[]): { totalChanges: number; known: boolean } {
  let total = 0;
  for (const op of ops) {
    if (typeof op !== "object" || op === null) return { totalChanges: 0, known: false };
    const rec = op as Record<string, unknown>;
    const nested = estimateWriteChangeLines(
      String(rec["tool"] ?? ""),
      (typeof rec["input"] === "object" && rec["input"] !== null ? rec["input"] : {}) as Record<string, unknown>,
    );
    if (!nested.known) return { totalChanges: 0, known: false };
    total += nested.totalChanges;
  }
  return { totalChanges: total, known: ops.length > 0 };
}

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
  wait: { readonly signal?: AbortSignal; readonly asker?: WaitingPerson } = {},
): Promise<WriteConfirmationOutcome> {
  if (!supportsInteractivity(channel) || wait.asker?.silent) {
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

  // Held before the question goes out: a restart while it is open keeps it.
  // Only a yes lifts it, and only when this question is what placed it.
  const taskId = wait.asker && taskOfPerson.get(wait.asker);
  const heldBefore = taskId !== undefined && writeHolds?.isWriteWithheld(taskId) === true;
  if (taskId !== undefined && !heldBefore) writeHolds?.setWriteWithheld(taskId, true);

  const response = await answerOrNone(
    () => channel.requestConfirmation({ chatId, userId, question, options: ["Yes", "No"], details }),
    wait.signal,
  );

  if (response === "Yes") {
    if (taskId !== undefined && !heldBefore) writeHolds?.setWriteWithheld(taskId, false);
    return "approved";
  }
  // A confirmation that timed out (e.g. the web portal tab was closed, so no
  // client ever saw the question) is NOT a human saying no — reporting it as
  // "cancelled by user" was a lie that also read as non-retryable guidance.
  if (response === CONFIRMATION_NOT_ANSWERED) {
    // One wait per task: its conversation is held while a question is open.
    if (wait.asker) wait.asker.silent = true;
    return "unavailable";
  }
  return "denied";
}

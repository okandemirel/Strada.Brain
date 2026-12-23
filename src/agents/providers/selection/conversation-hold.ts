/**
 * No mid-conversation switch (design section 6): the choice is made once per
 * conversation and kept until the chosen model fails there, the owner changes
 * the chat's model, or the conversation is idle for a day.
 *
 * A person's messages are one conversation, keyed by chat, so the next message
 * keeps the model. A campaign, daemon or agent run has nobody to send a next
 * message, so each run decides for itself.
 */

import { AsyncLocalStorage } from "node:async_hooks";
import { runProvenance } from "../../../learning/run-provenance.js";
import { feedModelId } from "./model-facts.js";

export interface SelectionRun {
  readonly chatId: string;
  readonly conversationId?: string;
  readonly taskRunId?: string;
  /** A supervisor node: its own conversation, not chosen for yet. */
  readonly delegated?: boolean;
}

const current = new AsyncLocalStorage<SelectionRun>();

/** Runs `fn` as part of `run`'s conversation, the callbacks of its model calls included. */
export function withSelectionConversation<T>(run: SelectionRun, fn: () => T): T {
  return current.run(run, fn);
}

export function selectionRun(): SelectionRun | undefined {
  return current.getStore();
}

/** The running conversation's key; undefined outside one. */
export function conversationKey(): string | undefined {
  const run = current.getStore();
  if (!run) return undefined;
  return runProvenance()?.unattended && run.taskRunId
    ? `run\u0000${run.taskRunId}`
    : `chat\u0000${run.chatId}\u0000${run.conversationId ?? ""}`;
}

export const HOLD_IDLE_MS = 24 * 60 * 60 * 1000;
const MAX_CONVERSATIONS = 2000;

export const seatModelKey = (seat: string, model: string): string => `${seat}\u0000${feedModelId(seat, model)}`;

interface Held<T> {
  /** What the owner's setting was when the choice was made. */
  signature: string;
  /** Absent until a choice is made, and again once it must be made anew. */
  decision?: { readonly pick: T | undefined; readonly baseline: string };
  readonly failed: Set<string>;
  usedAt: number;
}

export class ConversationHolds<T extends { readonly seat: string; readonly model: string }> {
  private readonly held = new Map<string, Held<T>>();

  constructor(private readonly now: () => number) {}

  /**
   * The conversation's choice, made by `decide` when it has none, or when the
   * one it has no longer `stands`. `baseline` is the seatModelKey of what
   * today's code would run.
   */
  choose(
    key: string,
    signature: string,
    baseline: string,
    decide: (failed: ReadonlySet<string>) => T | undefined,
    stands: (pick: T | undefined) => boolean = () => true,
  ): T | undefined {
    const entry = this.entry(key, signature);
    if (entry.decision && !stands(entry.decision.pick)) entry.decision = undefined;
    entry.decision ??= { pick: decide(entry.failed), baseline };
    return entry.decision.pick;
  }

  failedHere(key: string, seat: string, model: string): boolean {
    return this.held.get(key)?.failed.has(seatModelKey(seat, model)) ?? false;
  }

  /**
   * A model failed this conversation: it is not picked for it again. A failed
   * pick leaves the conversation on what today's code runs. When that fails
   * with no pick in place, the choice is open again; another member's failure
   * (a reviewer's, a fallback's) changes nothing.
   */
  failed(key: string, seat: string, model: string): void {
    const entry = this.held.get(key);
    if (!entry) return;
    const failed = seatModelKey(seat, model);
    entry.failed.add(failed);
    const { decision } = entry;
    if (decision?.pick && seatModelKey(decision.pick.seat, decision.pick.model) === failed) {
      entry.decision = { pick: undefined, baseline: decision.baseline };
    } else if (decision && !decision.pick && decision.baseline === failed) {
      entry.decision = undefined;
    }
  }

  private entry(key: string, signature: string): Held<T> {
    const now = this.now();
    let entry = this.held.get(key);
    if (entry && now - entry.usedAt > HOLD_IDLE_MS) entry = undefined;
    entry ??= { signature, failed: new Set(), usedAt: now };
    // The owner changed the chat's model: what was chosen against the old one is void.
    if (entry.signature !== signature) {
      entry.signature = signature;
      entry.decision = undefined;
    }
    entry.usedAt = now;
    this.held.delete(key);
    this.held.set(key, entry);
    if (this.held.size > MAX_CONVERSATIONS) this.held.delete(this.held.keys().next().value!);
    return entry;
  }
}

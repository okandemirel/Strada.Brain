/**
 * What a user reads when a run stops.
 *
 * A run ends with two descriptions of why: a `reason`, which the control plane
 * writes for itself, and the worker's `output`, which is what it wanted to say
 * to a person. The reason was preferred outright — `reason ?? (output || ...)` —
 * and reason is essentially always set, so output was unreachable.
 *
 * Measured live 2026-08-23: the agent stopped to ask a question, the control
 * plane wrote `blocked:ask_user`, and that tag became the entire stored
 * result. The question itself, the only part anyone could act on, was
 * discarded. An unattended run that stops to ask
 * something and will not say what it asked cannot be answered, and cannot be
 * resumed.
 */

import { isStockNotice } from "../agents/autonomy/terminal-outcome.js";

/**
 * A control-plane tag rather than a sentence: "blocked", "blocked:ask_user",
 * "failed:provider:timeout", "terminal-failure".
 *
 * No spaces and no capitals is the whole test. Anything a person wrote to
 * explain an ending has one or the other — "Compilation failed: 3 errors" keeps
 * its colon and is still an explanation.
 */
const MACHINE_TAG_RE = /^[a-z][a-z0-9_-]*(?::[a-z0-9_-]+)*$/u;

function isMachineTag(text: string): boolean {
  return MACHINE_TAG_RE.test(text);
}

/**
 * The message to store and show for a terminal outcome.
 *
 * The reason usually IS the explanation — "All providers failed: ..." — and
 * stays preferred. What changes is that a bare tag never wins over something a
 * person can read: it identifies the branch for the log, and the log already
 * has it from "Task settling".
 */
export function terminalMessage(
  reason: string | null | undefined,
  output: string | null | undefined,
  fallback: string,
): string {
  const trimmedReason = reason?.trim() ?? "";
  const trimmedOutput = output?.trim() ?? "";

  if (trimmedReason !== "" && !isMachineTag(trimmedReason)) return trimmedReason;
  if (trimmedOutput !== "") return trimmedOutput;
  return trimmedReason !== "" ? trimmedReason : fallback;
}

/**
 * Why a supervised step stopped: the same words, with a tag that says more than
 * the status ("blocked:ask_user", "blocked:provider_unavailable") kept ahead of
 * them. The supervisor and the campaign decide from that tag, and it is read
 * from the front of a cut line.
 */
export function taggedTerminalMessage(
  reason: string | null | undefined,
  output: string | null | undefined,
  fallback: string,
): string {
  // The system's stock notice for a stop is not something the worker said.
  const words = terminalMessage(reason, isStockNotice(output) ? "" : output, fallback);
  const tag = reason?.trim() ?? "";
  return tag.includes(":") && isMachineTag(tag) && words !== tag ? `${tag} — ${words}` : words;
}

/**
 * What an operator reads about routing (design section 10): the model of each
 * routing decision, and the text of `/routing info`.
 */

import type { ExecutionTrace, PhaseOutcome, PhaseScore, RoutingDecision } from "../../../agent-core/routing/routing-types.js";
import type { RuntimeArtifact } from "../../../learning/types.js";
import { providerRecordKey } from "../provider-identity.js";
import type { RosterView } from "./roster-view.js";

/** What names the model behind a seat; every part of it may be missing. */
export interface SeatModels {
  getActiveInfo?(identityKey: string): { providerName?: string; model?: string; selectionMode?: string } | null | undefined;
  listAvailable?(): ReadonlyArray<{ readonly name: string; readonly defaultModel?: string }>;
}

/**
 * The model a decision runs. Only a substitution names one itself; otherwise it
 * is the one the identity chose on that seat, or the seat's configured model.
 */
export function decisionModel(
  decision: { readonly provider: string; readonly model?: string; readonly identityKey?: string },
  seats: SeatModels | undefined,
  identityKey: string,
): string | undefined {
  if (decision.model) return decision.model;
  const active = seats?.getActiveInfo?.(decision.identityKey ?? identityKey);
  if (active?.model && providerRecordKey(active.providerName ?? "") === providerRecordKey(decision.provider)) return active.model;
  const seat = providerRecordKey(decision.provider);
  return seats?.listAvailable?.().find((entry) => providerRecordKey(entry.name) === seat)?.defaultModel;
}

export interface RoutingInfo {
  readonly identityKey: string;
  readonly seats?: SeatModels;
  readonly decisions: readonly RoutingDecision[];
  readonly executionTraces: readonly ExecutionTrace[];
  readonly phaseOutcomes: readonly PhaseOutcome[];
  readonly phaseScores: readonly PhaseScore[];
  readonly artifacts: readonly RuntimeArtifact[];
  /** Absent where model selection is not wired. */
  readonly roster?: RosterView;
}

const STATES = ["configured", "found", "passed", "rejected", "unmeasured", "gone"] as const;

function selectionSection(view: RosterView, info: RoutingInfo): string {
  const counts = STATES.map((state) => `${state} ${view.candidates.filter((c) => c.state === state).length}`);
  const benched = view.candidates.filter((c) => c.benchedUntil !== undefined).length;
  const lines = [
    `Mode: \`${view.mode}\``,
    `Price ceiling: \`$${view.priceCeiling}\` per million tokens (from ${view.ceilingFrom})`,
    view.pins.length > 0
      ? `Pins: ${view.pins.map((pin) => `\`${pin}\``).join(", ")} (MODEL_PINS; remove the entry to undo)`
      : "Pins: none in MODEL_PINS",
  ];
  const active = info.seats?.getActiveInfo?.(info.identityKey);
  if (active?.selectionMode === "strada-hard-pin") {
    lines.push(`This chat is pinned to \`${active.providerName}\` (model: \`${active.model}\`); undo with \`/model reset\``);
  }
  lines.push(`Models: ${counts.join(", ")}, benched ${benched}`);
  return `*Model Selection*\n\n${lines.join("\n")}`;
}

function decisionLine(decision: RoutingDecision, info: RoutingInfo): string {
  const model = decisionModel(decision, info.seats, info.identityKey);
  const modelPart = model ? ` model=\`${model}\`` : "";
  const catalogSignal = decision.catalogSignal
    ? ` freshness=\`${decision.catalogSignal.freshnessScore.toFixed(2)}\` alignment=\`${decision.catalogSignal.alignmentScore.toFixed(2)}\`${decision.catalogSignal.stale ? " stale=`yes`" : ""}`
    : "";
  return `\`${decision.task.type}\` -> \`${decision.provider}\`${modelPart}${catalogSignal} (${decision.reason})`;
}

/** The markdown of `/routing info`; undefined when there is nothing to show. */
export function routingInfoText(info: RoutingInfo): string | undefined {
  const sections: string[] = [];
  if (info.roster) sections.push(selectionSection(info.roster, info));
  if (info.decisions.length > 0) {
    const lines = info.decisions.map((decision) => decisionLine(decision, info));
    sections.push(`*Recent Routing Decisions*\n\n${lines.join("\n")}`);
  }
  if (info.executionTraces.length > 0) {
    const lines = info.executionTraces.map((trace) => {
      const modelPart = trace.model ? ` model=\`${trace.model}\`` : "";
      return `\`${trace.phase}/${trace.role}\` -> \`${trace.provider}\`${modelPart} source=\`${trace.source}\` (${trace.reason})`;
    });
    sections.push(`*Recent Runtime Execution*\n\n${lines.join("\n")}`);
  }
  if (info.phaseOutcomes.length > 0) {
    const lines = info.phaseOutcomes.map((outcome) => {
      const modelPart = outcome.model ? ` model=\`${outcome.model}\`` : "";
      return `\`${outcome.phase}/${outcome.role}\` -> \`${outcome.provider}\`${modelPart} status=\`${outcome.status}\` source=\`${outcome.source}\` (${outcome.reason})`;
    });
    sections.push(`*Recent Phase Outcomes*\n\n${lines.join("\n")}`);
  }
  if (info.phaseScores.length > 0) {
    const lines = info.phaseScores.map((entry) =>
      `\`${entry.phase}/${entry.role}\` -> \`${entry.provider}\` score=\`${entry.score.toFixed(2)}\` samples=\`${entry.sampleSize}\` verifier=\`${entry.verifierCleanRate.toFixed(2)}\` rollback=\`${entry.rollbackRate.toFixed(2)}\` retries=\`${entry.avgRetryCount.toFixed(2)}\` cost=\`${Math.round(entry.avgTokenCost)}\` repeats=\`${entry.repeatedFailureCount}\` approved=\`${entry.approvedCount}\` continued=\`${entry.continuedCount}\` replanned=\`${entry.replannedCount}\` failed=\`${entry.failedCount}\``);
    sections.push(`*Adaptive Phase Scores*\n\n${lines.join("\n")}`);
  }
  if (info.artifacts.length > 0) {
    const lines = info.artifacts.map((artifact) => {
      const scope = artifact.projectWorldFingerprint ? "project-scoped" : "general";
      const sampleCount = (artifact.stats.shadowSampleCount ?? 0) + (artifact.stats.activeUseCount ?? 0);
      return `\`${artifact.kind}\` state=\`${artifact.state}\` samples=\`${sampleCount}\` clean=\`${artifact.stats.cleanCount}\` retry=\`${artifact.stats.retryCount}\` failed=\`${artifact.stats.failureCount}\` blocker=\`${artifact.stats.blockerCount}\` scope=\`${scope}\` (${artifact.lastStateReason ?? artifact.description})`;
    });
    sections.push(`*Runtime Self-Improvement*\n\n${lines.join("\n")}`);
  }
  return sections.length > 0 ? sections.join("\n\n") : undefined;
}

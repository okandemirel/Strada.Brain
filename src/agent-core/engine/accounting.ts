/**
 * Agent Core v2 — engine accounting (relocation Step 1; blueprint: project_v2_engine_relocation).
 *
 * The telemetry/usage leaf of the port's method surface, moved VERBATIM from orchestrator.ts
 * (mechanical `this.X` → `deps.X`): execution-trace recording, provider/auxiliary usage, task
 * metrics, and the failure classification the spine's verdict gate consumes. The shell keeps
 * one-line delegates until every caller relocates (Steps 2-9).
 *
 * Import rule (cycle safety): orchestrator-FREE leaves only — see engine-deps.ts.
 */

import type { ProviderResponse } from "../../agents/providers/provider-core.interface.js";
import type { TaskUsageEvent } from "../../tasks/types.js";
import type { AgentPhase } from "../../agents/agent-state.js";
import type { TaskType } from "../../metrics/metrics-types.js";
import type { SupervisorAssignment } from "../../agents/orchestrator-supervisor-routing.js";
import type { TaskClassification } from "../routing/routing-types.js";
import {
  recordProviderUsage as recordProviderUsageHelper,
  type SupervisorRoutingContext,
} from "../../agents/orchestrator-supervisor-routing.js";
import { buildExecutionTraceRecord, buildPhaseOutcomeRecord } from "../../agents/orchestrator-phase-telemetry.js";
import type {
  ExecutionPhase,
  ExecutionTraceSource,
  PhaseOutcomeStatus,
  PhaseOutcomeTelemetry,
} from "../routing/routing-types.js";
import type { ClassifyFailureParams, FailureVerdictContribution } from "../runner/orchestrator-port.js";
import type { EngineRunContext } from "./engine-deps.js";
import { debitRunBudget } from "../control/budget-scope.js";
import type { OwnerlessBilling, ProviderUsageLedger } from "../../agents/providers/billed-call.js";
import type { BudgetSource, CostMetadata } from "../../budget/budget-types.js";
import { estimateCostWithCache } from "../../common/cost-model.js";

/** The dependency slice the accounting functions read (grows only with this module). */
export interface AccountingDeps {
  /** Shell callback — the supervisor routing context is assembled from shell fields. */
  readonly getSupervisorRoutingContext: () => SupervisorRoutingContext;
  /** Shell callback — resolves the ALS-scoped task run id (explicit id wins). */
  readonly resolveTaskRunId: (chatId?: string, explicitTaskRunId?: string) => string | undefined;
  readonly providerRouter?: {
    recordExecutionTrace?: (record: ReturnType<typeof buildExecutionTraceRecord>) => void;
    recordPhaseOutcome?: (record: ReturnType<typeof buildPhaseOutcomeRecord>) => void;
  };
  readonly metricsRecorder: {
    startTask: (opts: {
      sessionId: string;
      taskDescription: string;
      taskType: TaskType;
      parentTaskId?: string;
      instinctIds?: string[];
    }) => string;
    endTask: (metricId: string, result: RecordMetricEndResult) => void;
  } | null;
  readonly metrics?: {
    recordTokenUsage: (inputTokens: number, outputTokens: number, provider: string) => void;
  };
  readonly rateLimiter?: {
    recordTokenUsage: (
      inputTokens: number,
      outputTokens: number,
      provider: string,
      model?: string,
      cache?: { cacheCreationInputTokens?: number; cacheReadInputTokens?: number },
    ) => void;
  };
}

export interface RecordExecutionTraceParams {
  chatId?: string;
  identityKey: string;
  assignment: SupervisorAssignment;
  phase: ExecutionPhase;
  source?: ExecutionTraceSource;
  task: TaskClassification;
  reason?: string;
  taskRunId?: string;
}

export interface RecordPhaseOutcomeParams {
  chatId?: string;
  identityKey: string;
  assignment: SupervisorAssignment;
  phase: ExecutionPhase;
  status: PhaseOutcomeStatus;
  task: TaskClassification;
  source?: ExecutionTraceSource;
  reason?: string;
  telemetry?: PhaseOutcomeTelemetry;
  taskRunId?: string;
  awaitsOwner?: boolean;
}

export interface RecordMetricEndResult {
  agentPhase: AgentPhase;
  iterations: number;
  toolCallCount: number;
  hitMaxIterations?: boolean;
  iterationBudgetReached?: boolean;
  continuedAfterBudget?: boolean;
  epochCount?: number;
  terminatedByIterationBudget?: boolean;
}

/**
 * Where a consensus reviewer's spend goes: the SAME path a model turn's
 * usage takes (metrics, the rate limiter's daily cost, the task's onUsage),
 * not the task callback alone — which skipped the limiter and metrics, and
 * is absent on interactive runs (Codex 2026-09-17 #4).
 */
export function consensusUsageSink(
  deps: AccountingDeps,
  runCtx: { onUsage?: (usage: TaskUsageEvent) => void },
): (usage: TaskUsageEvent) => void {
  return (usage) => {
    recordProviderUsage(
      deps,
      usage.provider,
      {
        inputTokens: usage.inputTokens,
        outputTokens: usage.outputTokens,
        totalTokens: usage.inputTokens + usage.outputTokens,
        ...(usage.cacheCreationInputTokens === undefined ? {} : { cacheCreationInputTokens: usage.cacheCreationInputTokens }),
        ...(usage.cacheReadInputTokens === undefined ? {} : { cacheReadInputTokens: usage.cacheReadInputTokens }),
      },
      runCtx.onUsage,
      usage.model,
    );
  };
}

/**
 * One of the three entry points a served call is recorded through, all in this file: this funnel,
 * recordAuxiliaryUsage, and the direct-call ledger's record (createProviderUsageLedger). Through
 * recordServedCall it debits the Budget of the run the call was made in (budget-scope.ts), then
 * records it — metrics, the rate limiter's daily cost, the run's onUsage. A model turn, a goal
 * decomposition and a consensus reviewer all arrive here, each once (task #87).
 */
export function recordProviderUsage(
  deps: AccountingDeps,
  providerName: string,
  usage: ProviderResponse["usage"] | undefined,
  onUsage?: (usage: TaskUsageEvent) => void,
  modelId?: string,
): void {
  recordServedCall(deps.getSupervisorRoutingContext(), providerName, usage, onUsage, modelId, true);
}

/**
 * The one place a served call reaches the shared recorder: recordProviderUsage's and the direct-
 * call ledger's. A call a run pays for is debited from the Budget in scope first (task #87); a call
 * that belongs to no run is not (createProviderUsageLedger says why).
 */
function recordServedCall(
  counters: Pick<SupervisorRoutingContext, "metrics" | "rateLimiter">,
  providerName: string,
  usage: ProviderResponse["usage"] | undefined,
  onUsage: ((usage: TaskUsageEvent) => void) | undefined,
  modelId: string | undefined,
  runPays: boolean,
): void {
  if (runPays) debitRunBudget(usage, providerName, modelId);
  recordProviderUsageHelper(counters, providerName, usage, onUsage, modelId);
}

/** What the process ledger writes to: the counters a model turn bills, and the cost ledger. */
export interface ProviderUsageLedgerDeps {
  /** metrics (/api/metrics) and the rate limiter's daily wall: what recordProviderUsage writes. */
  readonly counters: Pick<SupervisorRoutingContext, "metrics" | "rateLimiter">;
  /** The cost ledger (UnifiedBudgetManager): where a call that belongs to no run is booked. */
  readonly budget?: { recordCost(amount: number, source: BudgetSource, metadata: CostMetadata): void };
}

/**
 * The ledger every direct provider call bills through (billed-call.ts, task #71).
 *
 * A call that is part of a run takes the run's own path: the hook a model turn
 * bills through, with the run's onUsage — which books the run's cost ledger row
 * itself, so nothing is booked twice — and the debit from the run's Budget in
 * scope (task #87: the supervisor's verification and triage calls run inside
 * its admission Budget, which its node slices are carved from). A call that
 * belongs to no run takes the same hook, and its cost is booked to the ledger
 * under the source the caller named, the way the background executor books a
 * task's (cache-aware price; a free model books nothing).
 *
 * An ownerless call debits no run's Budget, even when it happens to run inside
 * one (a session summary started from a turn, a daemon timer): the caller said
 * no run pays, its cost lands in the global ledger every run's cost cap is
 * seeded from, and charging the run it ran in as well would count it twice and
 * bill that run for work it did not ask for. Nor is it logged as unscoped: its
 * payer is named, so nothing goes unseen.
 */
export function createProviderUsageLedger(deps: ProviderUsageLedgerDeps): ProviderUsageLedger {
  return {
    record(served, billing) {
      const runPays = "run" in billing;
      const onUsage = runPays ? billing.run.onUsage : ownerlessUsageSink(deps.budget, billing);
      recordServedCall(deps.counters, served.provider, served.usage, onUsage, served.model, runPays);
    },
  };
}

function ownerlessUsageSink(
  budget: ProviderUsageLedgerDeps["budget"],
  billing: OwnerlessBilling,
): ((usage: TaskUsageEvent) => void) | undefined {
  if (!budget) return undefined;
  return (usage) => {
    const costUsd = estimateCostWithCache(usage, usage.provider);
    if (costUsd <= 0) return;
    budget.recordCost(costUsd, billing.ownerless, {
      model: usage.model ?? usage.provider,
      tokensIn: usage.inputTokens,
      tokensOut: usage.outputTokens,
      triggerName: billing.purpose,
      campaignId: billing.campaignId,
    });
  };
}

export function recordExecutionTrace(deps: AccountingDeps, params: RecordExecutionTraceParams): void {
  deps.providerRouter?.recordExecutionTrace?.(
    buildExecutionTraceRecord({
      identityKey: params.identityKey,
      assignment: params.assignment,
      phase: params.phase,
      source: params.source,
      task: params.task,
      reason: params.reason,
      timestampMs: Date.now(),
      chatId: params.chatId,
      taskRunId: deps.resolveTaskRunId(params.chatId, params.taskRunId),
    }),
  );
}

export function recordPhaseOutcome(deps: AccountingDeps, params: RecordPhaseOutcomeParams): void {
  deps.providerRouter?.recordPhaseOutcome?.(
    buildPhaseOutcomeRecord({
      identityKey: params.identityKey,
      assignment: params.assignment,
      phase: params.phase,
      status: params.status,
      awaitsOwner: params.awaitsOwner,
      task: params.task,
      timestampMs: Date.now(),
      source: params.source,
      reason: params.reason,
      telemetry: params.telemetry,
      chatId: params.chatId,
      taskRunId: deps.resolveTaskRunId(params.chatId, params.taskRunId),
    }),
  );
}

export function recordMetricEnd(
  deps: AccountingDeps,
  metricId: string | undefined,
  result: RecordMetricEndResult,
): void {
  if (metricId) {
    deps.metricsRecorder?.endTask(metricId, result);
  }
}

/**
 * A reviewer/assessment call's spend. `modelId` is the model that answered
 * (resolveServedIdentity): the limiter prices a "-free" model at $0 only when
 * it is told the model, and without it every review was billed at the
 * provider's table rate against the daily budget (security-config#6) — the
 * defect recordProviderUsage fixed for model turns on 2026-09-02.
 */
export function recordAuxiliaryUsage(
  deps: AccountingDeps,
  provider: string,
  usage: ProviderResponse["usage"] | undefined,
  sink?: (usage: TaskUsageEvent) => void,
  modelId?: string,
): void {
  if (!usage) {
    return;
  }

  // The run's Budget sees a reviewer's spend like a model turn's (task #87; see recordProviderUsage).
  debitRunBudget(usage, provider, modelId);
  const cache = {
    ...(usage.cacheCreationInputTokens === undefined ? {} : { cacheCreationInputTokens: usage.cacheCreationInputTokens }),
    ...(usage.cacheReadInputTokens === undefined ? {} : { cacheReadInputTokens: usage.cacheReadInputTokens }),
  };
  deps.metrics?.recordTokenUsage(usage.inputTokens, usage.outputTokens, provider);
  deps.rateLimiter?.recordTokenUsage(usage.inputTokens, usage.outputTokens, provider, modelId, cache);
  sink?.({
    provider,
    model: modelId,
    inputTokens: usage.inputTokens,
    outputTokens: usage.outputTokens,
    ...cache,
  });
}

/**
 * The spine's failure-verdict contribution (moved VERBATIM): records the tracker half on the
 * run's health adapter and classifies the failed call for the FailureLedger.
 */
export function classifyAgentCoreFailure(
  params: ClassifyFailureParams,
  runCtx: EngineRunContext,
): FailureVerdictContribution {
  runCtx.healthAdapter.setProvider(params.provider);
  runCtx.healthAdapter.recordFailure(); // tracker-half; false=non-benign is the only path here
  // A stalled or timed-out call is judged like any other failed call (ledger rule 7); a
  // task-level abort is read by the spine from runClock.taskToken itself.
  return { taskCancelReason: null, benign: false };
}

/**
 * Provider Router
 *
 * Scores each available provider against a TaskClassification using
 * configurable routing presets and live provider intelligence snapshots.
 * Zero overhead when only one provider is available.
 */

import type {
  TaskClassification,
  RoutingPreset,
  RoutingWeights,
  RoutingDecision,
  ProviderRoutingDecision,
  TaskType,
  ExecutionTrace,
  PhaseOutcome,
  PhaseScore,
  ExecutionPhase,
} from "./routing-types.js";
import { ROUTING_PRESETS } from "./routing-presets.js";
import { FreeSeatsFirst } from "./free-seats-first.js";
import type { ProviderCapabilities } from "../../agents/providers/provider.interface.js";
import type { ProviderCatalogSnapshot } from "../../agents/providers/provider-catalog.js";
import {
  getProviderIntelligenceSnapshot,
  type ModelIntelligenceLookup,
  type ProviderWorkload,
  type ProviderIntelligenceSnapshot,
} from "../../agents/providers/provider-knowledge.js";
import {
  type TrajectoryPhaseSignal,
  type TrajectoryPhaseSignalRetriever,
} from "./trajectory-phase-signal-retriever.js";
import type {
  DynamicBehavioralProfileStore,
  ModelWorkloadRanking,
  DynamicProfileSnapshot,
} from "../../agents/providers/dynamic-behavioral-profiles.js";
import type { WorkloadType } from "../../agents/providers/provider-behavioral-profiles.js";

/* ------------------------------------------------------------------ */
/*  Provider Manager structural interface (avoids hard coupling)      */
/* ------------------------------------------------------------------ */

export interface ProviderManagerRef {
  listAvailable(): Array<{ name: string; label: string; defaultModel: string }>;
  listExecutionCandidates?(identityKey?: string): Array<{
    name: string;
    label: string;
    defaultModel: string;
    capabilities?: ProviderCapabilities | null;
  } & CatalogTelemetry>;
  describeAvailable?(): Array<{
    name: string;
    label: string;
    defaultModel: string;
    capabilities: ProviderCapabilities | null;
  } & CatalogTelemetry>;
  getProviderCapabilities?(name: string, model?: string): ProviderCapabilities | undefined;
  getCatalogSnapshot?(identityKey?: string): ProviderCatalogSnapshot;
  isAvailable(name: string): boolean;
}

/**
 * Runtime provider health (ProviderHealthRegistry), structural so the router
 * stays decoupled. `isAvailable` is false while a provider is in cooldown.
 *
 * audited 2026-09-02: provider-health.ts's header named ProviderRouter as a
 * consumer, but the router only ever filtered on CREDENTIAL presence
 * (ProviderManager.isAvailable). A provider in an 8h quota cooldown kept
 * winning resolve() and was stamped into the supervisor assignment while the
 * chain silently answered from a sibling — usage, phase telemetry and the
 * router's own phase-reliability learning were credited to a provider that
 * produced nothing.
 */
export interface ProviderHealthRef {
  isAvailable(name: string): boolean;
}

/* ------------------------------------------------------------------ */
/*  TierRouter structural interface (facade — avoids hard coupling)   */
/* ------------------------------------------------------------------ */

/** Structural reference to TierRouter for delegation escalation compatibility */
export interface TierRouterRef {
  resolveProviderConfig(tier: string): { name: string; model: string };
  getEscalationTier(tier: string): string | null;
  getTypeEffectiveTier(type: string, defaultTier: string): string;
}

const MAX_DECISIONS = 100;
const PHASE_SCORE_PRIOR_WEIGHT = 4;
const PHASE_SCORE_NEUTRAL = 0.5;
const PHASE_SCORE_BIAS_WEIGHT = 0.18;
const PHASE_SCORE_VERDICT_WEIGHT = 0.14;
const PHASE_SCORE_VERIFIER_WEIGHT = 0.2;
const PHASE_SCORE_ROLLBACK_WEIGHT = 0.12;
const PHASE_SCORE_RETRY_WEIGHT = 0.1;
const PHASE_SCORE_COST_WEIGHT = 0.08;
const PHASE_SCORE_REPEAT_FAILURE_WEIGHT = 0.08;
const PHASE_SCORE_WORLD_CONTEXT_WEIGHT = 0.06;
const TRAJECTORY_SIGNAL_BIAS_WEIGHT = 0.12;
const CATALOG_FRESHNESS_WEIGHT = 0.08;
const OFFICIAL_ALIGNMENT_WEIGHT = 0.1;

type CatalogTelemetry = {
  catalogUpdatedAt?: number;
  catalogFreshnessScore?: number;
  catalogStale?: boolean;
  officialAlignmentScore?: number;
};

type AvailableProvider = {
  name: string;
  label: string;
  defaultModel: string;
  capabilities?: ProviderCapabilities | null;
} & CatalogTelemetry;

const TASK_TYPE_TO_WORKLOAD: Record<TaskType, ProviderWorkload> = {
  planning: "planning",
  "code-generation": "implementation",
  "code-review": "review",
  "simple-question": "coordination",
  conversational: "coordination",
  analysis: "analysis",
  refactoring: "implementation",
  "destructive-operation": "debugging",
  debugging: "debugging",
};

/* ------------------------------------------------------------------ */
/*  Public API                                                        */
/* ------------------------------------------------------------------ */

export class ProviderRouter {
  private weights: RoutingWeights;
  private presetName: string;
  private readonly decisions: RoutingDecision[] = [];
  private readonly executionTraces: ExecutionTrace[] = [];
  private readonly phaseOutcomes: PhaseOutcome[] = [];
  /**
   * Last executing provider, scoped by identityKey so concurrent chats/users
   * never contaminate each other's diversity scoring. The empty-string key
   * holds the global (identity-less) prior.
   */
  private readonly lastExecutingProvider = new Map<string, string>();
  private readonly modelIntelligence?: ModelIntelligenceLookup;
  private readonly trajectoryPhaseSignalRetriever?: TrajectoryPhaseSignalRetriever;
  /** Tier 2 dynamic behavioral profiles (telemetry-blended). Optional. */
  private readonly dynamicProfiles?: DynamicBehavioralProfileStore;
  /** Per-decision snapshot memo; null outside a resolve/resolveRanked call. */
  private snapshotMemo: Map<string, ProviderIntelligenceSnapshot> | null = null;

  /** Optional TierRouter for delegation escalation compatibility */
  private tierRouter?: TierRouterRef;

  constructor(
    private readonly providerManager: ProviderManagerRef,
    preset: RoutingPreset = "balanced",
    options: {
      modelIntelligence?: ModelIntelligenceLookup;
      trajectoryPhaseSignalRetriever?: TrajectoryPhaseSignalRetriever;
      dynamicProfiles?: DynamicBehavioralProfileStore;
      /** ROUTING_PHASE_SWITCHING — audited 2026-08-30 as a dead flag; now wired. */
      phaseSwitching?: boolean;
      /** Runtime health: providers in cooldown are dropped from the candidate pool. */
      providerHealth?: ProviderHealthRef;
    } = {},
  ) {
    this.weights = ROUTING_PRESETS[preset];
    this.presetName = preset;
    this.modelIntelligence = options.modelIntelligence;
    this.trajectoryPhaseSignalRetriever = options.trajectoryPhaseSignalRetriever;
    this.dynamicProfiles = options.dynamicProfiles;
    this.phaseSwitching = options.phaseSwitching ?? true;
    this.providerHealth = options.providerHealth;
  }

  private readonly phaseSwitching: boolean;
  private readonly providerHealth?: ProviderHealthRef;
  private readonly freeSeats = new FreeSeatsFirst("provider-router");

  /**
   * Attach a TierRouter instance for delegation-aware tier resolution.
   * Non-breaking: DelegationManager still uses TierRouter directly.
   */
  setTierRouter(router: TierRouterRef): void {
    this.tierRouter = router;
  }

  /**
   * Resolve provider for a delegation tier (delegates to TierRouter if available).
   * Returns null when no TierRouter is wired, allowing callers to fall back.
   */
  resolveForTier(tier: string): { name: string; model: string } | null {
    return this.tierRouter?.resolveProviderConfig(tier) ?? null;
  }

  /**
   * Get the next-higher escalation tier (delegates to TierRouter).
   * Returns null when no TierRouter is wired or tier is at the top of the chain.
   */
  getEscalationTier(tier: string): string | null {
    return this.tierRouter?.getEscalationTier(tier) ?? null;
  }

  /**
   * Get the effective tier for a delegation type, considering overrides.
   * Returns the defaultTier when no TierRouter is wired.
   */
  getTypeEffectiveTier(type: string, defaultTier: string): string {
    return this.tierRouter?.getTypeEffectiveTier(type, defaultTier) ?? defaultTier;
  }

  /**
   * Select the best provider for a task.
   * If `phase` is "reflecting", diversity weight is boosted to prefer
   * a different provider than the last executing one.
   */
  resolve(
    task: TaskClassification,
    phase?: string,
    options: {
      identityKey?: string;
      allowedProviderNames?: readonly string[];
      taskDescription?: string;
      projectWorldFingerprint?: string;
    } = {},
  ): RoutingDecision {
    const { pool: available, note: healthNote } = this.getAvailableProviders(options);
    const withHealthNote = (reason: string): string => (healthNote ? `${reason}; ${healthNote}` : reason);

    // Zero overhead: single provider → return immediately
    if (available.length <= 1) {
      const name = available[0]?.name ?? "unknown";
      const decision: RoutingDecision = {
        provider: name,
        reason: withHealthNote("only available provider"),
        task,
        timestamp: Date.now(),
        identityKey: options.identityKey,
      };
      this.recordDecision(decision);
      return decision;
    }

    const trajectorySignals = this.getTrajectorySignalsForTask(
      phase,
      options.taskDescription,
      options.projectWorldFingerprint,
    );

    // Phase-aware weight adjustment (ROUTING_PHASE_SWITCHING)
    let weights = this.weights;
    if (this.phaseSwitching && phase === "reflecting") {
      weights = {
        ...weights,
        diversityWeight: Math.min(weights.diversityWeight + 0.4, 1.0),
      };
    }

    let bestProvider = available[0]!.name;
    let bestEntry = available[0]!;
    let bestScore = -Infinity;
    let bestReason = "";

    this.snapshotMemo = new Map();
    try {
      for (const entry of available) {
        const score = this.scoreProvider(
          entry,
          task,
          weights,
          available,
          phase,
          options.identityKey,
          trajectorySignals,
        );
        if (score > bestScore) {
          bestScore = score;
          bestProvider = entry.name;
          bestEntry = entry;
          bestReason = this.buildReason(
            entry,
            task,
            weights,
            phase,
            options.identityKey,
            trajectorySignals,
          );
        }
      }
    } finally {
      this.snapshotMemo = null;
    }

    const decision: RoutingDecision = {
      provider: bestProvider,
      reason: withHealthNote(bestReason),
      task,
      timestamp: Date.now(),
      identityKey: options.identityKey,
      catalogSignal: this.toRoutingCatalogSignal(bestEntry),
      replaySignal: this.toRoutingReplaySignal(bestProvider, phase, trajectorySignals),
    };

    this.recordDecision(decision);
    // Bound this per-identity map like the sibling decision/trace/outcome buffers
    // (MAX_DECISIONS): delete-then-set re-inserts at the tail for LRU recency, then evict
    // the oldest entry once over the cap, so a long-lived daemon serving many distinct
    // conversations never grows it without bound.
    const identityScope = options.identityKey ?? "";
    this.lastExecutingProvider.delete(identityScope);
    this.lastExecutingProvider.set(identityScope, bestProvider);
    if (this.lastExecutingProvider.size > MAX_DECISIONS) {
      const oldest = this.lastExecutingProvider.keys().next().value;
      if (oldest !== undefined) this.lastExecutingProvider.delete(oldest);
    }
    return decision;
  }

  /**
   * Return all available providers ranked by task fitness (descending score).
   * Unlike resolve(), this does not record a decision or update last-executing state.
   * Used by the orchestrator to build a fallback chain ordered by suitability.
   */
  resolveRanked(
    task: TaskClassification,
    phase?: string,
    options: {
      identityKey?: string;
      allowedProviderNames?: readonly string[];
      taskDescription?: string;
      projectWorldFingerprint?: string;
    } = {},
  ): string[] {
    const { pool: available, held } = this.getAvailableProviders(options);
    if (available.length + held.length <= 1) {
      return [...available, ...held].map((p) => p.name);
    }

    const trajectorySignals = this.getTrajectorySignalsForTask(
      phase,
      options.taskDescription,
      options.projectWorldFingerprint,
    );

    let weights = this.weights;
    if (phase === "reflecting") {
      weights = {
        ...weights,
        diversityWeight: Math.min(weights.diversityWeight + 0.4, 1.0),
      };
    }

    // Ranked within each group: held paid seats end the chain, as its backup.
    const rank = (group: readonly AvailableProvider[]): string[] => group
      .map((entry) => ({ name: entry.name, score: this.scoreProvider(entry, task, weights, group, phase, options.identityKey, trajectorySignals) }))
      .sort((a, b) => b.score - a.score).map((s) => s.name);
    this.snapshotMemo = new Map();
    try {
      return [...rank(available), ...rank(held)];
    } finally {
      this.snapshotMemo = null;
    }
  }

  /**
   * Resolve a provider and enrich the decision with catalog assignment metadata.
   * This does not change selection behavior; it only exposes the catalog state
   * that informed the choice.
   */
  resolveWithCatalog(
    task: TaskClassification,
    phase?: string,
    options: {
      identityKey?: string;
      allowedProviderNames?: readonly string[];
      taskDescription?: string;
      projectWorldFingerprint?: string;
    } = {},
  ): ProviderRoutingDecision {
    const decision = this.resolve(task, phase, options);
    const catalog = this.providerManager.getCatalogSnapshot?.(options.identityKey);
    const provider = catalog?.providers.find(
      (entry) => entry.name.trim().toLowerCase() === decision.provider.trim().toLowerCase(),
    );

    // On a catalog miss, fall through to the provider's real default model id
    // instead of leaking the provider NAME as the model (which breaks routing/scoring).
    const fallbackDefaultModel = this.providerManager
      .listAvailable()
      .find((entry) => entry.name.trim().toLowerCase() === decision.provider.trim().toLowerCase())
      ?.defaultModel;

    return {
      provider: decision.provider,
      model: provider?.model ?? provider?.defaultModel ?? fallbackDefaultModel ?? decision.provider,
      reason: decision.reason,
      timestamp: decision.timestamp,
      assignmentVersion: catalog?.assignmentVersion ?? 0,
      catalog: {
        stale: provider?.catalogStale ?? catalog?.stale ?? false,
        degraded: catalog?.degraded ?? false,
        freshnessScore: provider?.catalogFreshnessScore ?? catalog?.health.freshnessScore ?? PHASE_SCORE_NEUTRAL,
        alignmentScore: provider?.officialAlignmentScore ?? catalog?.health.alignmentScore ?? PHASE_SCORE_NEUTRAL,
        updatedAt: provider?.catalogUpdatedAt ?? catalog?.health.updatedAt,
      },
    };
  }

  /**
   * Record a routing decision. Public so a caller that selects a provider
   * WITHOUT scoring it here (an explicit hard pin, or falling back to its
   * current worker when the routed pick cannot run) still leaves the
   * selection in the history `/routing info` and the dashboard read.
   */
  recordDecision(decision: RoutingDecision): void {
    this.decisions.push(decision);
    if (this.decisions.length > MAX_DECISIONS) {
      this.decisions.shift();
    }
  }

  /**
   * Return the last N routing decisions for diagnostics.
   */
  getRecentDecisions(n: number, identityKey?: string): RoutingDecision[] {
    const relevant = identityKey
      ? this.decisions.filter((decision) => decision.identityKey === identityKey)
      : this.decisions;
    return relevant.slice(-n);
  }

  /**
   * Record actual runtime provider execution, not just routing intent.
   */
  recordExecutionTrace(trace: ExecutionTrace): void {
    this.executionTraces.push(trace);
    if (this.executionTraces.length > MAX_DECISIONS) {
      this.executionTraces.splice(0, this.executionTraces.length - MAX_DECISIONS);
    }
  }

  /**
   * Return the last N runtime execution traces for diagnostics.
   */
  getRecentExecutionTraces(n: number, identityKey?: string): ExecutionTrace[] {
    const relevant = identityKey
      ? this.executionTraces.filter((trace) => trace.identityKey === identityKey)
      : this.executionTraces;
    return relevant.slice(-n);
  }

  recordPhaseOutcome(outcome: PhaseOutcome): void {
    this.phaseOutcomes.push(outcome);
    if (this.phaseOutcomes.length > MAX_DECISIONS) {
      this.phaseOutcomes.splice(0, this.phaseOutcomes.length - MAX_DECISIONS);
    }
    // Tier 2: fold the outcome into the dynamic per-model behavioral profiles.
    this.dynamicProfiles?.ingest(outcome);
  }

  getRecentPhaseOutcomes(n: number, identityKey?: string): PhaseOutcome[] {
    const relevant = identityKey
      ? this.phaseOutcomes.filter((outcome) => outcome.identityKey === identityKey)
      : this.phaseOutcomes;
    return relevant.slice(-n);
  }

  getPhaseScoreboard(n: number, identityKey?: string): PhaseScore[] {
    return this.computePhaseScores(identityKey).slice(0, n);
  }

  /**
   * Tier 2: rank models for a workload from the dynamic (telemetry-blended)
   * profiles, best first. `liveModels` (provider → supported model ids) prunes
   * de-supported models. Returns [] when no dynamic store is wired.
   */
  getDynamicModelRankings(
    workload: WorkloadType,
    liveModels?: ReadonlyMap<string, ReadonlySet<string>>,
  ): ModelWorkloadRanking[] {
    return this.dynamicProfiles?.rankModelsForWorkload(workload, liveModels) ?? [];
  }

  /** Tier 2: per-key blended profile snapshots for the dashboard. */
  getDynamicProfileSnapshots(): DynamicProfileSnapshot[] {
    return this.dynamicProfiles?.getAllSnapshots() ?? [];
  }

  /**
   * Change the routing preset at runtime.
   */
  setPreset(preset: RoutingPreset): void {
    this.weights = ROUTING_PRESETS[preset];
    this.presetName = preset;
  }

  /**
   * Get the current preset name (for diagnostics / /routing command).
   */
  getPreset(): string {
    return this.presetName;
  }

  /**
   * Get the current preset weights (for testing / diagnostics).
   */
  getWeights(): RoutingWeights {
    return this.weights;
  }

  /* ---------------------------------------------------------------- */
  /*  Internals                                                       */
  /* ---------------------------------------------------------------- */

  private scoreProvider(
    entry: AvailableProvider,
    task: TaskClassification,
    weights: RoutingWeights,
    available: readonly AvailableProvider[],
    phase?: string,
    identityKey?: string,
    trajectorySignals?: ReadonlyMap<string, TrajectoryPhaseSignal>,
  ): number {
    const cost = this.costScore(entry, available);
    const capability = this.capabilityScore(entry, task);
    const speed = this.speedScore(entry);
    const diversity = this.diversityScore(entry.name, identityKey);
    const adaptiveBias = this.phaseReliabilityBias(entry.name, phase, identityKey);
    const replayBias = this.trajectoryPhaseBias(
      entry.name,
      phase,
      trajectorySignals,
    );
    const catalogFreshnessBias = this.catalogFreshnessBias(entry, task, phase);
    const officialAlignmentBias = this.officialAlignmentBias(entry, task, phase);

    return (
      weights.costWeight * cost +
      weights.capabilityWeight * capability +
      weights.speedWeight * speed +
      weights.diversityWeight * diversity +
      adaptiveBias +
      replayBias +
      catalogFreshnessBias +
      officialAlignmentBias
    );
  }

  private getAvailableProviders(options: {
    identityKey?: string;
    allowedProviderNames?: readonly string[];
  }): { pool: AvailableProvider[]; held: AvailableProvider[]; note: string | null } {
    const allowedNames = options.allowedProviderNames
      ? new Set(options.allowedProviderNames.map((name) => name.trim().toLowerCase()).filter(Boolean))
      : null;

    const base =
      this.providerManager.listExecutionCandidates?.(options.identityKey)?.map((entry) => ({
        ...entry,
        capabilities: entry.capabilities ?? this.providerManager.getProviderCapabilities?.(entry.name, entry.defaultModel) ?? null,
      }))
      ?? this.getDefaultAvailableProviders();

    const scoped = allowedNames
      ? base.filter((entry) => allowedNames.has(entry.name.trim().toLowerCase()))
      : base;
    const pool = scoped.length > 0 ? scoped : base;

    // Health gate (audited 2026-09-02): a provider in cooldown must not win the
    // route — the chain would skip it and a sibling's work would be credited to
    // it. When EVERY candidate is cooling the pool is kept whole rather than
    // routing to nobody, and the decision says so; the chain then measures and
    // reports the outage itself. Then free seats first (free-seats-first.ts).
    const live = this.providerHealth ? pool.filter((entry) => this.providerHealth!.isAvailable(entry.name)) : pool;
    if (live.length === 0) {
      return { pool, held: [], note: "every candidate is cooling — health gate not applied, the provider chain will report the outage" };
    }
    const { chosen, held, note } = this.freeSeats.split(pool, live, (entry) => ({ name: entry.name, model: entry.defaultModel }));
    return { pool: chosen, held, note };
  }

  private getDefaultAvailableProviders(): AvailableProvider[] {
    if (this.providerManager.describeAvailable) {
      return this.providerManager.describeAvailable();
    }
    return this.providerManager.listAvailable().map((entry) => ({
      ...entry,
      capabilities: this.providerManager.getProviderCapabilities?.(entry.name, entry.defaultModel) ?? null,
    }));
  }

  private getSnapshot(entry: AvailableProvider): ProviderIntelligenceSnapshot {
    // Per-decision memo: when active, cache even null/empty snapshots (via `has`)
    // so unknown providers aren't recomputed N times. When inactive (memo null),
    // `?.has` is falsy and `?.set` is a no-op — i.e. construct-and-return.
    const key = `${entry.name}:${entry.defaultModel}`;
    if (this.snapshotMemo?.has(key)) {
      return this.snapshotMemo.get(key)!;
    }
    const snapshot = getProviderIntelligenceSnapshot(
      entry.name,
      entry.defaultModel,
      this.modelIntelligence,
      entry.capabilities ?? this.providerManager.getProviderCapabilities?.(entry.name, entry.defaultModel),
      entry.label,
      // Tier 2: the telemetry-blended profile drives workload scoring when
      // evidence exists; falls back to the static baseline inside the snapshot.
      this.dynamicProfiles?.getBlendedProfile(entry.name, entry.defaultModel),
    );
    this.snapshotMemo?.set(key, snapshot);
    return snapshot;
  }

  private normalizeContextWindow(tokens: number): number {
    return Math.min(Math.log10(Math.max(tokens, 4_000)) / Math.log10(1_000_000), 1.0);
  }

  private getWorkload(taskType: TaskType): ProviderWorkload {
    return TASK_TYPE_TO_WORKLOAD[taskType];
  }

  private getFeatureFit(entry: AvailableProvider, task: TaskClassification): number {
    const snapshot = this.getSnapshot(entry);
    if (!snapshot) {
      return 0.3;
    }

    const features = new Set(snapshot.featureTags.map((tag) => tag.toLowerCase()));
    const search = features.has("search") || features.has("grounding") || features.has("web-search") ? 1 : 0;
    const coding = features.has("coding") || features.has("implementation") || features.has("agentic-coding") || features.has("code-execution") ? 1 : 0;
    const reviewer = features.has("reviewer") || features.has("prompt-caching") || features.has("context-caching") ? 1 : 0;
    const speed = features.has("fast-inference") || features.has("latency-sensitive") ? 1 : 0.5;
    const cheapness = this.costScore(entry, [entry]);

    switch (task.type) {
      case "planning":
        return (Number(snapshot.capabilities.supportsThinking) + search + reviewer) / 3;
      case "code-generation":
      case "refactoring":
        return (Number(snapshot.capabilities.supportsToolCalling) + coding + speed) / 3;
      case "code-review":
        return (Number(snapshot.capabilities.supportsThinking) + reviewer + Number(snapshot.capabilities.supportsToolCalling)) / 3;
      case "analysis":
        return (search + Number(snapshot.capabilities.supportsVision) + Number(snapshot.capabilities.supportsThinking)) / 3;
      case "debugging":
      case "destructive-operation":
        return (Number(snapshot.capabilities.supportsThinking) + Number(snapshot.capabilities.supportsToolCalling) + coding) / 3;
      case "simple-question":
        return (speed + cheapness + Number(snapshot.capabilities.supportsStreaming)) / 3;
      default:
        return 0.5;
    }
  }

  /** Inverse cost: cheaper → higher score (0..1). Uses live model pricing when available. */
  private costScore(entry: AvailableProvider, available: readonly AvailableProvider[]): number {
    const priced = available
      .map((provider) => this.getSnapshot(provider)?.economics)
      .map((economics) =>
        economics && (economics.inputPricePerMillion !== undefined || economics.outputPricePerMillion !== undefined)
          ? (economics.inputPricePerMillion ?? 0) + (economics.outputPricePerMillion ?? 0)
          : undefined,
      )
      .filter((price): price is number => price !== undefined);

    const snapshot = this.getSnapshot(entry);
    const totalPrice =
      snapshot && (snapshot.economics.inputPricePerMillion !== undefined || snapshot.economics.outputPricePerMillion !== undefined)
        ? (snapshot.economics.inputPricePerMillion ?? 0) + (snapshot.economics.outputPricePerMillion ?? 0)
        : undefined;

    if (totalPrice !== undefined && priced.length >= 2) {
      const min = Math.min(...priced);
      const max = Math.max(...priced);
      if (min === max) {
        return 1;
      }
      return Math.max(0, 1 - (totalPrice - min) / (max - min));
    }

    const features = new Set(snapshot.featureTags.map((tag) => tag.toLowerCase()));
    if (features.has("local-inference") || features.has("privacy") || features.has("offline")) {
      return 1;
    }
    if (features.has("cost-efficient") || features.has("cost-aware")) {
      return 0.8;
    }
    return 0.5;
  }

  /** Capability: workload fit + context window + task-specific feature fit. */
  private capabilityScore(
    entry: AvailableProvider,
    task: TaskClassification,
  ): number {
    const snapshot = this.getSnapshot(entry);
    if (!snapshot) return 0.3;

    const workload = this.getWorkload(task.type);
    const workloadScore = snapshot.workloadScores[workload] ?? 0.4;
    const contextScore = this.normalizeContextWindow(snapshot.contextWindow);
    const featureFit = this.getFeatureFit(entry, task);

    return workloadScore * 0.6 + contextScore * 0.25 + featureFit * 0.15;
  }

  /** Inverse speed tier: faster → higher score (0..1). */
  private speedScore(entry: AvailableProvider): number {
    const snapshot = this.getSnapshot(entry);
    if (snapshot.featureTags.some((tag) => tag === "fast-inference" || tag === "latency-sensitive")) {
      return 1;
    }
    if (snapshot.featureTags.includes("local-inference")) {
      return 0.35;
    }
    return 0.5;
  }

  /**
   * Diversity: bonus for using a different provider than the last one.
   * Scoped by identityKey so one tenant's last provider never biases another's.
   */
  private diversityScore(name: string, identityKey?: string): number {
    const last = this.lastExecutingProvider.get(identityKey ?? "");
    if (!last) return 0.5;
    return name === last ? 0.0 : 1.0;
  }

  private buildReason(
    entry: AvailableProvider,
    task: TaskClassification,
    weights: RoutingWeights,
    phase?: string,
    identityKey?: string,
    trajectorySignals?: ReadonlyMap<string, TrajectoryPhaseSignal>,
  ): string {
    const snapshot = this.getSnapshot(entry);
    const parts: string[] = [];
    if (weights.costWeight > 0.3) parts.push("cost-effective");
    if (weights.capabilityWeight > 0.3) parts.push("high-capability");
    if (weights.speedWeight > 0.15) parts.push("fast");
    if (weights.diversityWeight > 0.2) parts.push("diverse");
    const qualifier = parts.length > 0 ? parts.join("+") : "balanced";
    if (!snapshot) {
      return `${qualifier} choice for ${task.type} (${task.complexity})`;
    }

    const workload = this.getWorkload(task.type);
    const topFeatures = snapshot.featureTags.slice(0, 2).join(", ");
    const phaseScore = this.getProviderPhaseScore(entry.name, phase, identityKey);
    const replaySignal = this.getProviderTrajectorySignal(
      entry.name,
      phase,
      trajectorySignals,
    );
    const phaseNote = phaseScore
      ? `; phase score ${phaseScore.score.toFixed(2)} from ${phaseScore.sampleSize} runtime outcomes (verifier ${phaseScore.verifierCleanRate.toFixed(2)}, rollback ${phaseScore.rollbackRate.toFixed(2)})`
      : "";
    const replayNote = replaySignal
      ? `; replay score ${replaySignal.score.toFixed(2)} from ${replaySignal.sampleSize} persisted trajectories${replaySignal.sameWorldMatches > 0 ? ` (${replaySignal.sameWorldMatches} same-world)` : ""}${replaySignal.verdictSampleSize > 0 ? `, verdict ${replaySignal.verdictScore.toFixed(2)}` : ""}`
      : "";
    return `${qualifier} choice for ${task.type} (${task.complexity}); ${workload} fit ${snapshot.workloadScores[workload].toFixed(2)}${topFeatures ? ` via ${topFeatures}` : ""}${phaseNote}${replayNote}`;
  }

  private phaseReliabilityBias(
    providerName: string,
    phase: string | undefined,
    identityKey?: string,
  ): number {
    const score = this.getProviderPhaseScore(providerName, phase, identityKey);
    if (!score) {
      return 0;
    }
    return (score.score - PHASE_SCORE_NEUTRAL) * PHASE_SCORE_BIAS_WEIGHT;
  }

  private getCatalogSensitivity(task: TaskClassification, phase: string | undefined): number {
    const normalizedPhase = normalizeExecutionPhase(phase);
    const phaseBoost = normalizedPhase && (
      normalizedPhase === "planning"
      || normalizedPhase === "clarification-review"
      || normalizedPhase === "completion-review"
      || normalizedPhase === "visibility-review"
      || normalizedPhase === "consensus-review"
      || normalizedPhase === "synthesis"
    )
      ? 1
      : 0;

    switch (task.type) {
      case "planning":
      case "analysis":
      case "code-review":
      case "debugging":
      case "destructive-operation":
        return Math.max(0.9, phaseBoost);
      case "code-generation":
      case "refactoring":
        return Math.max(0.75, phaseBoost);
      case "simple-question":
        return Math.max(0.4, phaseBoost);
      default:
        return Math.max(0.6, phaseBoost);
    }
  }

  private catalogFreshnessBias(
    entry: AvailableProvider,
    task: TaskClassification,
    phase: string | undefined,
  ): number {
    if (entry.catalogFreshnessScore === undefined) {
      return 0;
    }
    const sensitivity = this.getCatalogSensitivity(task, phase);
    return (entry.catalogFreshnessScore - PHASE_SCORE_NEUTRAL) * CATALOG_FRESHNESS_WEIGHT * sensitivity;
  }

  private officialAlignmentBias(
    entry: AvailableProvider,
    task: TaskClassification,
    phase: string | undefined,
  ): number {
    if (entry.officialAlignmentScore === undefined) {
      return 0;
    }
    const sensitivity = this.getCatalogSensitivity(task, phase);
    return (entry.officialAlignmentScore - PHASE_SCORE_NEUTRAL) * OFFICIAL_ALIGNMENT_WEIGHT * sensitivity;
  }

  /**
   * Look up a provider's phase reliability score. Intentionally role-agnostic:
   * computePhaseScores aggregates by provider+phase only, so there is exactly one row
   * per provider+phase and a provider's reviewer history can no longer leak into its
   * executor bias via a stale best-role row.
   */
  private getProviderPhaseScore(
    providerName: string,
    phase: string | undefined,
    identityKey?: string,
  ): PhaseScore | null {
    const normalizedPhase = normalizeExecutionPhase(phase);
    if (!normalizedPhase) {
      return null;
    }

    const scoped = this.computePhaseScores(identityKey).find(
      (entry) => entry.provider === providerName && entry.phase === normalizedPhase,
    );
    if (scoped && scoped.sampleSize >= 2) {
      return scoped;
    }

    return this.computePhaseScores(undefined).find(
      (entry) => entry.provider === providerName && entry.phase === normalizedPhase,
    ) ?? scoped ?? null;
  }

  private trajectoryPhaseBias(
    providerName: string,
    phase: string | undefined,
    trajectorySignals?: ReadonlyMap<string, TrajectoryPhaseSignal>,
  ): number {
    const signal = this.getProviderTrajectorySignal(
      providerName,
      phase,
      trajectorySignals,
    );
    if (!signal) {
      return 0;
    }
    return (signal.score - PHASE_SCORE_NEUTRAL) * TRAJECTORY_SIGNAL_BIAS_WEIGHT;
  }

  private getProviderTrajectorySignal(
    providerName: string,
    phase: string | undefined,
    trajectorySignals?: ReadonlyMap<string, TrajectoryPhaseSignal>,
  ): TrajectoryPhaseSignal | null {
    const normalizedPhase = normalizeExecutionPhase(phase);
    if (!normalizedPhase || !trajectorySignals) {
      return null;
    }

    return trajectorySignals.get(`${normalizedPhase}:${providerName.trim().toLowerCase()}`) ?? null;
  }

  private toRoutingReplaySignal(
    providerName: string,
    phase: string | undefined,
    trajectorySignals?: ReadonlyMap<string, TrajectoryPhaseSignal>,
  ): RoutingDecision["replaySignal"] | undefined {
    const normalizedPhase = normalizeExecutionPhase(phase);
    if (!normalizedPhase) {
      return undefined;
    }
    const signal = this.getProviderTrajectorySignal(providerName, normalizedPhase, trajectorySignals);
    if (!signal) {
      return undefined;
    }
    return {
      phase: normalizedPhase,
      score: signal.score,
      sampleSize: signal.sampleSize,
      sameWorldMatches: signal.sameWorldMatches,
      verdictSampleSize: signal.verdictSampleSize,
      verdictScore: signal.verdictScore,
      latestTimestamp: signal.latestTimestamp,
    };
  }

  private toRoutingCatalogSignal(entry: AvailableProvider): RoutingDecision["catalogSignal"] | undefined {
    if (entry.catalogFreshnessScore === undefined && entry.officialAlignmentScore === undefined) {
      return undefined;
    }
    return {
      freshnessScore: entry.catalogFreshnessScore ?? PHASE_SCORE_NEUTRAL,
      alignmentScore: entry.officialAlignmentScore ?? PHASE_SCORE_NEUTRAL,
      stale: entry.catalogStale ?? false,
      updatedAt: entry.catalogUpdatedAt,
    };
  }

  private getTrajectorySignalsForTask(
    phase: string | undefined,
    taskDescription?: string,
    projectWorldFingerprint?: string,
  ): ReadonlyMap<string, TrajectoryPhaseSignal> | undefined {
    const normalizedPhase = normalizeExecutionPhase(phase);
    const normalizedTask = taskDescription?.trim();
    if (!this.trajectoryPhaseSignalRetriever || !normalizedPhase || !normalizedTask) {
      return undefined;
    }

    const signals = this.trajectoryPhaseSignalRetriever.getSignalsForTask({
      taskDescription: normalizedTask,
      phase: normalizedPhase,
      projectWorldFingerprint,
    });
    return new Map(
      signals.map((signal) => [`${signal.phase}:${signal.provider.trim().toLowerCase()}`, signal]),
    );
  }

  private computePhaseScores(identityKey?: string): PhaseScore[] {
    const relevant = identityKey
      ? this.phaseOutcomes.filter((outcome) => outcome.identityKey === identityKey)
      : this.phaseOutcomes;

    const grouped = new Map<string, {
      provider: string;
      role: PhaseScore["role"];
      phase: PhaseScore["phase"];
      sampleSize: number;
      weightedTotal: number;
      approvedCount: number;
      continuedCount: number;
      replannedCount: number;
      blockedCount: number;
      failedCount: number;
      verifierApprovedCount: number;
      verifierContinueCount: number;
      verifierReplanCount: number;
      verifierSampleSize: number;
      verdictSampleSize: number;
      verdictWeightedTotal: number;
      rollbackEvents: number;
      totalRetryCount: number;
      totalTokenCost: number;
      failureFingerprints: Map<string, number>;
      worldFingerprints: Map<string, number>;
      latestTimestamp: number;
      latestReason: string;
    }>();

    for (const outcome of relevant) {
      // Role-AGNOSTIC aggregation (deliberate): outcomes are grouped by
      // provider+phase only, blending a provider's history across every role
      // it played in that phase. This keeps the grouping consistent with the
      // role-agnostic query in getProviderPhaseScore — otherwise a provider's
      // reviewer history could leak into its executor routing bias. The `role`
      // field below is the latest outcome's role, retained purely as a
      // human-readable scoreboard hint (it is NOT a routing filter).
      const key = `${outcome.provider}:${outcome.phase}`;
      const current = grouped.get(key) ?? {
        provider: outcome.provider,
        role: outcome.role,
        phase: outcome.phase,
        sampleSize: 0,
        weightedTotal: 0,
        approvedCount: 0,
        continuedCount: 0,
        replannedCount: 0,
        blockedCount: 0,
        failedCount: 0,
        verifierApprovedCount: 0,
        verifierContinueCount: 0,
        verifierReplanCount: 0,
        verifierSampleSize: 0,
        verdictSampleSize: 0,
        verdictWeightedTotal: 0,
        rollbackEvents: 0,
        totalRetryCount: 0,
        totalTokenCost: 0,
        failureFingerprints: new Map<string, number>(),
        worldFingerprints: new Map<string, number>(),
        latestTimestamp: 0,
        latestReason: "",
      };
      current.sampleSize += 1;
      current.weightedTotal += outcome.telemetry?.phaseVerdictScore ?? scorePhaseOutcome(outcome.status);
      if (outcome.status === "approved") current.approvedCount += 1;
      if (outcome.status === "continued") current.continuedCount += 1;
      if (outcome.status === "replanned") current.replannedCount += 1;
      if (outcome.status === "blocked") current.blockedCount += 1;
      if (outcome.status === "failed") current.failedCount += 1;
      if (outcome.telemetry?.verifierDecision === "approve") current.verifierApprovedCount += 1;
      if (outcome.telemetry?.verifierDecision === "continue") current.verifierContinueCount += 1;
      if (outcome.telemetry?.verifierDecision === "replan") current.verifierReplanCount += 1;
      if (outcome.telemetry?.verifierDecision) current.verifierSampleSize += 1;
      if (typeof outcome.telemetry?.phaseVerdictScore === "number") {
        current.verdictSampleSize += 1;
        current.verdictWeightedTotal += clampScore(outcome.telemetry.phaseVerdictScore);
      }
      if (outcome.telemetry?.rollbackDepth && outcome.telemetry.rollbackDepth > 0) current.rollbackEvents += 1;
      current.totalRetryCount += Math.max(0, outcome.telemetry?.retryCount ?? 0);
      current.totalTokenCost += Math.max(0, outcome.telemetry?.inputTokens ?? 0) + Math.max(0, outcome.telemetry?.outputTokens ?? 0);
      if (outcome.telemetry?.failureFingerprint) {
        const fingerprint = outcome.telemetry.failureFingerprint.trim();
        if (fingerprint) {
          current.failureFingerprints.set(fingerprint, (current.failureFingerprints.get(fingerprint) ?? 0) + 1);
        }
      }
      if (outcome.telemetry?.projectWorldFingerprint) {
        const fingerprint = outcome.telemetry.projectWorldFingerprint.trim();
        if (fingerprint) {
          current.worldFingerprints.set(fingerprint, (current.worldFingerprints.get(fingerprint) ?? 0) + 1);
        }
      }
      if (outcome.timestamp >= current.latestTimestamp) {
        current.latestTimestamp = outcome.timestamp;
        current.latestReason = outcome.reason;
        // Representative role = latest outcome's role (scoreboard hint only).
        current.role = outcome.role;
      }
      grouped.set(key, current);
    }

    const scored = [...grouped.values()].map((entry) => {
      const verifierCleanRate =
        entry.verifierSampleSize > 0
          ? (
              entry.verifierApprovedCount +
              entry.verifierContinueCount * 0.45 +
              entry.verifierReplanCount * 0.1
            ) / entry.verifierSampleSize
          : PHASE_SCORE_NEUTRAL;
      const verdictScore = entry.verdictSampleSize > 0
        ? entry.verdictWeightedTotal / entry.verdictSampleSize
        : PHASE_SCORE_NEUTRAL;
      const rollbackRate = entry.sampleSize > 0 ? entry.rollbackEvents / entry.sampleSize : 0;
      const avgRetryCount = entry.sampleSize > 0 ? entry.totalRetryCount / entry.sampleSize : 0;
      const avgTokenCost = entry.sampleSize > 0 ? entry.totalTokenCost / entry.sampleSize : 0;
      const repeatedFailureCount = [...entry.failureFingerprints.values()].filter((count) => count > 1).length;
      const repeatedWorldContextCount = [...entry.worldFingerprints.values()].filter((count) => count > 1).length;
      const outcomeScore = (
        entry.weightedTotal + PHASE_SCORE_PRIOR_WEIGHT * PHASE_SCORE_NEUTRAL
      ) / (entry.sampleSize + PHASE_SCORE_PRIOR_WEIGHT);

      return {
        provider: entry.provider,
        role: entry.role,
        phase: entry.phase,
        sampleSize: entry.sampleSize,
        outcomeScore,
        approvedCount: entry.approvedCount,
        continuedCount: entry.continuedCount,
        replannedCount: entry.replannedCount,
        blockedCount: entry.blockedCount,
        failedCount: entry.failedCount,
        verifierSampleSize: entry.verifierSampleSize,
        verifierCleanRate,
        verdictSampleSize: entry.verdictSampleSize,
        verdictScore,
        rollbackRate,
        avgRetryCount,
        avgTokenCost,
        repeatedFailureCount,
        repeatedWorldContextCount,
        latestTimestamp: entry.latestTimestamp,
        latestReason: entry.latestReason,
        identityKey,
      };
    });

    return scored
      .map((entry) => ({
        provider: entry.provider,
        role: entry.role,
        phase: entry.phase,
        sampleSize: entry.sampleSize,
        score: clampScore(
          entry.outcomeScore * (1 - PHASE_SCORE_VERDICT_WEIGHT - PHASE_SCORE_VERIFIER_WEIGHT - PHASE_SCORE_ROLLBACK_WEIGHT - PHASE_SCORE_RETRY_WEIGHT - PHASE_SCORE_COST_WEIGHT) +
          entry.verdictScore * PHASE_SCORE_VERDICT_WEIGHT +
          entry.verifierCleanRate * PHASE_SCORE_VERIFIER_WEIGHT +
          (1 - entry.rollbackRate) * PHASE_SCORE_ROLLBACK_WEIGHT +
          (1 - Math.min(entry.avgRetryCount / 4, 1)) * PHASE_SCORE_RETRY_WEIGHT +
          normalizePhaseCostEfficiency(scored, entry.phase, entry.avgTokenCost) * PHASE_SCORE_COST_WEIGHT -
          Math.min(entry.repeatedFailureCount / 3, 1) * PHASE_SCORE_REPEAT_FAILURE_WEIGHT -
          Math.min(entry.repeatedWorldContextCount / 3, 1) * PHASE_SCORE_WORLD_CONTEXT_WEIGHT,
        ),
        approvedCount: entry.approvedCount,
        continuedCount: entry.continuedCount,
        replannedCount: entry.replannedCount,
        blockedCount: entry.blockedCount,
        failedCount: entry.failedCount,
        verifierSampleSize: entry.verifierSampleSize,
        verifierCleanRate: entry.verifierCleanRate,
        verdictSampleSize: entry.verdictSampleSize,
        verdictScore: entry.verdictScore,
        rollbackRate: entry.rollbackRate,
        avgRetryCount: entry.avgRetryCount,
        avgTokenCost: entry.avgTokenCost,
        repeatedFailureCount: entry.repeatedFailureCount,
        repeatedWorldContextCount: entry.repeatedWorldContextCount,
        latestTimestamp: entry.latestTimestamp,
        latestReason: entry.latestReason,
        identityKey,
      }))
      .sort((left, right) => right.score - left.score || right.latestTimestamp - left.latestTimestamp);
  }
}

function scorePhaseOutcome(status: PhaseOutcome["status"]): number {
  switch (status) {
    case "approved":
      return 1;
    case "continued":
      return 0.65;
    case "replanned":
      return 0.25;
    case "blocked":
      return 0.1;
    case "failed":
    default:
      return 0;
  }
}

function normalizeExecutionPhase(phase: string | undefined): ExecutionPhase | null {
  switch (phase) {
    case "planning":
    case "executing":
    case "reflecting":
    case "replanning":
    case "synthesis":
    case "clarification-review":
    case "completion-review":
    case "visibility-review":
    case "consensus-review":
    case "shell-review":
      return phase;
    default:
      return null;
  }
}

function normalizePhaseCostEfficiency(
  scores: ReadonlyArray<{ phase: ExecutionPhase; avgTokenCost: number }>,
  phase: ExecutionPhase,
  avgTokenCost: number,
): number {
  const phaseCosts = scores
    .filter((entry) => entry.phase === phase)
    .map((entry) => entry.avgTokenCost)
    .filter((cost) => Number.isFinite(cost));
  if (phaseCosts.length < 2) {
    return PHASE_SCORE_NEUTRAL;
  }
  const min = Math.min(...phaseCosts);
  const max = Math.max(...phaseCosts);
  if (min === max) {
    return PHASE_SCORE_NEUTRAL;
  }
  return 1 - (avgTokenCost - min) / (max - min);
}

function clampScore(value: number): number {
  return Math.max(0, Math.min(1, value));
}

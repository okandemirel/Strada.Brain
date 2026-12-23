/**
 * The one helper every place that chooses a model goes through (design section
 * 7): it takes what today's code would run and returns the substitution, held
 * per conversation. Boot installs it only with selection on, so with none
 * installed every place behaves exactly as without it.
 */

import type { RoutingDecision, TaskClassification, TaskType } from "../../../agent-core/routing/routing-types.js";
import { getLoggerSafe } from "../../../utils/logger.js";
import type { WorkloadType } from "../provider-behavioral-profiles.js";
import type { IAIProvider } from "../provider.interface.js";
import type { ChainMember } from "../provider-registry.js";
import { ConversationHolds, conversationKey, seatModelKey, selectionRun } from "./conversation-hold.js";
import type { ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel } from "./model-chooser.js";
import { TrialCounter } from "./trial-policy.js";

/** What a place asks of its provider manager; one without `buildPickedProvider` is left alone. */
export interface PickedProviders {
  /** False: this manager runs the models it was built with (a delegated sub-agent's, whose tier is pinned). */
  readonly choosesModels?: boolean;
  getActiveInfo?(identityKey: string): { providerName?: string; model?: string; selectionMode?: string } | undefined;
  listAvailable?(): ReadonlyArray<{ readonly name: string; readonly defaultModel?: string }>;
  buildPickedProvider?(pick: ModelPick, baseline: SeatModel, order?: readonly string[]): IAIProvider | null;
}

export interface SubstitutionRequest {
  readonly kind: WorkloadType;
  readonly role?: ChoiceRole;
  /** What today's code would run; no model means the seat's configured one. */
  readonly seat: string;
  readonly model?: string;
  readonly identityKey?: string;
  /** False for a call of its own, which no conversation keeps (a review). */
  readonly held?: boolean;
  /** Lets the dashboard's routing view show the choice. */
  readonly task?: TaskClassification;
  readonly allows?: ChoiceRequest["allows"];
  readonly tier?: ChoiceRequest["tier"];
  readonly vision?: boolean;
  /** Low-risk work (a cheap delegation, an unflagged node): every fifth such pick of a kind is a trial. */
  readonly trial?: boolean;
  /** Chosen for a run that has not started, so the rule against switching inside a run does not apply. */
  readonly ownRun?: boolean;
}

export interface Substitution {
  readonly pick: ModelPick;
  readonly baseline: SeatModel;
  /** Chosen when the run was assigned: it runs the pick and then the baseline, nothing else. */
  readonly assigned?: boolean;
}

/** Assigned runs remembered until they start. */
const ASSIGNED_RUNS = 1000;

export class ModelSelector {
  private readonly holds: ConversationHolds<ModelPick>;
  private readonly trials = new TrialCounter();
  private readonly runs = new Map<string, Substitution>();
  /** seatModelKey of the models that failed an assigned run: it is a conversation of its own. */
  private readonly runFailures = new Map<string, Set<string>>();

  constructor(
    private readonly chooser: Pick<ModelChooser, "choose" | "trial" | "standing" | "stands">,
    private readonly record: (decision: RoutingDecision) => void,
    private readonly now: () => number,
  ) {
    this.holds = new ConversationHolds(now);
  }

  assign(run: string, substitution: Substitution): void {
    this.runs.delete(run);
    this.runFailures.delete(run);
    this.runs.set(run, { ...substitution, assigned: true });
    if (this.runs.size <= ASSIGNED_RUNS) return;
    const oldest = this.runs.keys().next().value!;
    this.runs.delete(oldest);
    this.runFailures.delete(oldest);
  }

  assignment(run: string): Substitution | undefined {
    return this.runs.get(run);
  }

  substitute(providers: PickedProviders, request: SubstitutionRequest): Substitution | undefined {
    if (!providers.buildPickedProvider) return undefined;
    if (!request.ownRun && (providers.choosesModels === false || selectionRun()?.delegated)) return undefined;
    const active = request.identityKey === undefined ? undefined : providers.getActiveInfo?.(request.identityKey);
    if (active?.selectionMode === "strada-hard-pin") return undefined;
    const model = request.model
      ?? providers.listAvailable?.().find((entry) => entry.name === request.seat)?.defaultModel;
    if (model === undefined) return undefined;

    const baseline = { seat: request.seat, model };
    const role = request.role ?? "worker";
    const key = request.held === false ? undefined : conversationKey();
    let decided = false;
    const decide = (failed?: ReadonlySet<string>): ModelPick | undefined => {
      decided = true;
      const { kind, allows, tier, vision } = request;
      const choice: ChoiceRequest = { kind, role, baseline, failed, allows, tier, vision };
      const due = request.trial === true && role === "worker" && this.trials.due(kind);
      return (due ? this.chooser.trial(choice) : undefined) ?? this.chooser.choose(choice);
    };
    const signature = active ? `${active.selectionMode ?? ""}:${active.providerName}:${active.model}` : "";
    const pick = key === undefined
      ? decide()
      : this.holds.choose(key, signature, seatModelKey(baseline.seat, baseline.model), decide, (held) => this.chooser.stands(held, baseline));
    if (decided) this.explain(request, baseline, pick, key !== undefined);
    return pick && { pick, baseline };
  }

  /** A model failed the running conversation. */
  memberFailed(seat: string, model: string): void {
    const run = this.assignedRun();
    if (run !== undefined) {
      // A node's or sub-agent's failure is its run's, not the chat's that started it.
      const failed = this.runFailures.get(run) ?? new Set<string>();
      this.runFailures.set(run, failed.add(seatModelKey(seat, model)));
      return;
    }
    const key = conversationKey();
    if (key !== undefined) this.holds.failed(key, seat, model);
  }

  failedHere(seat: string, model: string): boolean {
    const run = this.assignedRun();
    if (run !== undefined) return this.runFailures.get(run)?.has(seatModelKey(seat, model)) ?? false;
    const key = conversationKey();
    return key !== undefined && this.holds.failedHere(key, seat, model);
  }

  private assignedRun(): string | undefined {
    const run = selectionRun()?.taskRunId;
    return run !== undefined && this.runs.has(run) ? run : undefined;
  }

  private explain(request: SubstitutionRequest, baseline: SeatModel, pick: ModelPick | undefined, held: boolean): void {
    const runs: SeatModel = pick ?? baseline;
    const line = {
      kind: request.kind,
      seat: runs.seat,
      model: runs.model,
      baseline: `${baseline.seat}:${baseline.model}`,
      substituted: pick !== undefined,
      ...this.chooser.standing({ kind: request.kind, role: request.role ?? "worker" }, runs),
      held,
      why: pick?.why ?? "nothing is measured better, so today's choice stands",
    };
    getLoggerSafe().info("Model pick", line);
    if (pick) {
      this.record({
        provider: pick.seat,
        model: pick.model,
        // The model is in the reason too: the chat's routing view prints no model column.
        reason: `model selection: ${pick.seat}:${pick.model} instead of ${line.baseline}, ${pick.why}`,
        task: request.task ?? { type: TASK_TYPE_OF[request.kind], complexity: "moderate", criticality: "medium" },
        timestamp: this.now(),
        identityKey: request.identityKey || undefined,
        shared: request.identityKey ? undefined : true,
      });
    }
  }
}

/** For the routing view, where the asking place classified no task. */
const TASK_TYPE_OF: Record<SubstitutionRequest["kind"], TaskType> = {
  planning: "planning",
  implementation: "code-generation",
  review: "code-review",
  analysis: "analysis",
  coordination: "simple-question",
  debugging: "debugging",
};

let active: ModelSelector | undefined;

/** The returned function removes the selector unless another has replaced it. */
export function installModelSelector(selector: ModelSelector): () => void {
  active = selector;
  return () => {
    if (active === selector) active = undefined;
  };
}

/** A run never fails because a model could not be chosen: today's choice stands. */
export function substituteModel(providers: PickedProviders, request: SubstitutionRequest): Substitution | undefined {
  try {
    return active?.substitute(providers, request);
  } catch (error) {
    getLoggerSafe().warn("Model selection failed", { error: error instanceof Error ? error.message : String(error) });
    return undefined;
  }
}

/** The substitution and the provider that runs it; undefined when today's choice stands. */
export function pickedProvider(
  providers: PickedProviders,
  request: SubstitutionRequest,
  order?: readonly string[],
): (Substitution & { readonly provider: IAIProvider }) | undefined {
  const substitution = substituteModel(providers, request);
  const provider = substitution && providers.buildPickedProvider?.(substitution.pick, substitution.baseline, order);
  return substitution && provider ? { ...substitution, provider } : undefined;
}

/** A chosen model first, then what today's code would have run, then today's other seats. */
export function pickedMembers(pick: ModelPick, baseline: SeatModel, seats: readonly string[]): ChainMember[] {
  const { seat, model, newcomer, accountListedModel } = pick;
  const members: ChainMember[] = [{ seat, model, newcomer, accountListedModel }];
  if (seatModelKey(seat, model) !== seatModelKey(baseline.seat, baseline.model)) members.push({ ...baseline });
  for (const other of seats) if (other !== baseline.seat) members.push({ seat: other });
  return members;
}

export const selectorInstalled = (): boolean => active !== undefined;
export const assignRun = (run: string, substitution: Substitution): void => active?.assign(run, substitution);
export const assignmentOf = (run: string): Substitution | undefined => active?.assignment(run);

export const noteMemberFailed = (seat: string, model: string): void => active?.memberFailed(seat, model);
export const failedInConversation = (seat: string, model: string): boolean => active?.failedHere(seat, model) ?? false;

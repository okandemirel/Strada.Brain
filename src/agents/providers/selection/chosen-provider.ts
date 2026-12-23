/**
 * What the places outside a worker turn run (design section 7): a provider held
 * from boot, the vision seat, and a run that was assigned a pick. Each keeps
 * today's choice as the baseline and asks the chooser; with nothing measured
 * better, today's object is the one called.
 */

import type { SupervisorAssignment, SupervisorExecutionStrategy } from "../../orchestrator-supervisor-routing.js";
import { providerRecordKey } from "../provider-identity.js";
import type { WorkloadType } from "../provider-behavioral-profiles.js";
import {
  supportsStreaming,
  type IAIProvider,
  type IStreamingProvider,
  type IStructuredStreamingProvider,
} from "../provider.interface.js";
import { assignmentOf, pickedProvider, type PickedProviders, type Substitution } from "./model-selector.js";

export interface BootProviders extends PickedProviders {
  getProvider(chatId: string): IAIProvider;
}

export interface VisionProviders extends PickedProviders {
  getVisionProvider?(): { provider: IAIProvider; name: string; model?: string } | null;
  getPrimaryProviderByName?(name: string, model?: string): IAIProvider | null;
}

/** `own`'s face, with each call sent to what `current` answers at that moment. */
function substituting(own: IAIProvider, current: () => IAIProvider): IAIProvider {
  const wrapper: IAIProvider = {
    get name() {
      return own.name;
    },
    get capabilities() {
      return own.capabilities;
    },
    chat: (systemPrompt, messages, tools, options) => current().chat(systemPrompt, messages, tools, options),
  };
  if (own.healthCheck) wrapper.healthCheck = () => own.healthCheck!();
  if (own.listModels) wrapper.listModels = () => own.listModels!();
  // A chain says how many members it has; health is never written under a chain's name.
  if ("providerCount" in own) Object.defineProperty(wrapper, "providerCount", { get: () => own.providerCount, enumerable: true });
  const streaming = own as Partial<IStreamingProvider & IStructuredStreamingProvider>;
  if (streaming.chatStream) {
    (wrapper as IStreamingProvider).chatStream = (systemPrompt, messages, tools, onChunk, options) => {
      const provider = current();
      return supportsStreaming(provider)
        ? provider.chatStream(systemPrompt, messages, tools, onChunk, options)
        : provider.chat(systemPrompt, messages, tools, options);
    };
  }
  if (streaming.chatStreamStructured) {
    (wrapper as IStructuredStreamingProvider).chatStreamStructured = (systemPrompt, messages, tools, onChunk) => {
      const provider = current() as Partial<IStructuredStreamingProvider> & IAIProvider;
      return provider.chatStreamStructured
        ? provider.chatStreamStructured(systemPrompt, messages, tools, onChunk)
        : provider.chat(systemPrompt, messages, tools);
    };
  }
  return wrapper;
}

/**
 * The boot-time `getProvider("")`, held by a planner, summarizer or synthesizer.
 * Each call asks anew, for the kind of work its holder does. Never a trial.
 */
export function chosenProvider(providers: BootProviders, kind: WorkloadType): IAIProvider {
  const own = providers.getProvider("");
  const info = providers.getActiveInfo?.("");
  const seat = info?.providerName;
  if (!seat) return own;
  return substituting(own, () =>
    pickedProvider(providers, { kind, seat, model: info.model, identityKey: "", held: false })?.provider ?? own);
}

/** A tier's "provider:model" for work done outside a delegation; today's provider where the tier is pinned. */
export function chosenTierProvider(
  providers: BootProviders & { getProviderByName(name: string, model?: string): IAIProvider | null },
  spec: string,
  pinned: boolean,
  kind: WorkloadType,
): IAIProvider {
  const colon = spec.indexOf(":");
  const name = colon === -1 ? spec : spec.slice(0, colon);
  const model = colon === -1 ? undefined : spec.slice(colon + 1) || undefined;
  const info = name ? undefined : providers.getActiveInfo?.("");
  const seat = name || info?.providerName;
  const chosen = pinned || !seat
    ? undefined
    : pickedProvider(providers, { kind, seat: providerRecordKey(seat), model: model ?? info?.model, identityKey: "", held: false });
  return chosen?.provider ?? (name ? providers.getProviderByName(name, model) : null) ?? providers.getProvider("");
}

/** The vision seat, held from boot: a replacement must see images itself. */
export function chosenVisionProvider(providers: VisionProviders): { provider: IAIProvider; name: string } | null {
  const own = providers.getVisionProvider?.();
  if (!own) return null;
  const current = (): IAIProvider => {
    const chosen = pickedProvider(
      providers,
      { kind: "analysis", seat: own.name, model: own.model, held: false, vision: true },
      [],
    );
    // A chain's vision flag is an OR over its members, so the pick is asked on its own.
    const sees = chosen && providers.getPrimaryProviderByName?.(chosen.pick.seat, chosen.pick.model)?.capabilities.vision;
    return sees === true ? chosen!.provider : own.provider;
  };
  return { name: own.name, provider: substituting(own.provider, current) };
}

/** The provider of a run that was assigned this pick: the pick, then what it stood in for. */
export function assignedRunProvider(
  providers: PickedProviders,
  run: string | undefined,
  seat: string,
  model: string | undefined,
): { readonly provider: IAIProvider; readonly substitution: Substitution } | undefined {
  const substitution = run ? assignmentOf(run) : undefined;
  if (!substitution || substitution.pick.seat !== providerRecordKey(seat) || substitution.pick.model !== model) return undefined;
  const provider = providers.buildPickedProvider?.(substitution.pick, substitution.baseline, []);
  return provider ? { provider, substitution: { ...substitution, assigned: true } } : undefined;
}

/** Every role of an assigned run carries the substitution, so a turn keeps the baseline behind the pick. */
export function withAssignment(
  strategy: SupervisorExecutionStrategy,
  substitution: Substitution | undefined,
): SupervisorExecutionStrategy {
  if (!substitution) return strategy;
  const stamp = (assignment: SupervisorAssignment): SupervisorAssignment => ({ ...assignment, substitution });
  return {
    ...strategy,
    planner: stamp(strategy.planner),
    executor: stamp(strategy.executor),
    reviewer: stamp(strategy.reviewer),
    synthesizer: stamp(strategy.synthesizer),
  };
}

/**
 * The choice for a run of its own (a supervisor node, a delegated sub-agent),
 * made once before it starts. The run's verdicts are filed under the kind it
 * was chosen for, so a record and the picks made from it speak of the same
 * work.
 *
 * Its own module: the provider chain imports the selector, and the selector
 * must not reach the verdicts from there.
 */

import {
  assignRun,
  selectorInstalled,
  substituteModel,
  type PickedProviders,
  type Substitution,
  type SubstitutionRequest,
} from "./model-selector.js";
import { noteRunKind } from "./model-verdicts.js";

export function chooseForRun(
  providers: PickedProviders,
  run: string,
  request: Omit<SubstitutionRequest, "ownRun" | "held">,
): Substitution | undefined {
  if (!selectorInstalled()) return undefined;
  noteRunKind(run, request.kind);
  const substitution = substituteModel(providers, { ...request, ownRun: true, held: false });
  // A pick this manager cannot run (a seat outside its chain) is no pick.
  if (!substitution || !providers.buildPickedProvider?.(substitution.pick, substitution.baseline, [])) return undefined;
  assignRun(run, substitution);
  return substitution;
}

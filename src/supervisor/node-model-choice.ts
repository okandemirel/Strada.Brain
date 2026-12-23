/**
 * The model of one supervisor node: the assigner's pick is the baseline. A node
 * whose task names no risk is low-risk work, so it is where a newcomer may be
 * tried. Being critical is not the test: a node's profile prefers quality
 * unless it says otherwise, so ordinary work would never be tried.
 */

import { TaskClassifier } from "../agent-core/routing/task-classifier.js";
import { providerRecordKey } from "../agents/providers/provider-identity.js";
import type { PickedProviders } from "../agents/providers/selection/model-selector.js";
import { chooseForRun } from "../agents/providers/selection/run-choice.js";
import { TASK_TYPE_TO_WORKLOAD } from "../agents/providers/selection/model-verdicts.js";
import { supervisorNodeRunId } from "./node-scope.js";
import type { TaggedGoalNode } from "./supervisor-types.js";

const NAMED_RISK = /\bcritical\b|\bsecurity\b|\bproduction\b|\breview carefully\b/i;

/** The nodes whose work is verified under critical-only verification. */
export function isCriticalNode(node: TaggedGoalNode): boolean {
  return NAMED_RISK.test(node.task)
    || (
      node.capabilityProfile.preference === "quality" &&
      node.capabilityProfile.confidence >= 0.7
    )
    || node.capabilityProfile.primary.includes("reasoning")
    || node.capabilityProfile.primary.includes("vision");
}

export interface NodeRun {
  readonly taskRunId?: string;
  readonly chatId: string;
}

export type NodeChoice = (node: TaggedGoalNode, run: NodeRun) => TaggedGoalNode;

const classifier = new TaskClassifier();

export function supervisorNodeChoice(providers: PickedProviders): NodeChoice {
  return (node, run) => {
    if (!node.assignedProvider) return node;
    const task = classifier.classify(node.task);
    const kind = TASK_TYPE_TO_WORKLOAD[task.type];
    const substitution = chooseForRun(providers, supervisorNodeRunId(run, node.id), {
      kind,
      role: kind === "review" ? "unmeasured" : "worker",
      seat: providerRecordKey(node.assignedProvider),
      model: node.assignedModel,
      identityKey: run.chatId,
      vision: node.capabilityProfile.primary.includes("vision"),
      trial: kind !== "review" && !NAMED_RISK.test(node.task) && !node.capabilityProfile.primary.includes("vision"),
      task,
    });
    return substitution
      ? { ...node, assignedProvider: substitution.pick.seat, assignedModel: substitution.pick.model }
      : node;
  };
}

import type { GoalTree } from "../goals/types.js";

/**
 * The replan preface promises "Completed work still stands; keep it" — but a
 * replan deliberately carries no goal tree, so the fresh decomposition could
 * not SEE that work and re-planned it from scratch. Name what is already done
 * so the new plan builds on it.
 */
export function completedWorkLines(tree: GoalTree | null | undefined): string[] {
  const done = tree
    ? [...tree.nodes.values()].filter((n) => n.id !== tree.rootId && n.status === "completed")
    : [];
  if (done.length === 0) return [];
  return [
    "",
    "Already COMPLETED in previous rounds (do not re-plan these):",
    ...done.slice(0, 12).map((n) => `- ${n.task}${n.result ? ` → ${n.result.slice(0, 160)}` : ""}`),
  ];
}

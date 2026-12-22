/**
 * Bridge tools in a leased run. They talk to the Unity Editor, which has one
 * project open, and a leased run works in a copy of it: a write sent to the
 * Editor lands outside the run's work, and its answer describes a tree without
 * the run's edits.
 */

import type { ToolContext } from "../agents/tools/tool.interface.js";
import { OTHER_TREE_NOTE_PREFIX } from "../agents/autonomy/constants.js";
import { pathKey } from "./strada-mcp-project-boundary.js";

const REFUSED = "Unity bridge unavailable to this run: the Editor has another copy of the project open";

export type LeasedBridgeRuling =
  | { readonly refuse: string }
  | { readonly offline: true }
  | { readonly note: string };

/**
 * Judged from what Strada.MCP declares about the tool, never from its name.
 * `requiresBridge` needs the Editor. A tool that does not but still lists
 * bridge methods uses it and can answer from the files without it. One that
 * lists none picks its own tree.
 *
 * Undefined when nothing changes: no Editor involved, no lease, or the Editor
 * has the lease open.
 */
export function ruleOnLeasedBridgeCall(
  tool: {
    readonly name: string;
    readonly metadata?: {
      readonly requiresBridge?: boolean;
      readonly readOnly?: boolean;
      readonly requiredBridgeMethods?: readonly string[];
    };
  },
  context: Pick<ToolContext, "projectPath" | "sourceProjectPath">,
  editorProject: string | undefined,
): LeasedBridgeRuling | undefined {
  const needsEditor = tool.metadata?.requiresBridge === true;
  const answersFromFiles = !needsEditor && (tool.metadata?.requiredBridgeMethods?.length ?? 0) > 0;
  if (!needsEditor && !answersFromFiles) return undefined;
  const source = context.sourceProjectPath;
  if (!source || !context.projectPath) return undefined;
  const own = pathKey(context.projectPath);
  const open = editorProject ?? source;
  if (pathKey(source) === own || pathKey(open) === own) return undefined;
  if (answersFromFiles) return { offline: true };
  if (tool.metadata?.readOnly !== true) {
    return {
      refuse:
        `${REFUSED} (${open}), so ${tool.name} would act outside this run's work (${context.projectPath}). ` +
        "Edit the files of this run's project instead; unity_verify_change measures them without the Editor.",
    };
  }
  return {
    note:
      `${OTHER_TREE_NOTE_PREFIX} (${open}); this run's own edits are not in it. ` +
      "unity_verify_change measures this run's copy.]",
  };
}

/** Whether a node's trace shows `tool` refused this way: asking the node for it again cannot succeed. */
export function leasedBridgeRefusal(
  tool: string,
  trace: ReadonlyArray<{ readonly toolName: string; readonly success: boolean; readonly summary?: string }>,
): { offered: false; reason: string } | undefined {
  const refused = trace.some((t) => t.toolName === tool && !t.success && t.summary?.includes(REFUSED) === true);
  return refused ? { offered: false, reason: "the Unity Editor has another copy of the project open" } : undefined;
}

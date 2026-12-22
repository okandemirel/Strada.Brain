/**
 * Bridge tools in a leased run. They talk to the Unity Editor, which has one
 * project open, and a leased run works in a copy of it: a write sent to the
 * Editor lands outside the run's work, and its answer describes a tree without
 * the run's edits.
 */

import type { ToolContext } from "../agents/tools/tool.interface.js";
import { OTHER_TREE_NOTE_PREFIX } from "../agents/autonomy/constants.js";
import { pathKey } from "./strada-mcp-project-boundary.js";

/** These answer from the project's files when told no Editor is there, so they are told that. */
const ANSWERS_FROM_FILES: ReadonlySet<string> = new Set([
  "unity_compile_status",
  "unity_console_read",
  "unity_console_analyze",
  "unity_verify_change",
]);

/** Not read-only by their metadata, but they drive the Editor and write no project file. */
const DRIVES_EDITOR: ReadonlySet<string> = new Set([
  "unity_play",
  "unity_recompile",
  "unity_test_run",
  "unity_test_rerun_failed",
  "unity_console_clear",
]);

/** `action` values that only read, on tools that also write. */
const READ_ACTIONS: ReadonlySet<string> = new Set(["get", "list", "status", "listGroups", "listEntries", "listProfiles", "diagnostics"]);

const REFUSED = "would land outside this run's work";

export type LeasedBridgeRuling =
  | { readonly refuse: string }
  | { readonly offline: true }
  | { readonly note: string };

/** Undefined when nothing changes: no Editor involved, no lease, or the Editor has the lease open. */
export function ruleOnLeasedBridgeCall(
  tool: { readonly name: string; readonly metadata?: { readonly requiresBridge?: boolean; readonly readOnly?: boolean } },
  input: Record<string, unknown>,
  context: Pick<ToolContext, "projectPath" | "sourceProjectPath">,
  editorProject: string | undefined,
): LeasedBridgeRuling | undefined {
  const answersFromFiles = ANSWERS_FROM_FILES.has(tool.name);
  if (!answersFromFiles && tool.metadata?.requiresBridge !== true) return undefined;
  const source = context.sourceProjectPath;
  if (!source || !context.projectPath) return undefined;
  const own = pathKey(context.projectPath);
  const open = editorProject ?? source;
  if (pathKey(source) === own || pathKey(open) === own) return undefined;
  if (answersFromFiles) return { offline: true };
  const writes = tool.metadata?.readOnly !== true && !DRIVES_EDITOR.has(tool.name)
    && !READ_ACTIONS.has(String(input["action"] ?? ""));
  if (writes) {
    return {
      refuse:
        `${tool.name} acts on the project open in the Unity Editor (${open}), not on this run's copy of it ` +
        `(${context.projectPath}), so its change ${REFUSED}. Edit the files of this run's project instead; ` +
        "unity_scene_build and unity_verify_change work on it without the Editor.",
    };
  }
  return { note: `${OTHER_TREE_NOTE_PREFIX} (${open}); this run's own edits are not in it.]` };
}

/** Whether a node's trace shows `tool` refused this way: asking the node for it again cannot succeed. */
export function leasedBridgeRefusal(
  tool: string,
  trace: ReadonlyArray<{ readonly toolName: string; readonly success: boolean; readonly summary?: string }>,
): { offered: false; reason: string } | undefined {
  const refused = trace.some((t) => t.toolName === tool && !t.success && t.summary?.includes(REFUSED) === true);
  return refused ? { offered: false, reason: "the Unity Editor has another copy of the project open" } : undefined;
}

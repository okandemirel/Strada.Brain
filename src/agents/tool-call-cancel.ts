import type { ToolResult } from "./providers/provider.interface.js";

/** The answer to a tool call that was not started: every call still gets its result. */
export function cancelledToolResult(toolCallId: string): ToolResult {
  return { toolCallId, content: "Not run: the task was cancelled before this call started.", isError: true };
}

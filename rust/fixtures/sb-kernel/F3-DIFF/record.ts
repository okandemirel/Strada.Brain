// Records F3-DIFF 1: how the consensus review shows a tool call's arguments to the reviewer,
// whatever they are. Everything is invented.
import { ConsensusManager } from "../../../../src/agent-core/routing/consensus-manager.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-kernel/F3-DIFF");
pin({ now: 1_800_000_000_000, seed: 1 });
createLogger("error", "/dev/null");

const INPUTS: Array<[string, unknown]> = [
  ["object", { path: "a.cs" }], ["text", "dock the ferry"], ["long text", "é".repeat(250)], ["number", 5],
  ["null", null], ["list", [1, "two", null]], ["false", false], ["empty text", ""],
];
for (const [name, input] of [...INPUTS, ["absent", undefined] as [string, unknown]]) {
  await record.caseAsync(name, "review", input === undefined ? {} : { input }, async () => {
    let asked = "";
    const reviewProvider = {
      name: "rev", capabilities: {},
      chat: async (_system: string, messages: Array<{ content: unknown }>) => {
        asked = String(messages[0]!.content);
        return { text: "APPROVE", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
      },
    };
    const manager = new ConsensusManager({ mode: "always", threshold: 1 });
    const result = await manager.verify({
      originalOutput: { toolCalls: [{ name: "file_write", input: input as never }] },
      originalProvider: "claude", task: { type: "code-generation", complexity: "moderate", criticality: "high" },
      confidence: 0.1, reviewProvider: reviewProvider as never, prompt: "Do it",
    });
    return { asked, agreed: result.agreed, strategy: result.strategy, reasoning: result.reasoning ?? null };
  });
}
record.write();

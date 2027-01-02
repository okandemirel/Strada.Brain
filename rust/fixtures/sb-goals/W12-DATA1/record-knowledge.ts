// A framework-knowledge read that fails while a plan is being written.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { GoalDecomposer } from "../../../../src/goals/goal-decomposer.js";
import { FrameworkKnowledgeStore } from "../../../../src/intelligence/framework/framework-knowledge-store.js";
import { FrameworkPromptGenerator } from "../../../../src/intelligence/framework/framework-prompt-generator.js";

const record = recorder("sb-goals W12-DATA1 framework knowledge");

// One plan whose first node is cut again, so that the prompt is built twice.
const PLAN = JSON.stringify({ nodes: [{ id: "a", task: "add the health module with its service", dependsOn: [], needsFurtherDecomposition: true }, { id: "b", task: "write play mode tests for health", dependsOn: ["a"] }] });
const SUB = JSON.stringify({ nodes: [{ id: "c", task: "add the health component", dependsOn: [] }, { id: "d", task: "register the health service", dependsOn: ["c"] }] });

async function plan(knowledge: "closed" | "second" | "never") {
  const dir = mkdtempSync(join(tmpdir(), "w12-knowledge-"));
  const store = new FrameworkKnowledgeStore(join(dir, "framework.db"));
  store.initialize();
  const generator = new FrameworkPromptGenerator(store);
  if (knowledge === "closed") store.close();
  const order: string[] = [];
  let reads = 0;
  let calls = 0;
  const provider: any = {
    name: "stub",
    capabilities: {},
    chat: async () => { order.push("call"); return { text: calls++ === 0 ? PLAN : SUB, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } }; },
  };
  const decomposer = new GoalDecomposer(provider, 3, [], { streamingEnabled: false });
  decomposer.setDecompositionContext({
    providerCount: 1,
    frameworkKnowledge: () => {
      order.push("framework");
      if (knowledge === "second" && reads++ > 0) throw new Error("the second read failed");
      return generator.buildFrameworkKnowledgeSection();
    },
    projectInventory: () => { order.push("inventory"); return null; },
    liveProviderCount: () => { order.push("live"); return 1; },
  });
  try {
    const tree = await decomposer.decomposeProactive("s1", "Build the health system with its service, its view and its tests, then wire it into the scene and verify it in play mode");
    return { order, nodes: tree.nodes.size, error: null };
  } catch (error: any) {
    return { order, nodes: null, error: error.message };
  } finally {
    if (knowledge !== "closed") store.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

for (const knowledge of ["closed", "second", "never"] as const) {
  await record.caseAsync(knowledge, "plan", { knowledge }, () => plan(knowledge));
}
record.write();

// The real SupervisorBrain.execute with an onGoalDecomposed that throws, as it does when the goal
// root cannot be attached to its task.
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const { createLogger } = await import("../../../../src/utils/logger.js");
const { SupervisorBrain } = await import("../../../../src/supervisor/supervisor-brain.js");
const { CapabilityMatcher } = await import("../../../../src/supervisor/capability-matcher.js");
const { ProviderAssigner } = await import("../../../../src/supervisor/provider-assigner.js");
createLogger("error", `${process.env.HOME}/log`);

const tree = () => {
  const nodes = new Map<string, any>();
  for (const [id, task, parent] of [["root", "Build it", null], ["s1", "Create the schema", "root"], ["s2", "Add the endpoint", "root"]]) {
    nodes.set(id!, { id, parentId: parent, task, dependsOn: [], depth: parent ? 1 : 0, status: "pending", createdAt: 1, updatedAt: 1 });
  }
  return { rootId: "root", sessionId: "s", taskDescription: "Build it", nodes, createdAt: 1 };
};

const config = {
  enabled: true, complexityThreshold: "complex", maxParallelNodes: 4, nodeTimeoutMs: 5000,
  verificationMode: "disabled", verificationBudgetPct: 15, triageProvider: "groq",
  maxFailureBudget: 3, diversityCap: 0.6,
};
const providers = [{ name: "alpha", model: "m", scores: { reasoning: 0.9, vision: 0.9, "code-gen": 0.9, "tool-use": 0.9, "long-context": 0.9, speed: 0.5, cost: 0.4, quality: 0.9, creative: 0.8 } }];

const r = recorder("W8-TSK2-goal-attach");
for (const [name, message] of [
  ["the goal root cannot be attached", "database is locked"],
  ["a cause longer than the result keeps", `${"x".repeat(299)}\u{1F600} and more`],
]) {
  await r.caseAsync(name, "goal-attach", { message }, async () => {
    const executed: string[] = [];
    const events: any[] = [];
    const brain = new SupervisorBrain({
      config: config as any,
      decomposer: { shouldDecompose: () => true, decomposeProactive: async () => tree() } as any,
      capabilityMatcher: new CapabilityMatcher(),
      providerAssigner: new ProviderAssigner(providers as any),
      eventEmitter: { emit: (event: string, payload: any) => { events.push([event, payload]); } } as any,
    });
    brain.setExecuteNode((async (node: any) => {
      executed.push(node.id);
      return { nodeId: node.id, status: "ok", output: "done", artifacts: [], toolResults: [], provider: "alpha", model: "m", cost: 0, duration: 1 };
    }) as any);
    const result: any = await brain.execute("Build it all", {
      chatId: "chat",
      onGoalDecomposed: () => { throw new Error(message); },
    } as any);
    const aborted = events.find(([event]) => event === "supervisor:aborted")?.[1];
    return {
      executed, events: events.map(([event]) => event), reason: aborted?.reason,
      result: { success: result.success, partial: result.partial, output: result.output, totalNodes: result.totalNodes },
    };
  });
}
r.write();
process.exit(0);

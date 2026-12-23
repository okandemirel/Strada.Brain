/** A node verification's pass or fail is filed for the model that did the node's work. */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { ExecutionTrace } from "../agent-core/routing/routing-types.js";
import type { IAIProvider } from "../agents/providers/provider.interface.js";
import { ModelRoster } from "../agents/providers/selection/model-roster.js";
import { installModelVerdicts, ModelVerdicts, noteModelTrace } from "../agents/providers/selection/model-verdicts.js";
import { createLogger } from "../utils/logger.js";
import { supervisorNodeRunId } from "./node-scope.js";
import { createSupervisorNodeVerifier } from "./supervisor-verification.js";
import type { NodeResult, SupervisorContext } from "./supervisor-types.js";

const dir = mkdtempSync(join(tmpdir(), "node-verdicts-"));
const roster = new ModelRoster(":memory:");
const verdicts = new ModelVerdicts(roster, () => true, () => 1_000);
let uninstall: () => void;

beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
  uninstall = installModelVerdicts(verdicts);
});
afterAll(() => {
  uninstall();
  roster.close();
  rmSync(dir, { recursive: true, force: true });
});

const context = { chatId: "chat-1", taskRunId: "task-1" } as unknown as SupervisorContext;

/** The worker's trace under the node's run id, then the real verifier answering `reply`. */
async function verifiedNode(model: string, reply: string, artifacts: NodeResult["artifacts"] = []) {
  const nodeId = `node-${model}`;
  noteModelTrace({
    provider: "claude",
    model,
    role: "executor",
    phase: "executing",
    source: "supervisor-strategy",
    task: { type: "debugging", complexity: "moderate", criticality: "medium" },
    taskRunId: supervisorNodeRunId(context, nodeId),
  } as unknown as ExecutionTrace);
  const reviewer = {
    name: "OpenAI",
    capabilities: {},
    chat: async () => ({ text: reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } }),
  } as unknown as IAIProvider;
  const verify = createSupervisorNodeVerifier(
    { listAvailable: () => [{ name: "openai", defaultModel: "judge-1" }], getProviderByName: () => reviewer },
    { streamingEnabled: false },
  );
  const node = { nodeId, status: "ok", output: "done", artifacts, toolResults: [], provider: "claude", model, cost: 0, duration: 0 };
  await verify(node as unknown as NodeResult, context);
  const record = verdicts.records().find((entry) => entry.model === model)?.kinds.debugging;
  return record && [record.successes, record.n];
}

describe("node verification verdicts", () => {
  it("files an approval as a success and a rejection as a failure", async () => {
    expect(await verifiedNode("passes", '{"verdict":"approve"}')).toEqual([1, 1]);
    expect(await verifiedNode("fails", '{"verdict":"reject","issues":["the method is missing"]}')).toEqual([0, 1]);
  });

  it("files nothing for a flag, an unanswered check or a rejection of the report alone", async () => {
    expect(await verifiedNode("flagged", '{"verdict":"flag_issues","issues":["naming"]}')).toBeUndefined();
    expect(await verifiedNode("silent", "")).toBeUndefined();
    expect(
      await verifiedNode("report-only", '{"verdict":"reject","issues":["Task output incomplete: only meta-statement"]}', [
        { path: "a.cs", action: "modify" },
      ]),
    ).toBeUndefined();
  });
});

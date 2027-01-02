// `executeToolCalls` of an orchestrator that has the capability registry: a bridge tool with the
// bridge up, down with no adapter, down with an adapter that does or does not revive it, and a tool
// whose own failures take the bridge down.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { CapabilityRegistry } from "../../../../src/agent-core/control/capability-registry.js";
import { seedCapabilities } from "../../../../src/agent-core/control/capability-bindings.js";

createLogger("error", join(mkdtempSync(join(tmpdir(), "w12-log-")), "log"));
const rec = recorder("W12-NULL1-capability");

async function play(input: any) {
  const project = mkdtempSync(join(tmpdir(), "w12-"));
  process.env.STRADA_TOOL_FAILURE_DIR = join(project, "failures");
  const trace: unknown[] = [];
  let clock = 1_800_000_000_000;
  const registry = new CapabilityRegistry({ now: () => clock });
  seedCapabilities(registry, { mcpConnected: input.connected });
  for (let i = 0; i < (input.failures ?? 0); i++) registry.recordFailure("mcp:strada", "gone");
  const adapters = input.revives === undefined ? undefined : new Map([["mcp:strada", {
    capabilityId: "mcp:strada",
    revive: async () => {
      trace.push(["revive"]);
      if (input.revives === "throws") throw new Error("no bridge");
      return input.revives;
    },
  }]]);
  const orchestrator: any = new Orchestrator({
    providerManager: {
      getProvider: () => ({ name: "mock", capabilities: {} }),
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      listAvailable: () => [],
      shutdown: () => {},
    } as never,
    tools: [{
      name: "unity_probe",
      description: "probes",
      inputSchema: { type: "object", properties: {} },
      execute: async () => {
        trace.push(["ran"]);
        if (input.throws) throw new Error(input.throws);
        return { content: "probed" };
      },
    }],
    channel: { name: "cli", sendText: async () => {}, sendMarkdown: async () => {} },
    toolMetadataByName: new Map([["unity_probe", { readOnly: false, requiresBridge: true }]]),
    projectPath: project,
    readOnly: false,
    requireConfirmation: false,
    capabilityRegistry: registry,
    ...(adapters ? { capabilityAdapters: adapters } : {}),
  } as never);
  orchestrator.setWorkspaceBus({
    emit: (name: string, payload: any) => { if (name === "monitor:substep") trace.push(["substep", payload.substep.status]); },
    on: () => {},
    off: () => {},
  });
  const results: unknown[] = [];
  for (let i = 0; i < input.rounds; i++) {
    const answered = await orchestrator.executeToolCalls("chat-1", [{ id: `c${i}`, name: "unity_probe", input: {} }], {
      mode: "background", taskPrompt: "probe", userId: "user-1", goalContext: { rootId: "root", nodeId: "node" },
    });
    results.push(...answered);
    const state = registry.getState("mcp:strada")!;
    trace.push(["state", state.status, state.consecutiveFailures]);
  }
  await orchestrator.dispose();
  rmSync(project, { recursive: true, force: true });
  // A kept failure is named after the machine's clock.
  return JSON.parse(JSON.stringify({ trace, results }).split(project).join("<project>").replace(/(?<=<project>\/failures\/)[^"\\]*/g, "<file>"));
}

const cases: Array<[string, any]> = [
  ["the bridge is up", { connected: true, rounds: 1 }],
  ["the bridge was never connected", { connected: false, rounds: 1 }],
  ["down without an adapter", { connected: false, failures: 10, rounds: 7 }],
  ["down and revived", { connected: false, failures: 10, revives: true, rounds: 2 }],
  ["down and not revived", { connected: false, failures: 10, revives: false, rounds: 2 }],
  ["down and the adapter throws", { connected: false, failures: 10, revives: "throws", rounds: 1 }],
  ["the tool's failures take the bridge down", { connected: true, throws: "connect ECONNREFUSED 127.0.0.1:1", rounds: 7 }],
  ["the tool's own error", { connected: true, throws: "no such scene", rounds: 4 }],
];
for (const [name, input] of cases) await rec.caseAsync(name, "capability", input, () => play(input));
rec.write();
process.exit(0);

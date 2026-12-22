/**
 * The tools a worker is shown follow the availability the registry has now.
 *
 * The list was filtered on the copy taken when the orchestrator was built, so a
 * Unity Editor opened after the start never put its tools in front of the model,
 * while the gates, which read the live map, went on to demand them.
 */

import { beforeAll, describe, expect, it, vi } from "vitest";
import { Orchestrator } from "./orchestrator.js";
import { createMockProvider, createMockChannel } from "../test-helpers.js";
import { createLogger } from "../utils/logger.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const entry = (available: boolean) => ({ readOnly: true, requiresBridge: true, available });

function orchestratorOver(metadata: Map<string, ReturnType<typeof entry>>) {
  return new Orchestrator({
    providerManager: {
      getProvider: () => createMockProvider(),
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      shutdown: vi.fn(),
    } as never,
    tools: [
      {
        name: "unity_scene_analyze",
        description: "analyze",
        inputSchema: { type: "object", properties: {} },
        execute: vi.fn(),
      },
    ] as never,
    toolMetadataByName: metadata as never,
    channel: createMockChannel() as never,
    projectPath: "/tmp/worker-tool-offer",
    readOnly: false,
    requireConfirmation: false,
  });
}

const shown = (orch: Orchestrator) =>
  (orch as unknown as { buildWorkerToolDefinitions: (t: unknown) => Array<{ name: string }> })
    .buildWorkerToolDefinitions({ type: "analysis", complexity: "trivial", criticality: "low" })
    .map((definition) => definition.name);

describe("the worker's tool list", () => {
  // The bridge loader replaces a tool's entry on every connect and drop.
  it("gains a tool when its bridge connects after the orchestrator was built", () => {
    const metadata = new Map([["unity_scene_analyze", entry(false)]]);
    const orch = orchestratorOver(metadata);
    expect(shown(orch)).not.toContain("unity_scene_analyze");

    metadata.set("unity_scene_analyze", entry(true));

    expect(shown(orch)).toContain("unity_scene_analyze");
  });

  it("loses a tool when its bridge drops", () => {
    const metadata = new Map([["unity_scene_analyze", entry(true)]]);
    const orch = orchestratorOver(metadata);
    expect(shown(orch)).toContain("unity_scene_analyze");

    metadata.set("unity_scene_analyze", entry(false));

    expect(shown(orch)).not.toContain("unity_scene_analyze");
  });
});

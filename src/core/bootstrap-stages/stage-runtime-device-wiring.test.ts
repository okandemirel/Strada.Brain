/**
 * The device stage, from the environment to the tool call: CAMPAIGN_DEVICE_ID
 * and CAMPAIGN_ALLOW_PROVISIONING_UPDATES are read by loadConfig, and the
 * CampaignManager the daemon builds asks unity_install_player through the
 * daemon's own registry. A stage nothing constructs installs nothing.
 */
import { EventEmitter } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type * as winston from "winston";
import type { DeviceInstaller } from "../../campaign/device-run.js";
import { loadConfig, type Config } from "../../config/config.js";
import { ToolRegistry } from "../tool-registry.js";
import { initializeTaskRuntimeStage } from "./stage-runtime.js";

const cleanups: Array<() => void | Promise<void>> = [];
afterEach(async () => {
  // Last in, first out: the manager closes its database before its root goes.
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
});

async function boot(env: Record<string, string>, opts: { tools?: unknown; dbPath?: (root: string) => string } = {}) {
  const root = mkdtempSync(join(tmpdir(), "stage-device-wiring-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  const loaded = loadConfig({ UNITY_PROJECT_PATH: root, ANTHROPIC_API_KEY: "sk-test-key-123", ...env });
  const config = {
    unityProjectPath: root,
    memory: { enabled: true, dbPath: opts.dbPath?.(root) ?? join(root, "memory") },
    tasks: { concurrencyLimit: 1, messageBurstWindowMs: 0, messageBurstMaxMessages: 1 },
    autoUpdate: { enabled: false },
    streamingEnabled: true,
    autonomousDefaultEnabled: false,
    autonomousDefaultHours: 1,
    interaction: {},
    language: "en",
    campaign: loaded.campaign,
  } as unknown as Config;
  const execute = vi.fn(async (name: string) => ({
    content: name === "unity_list_install_targets"
      ? "```json\n{\"targets\":[{\"platform\":\"ios\",\"id\":\"R5CT90ABCDE\"}],\"avds\":[],\"problems\":[]}\n```"
      : "Error: nothing here",
    isError: name !== "unity_list_install_targets",
  }));
  const registry = {
    getAvailableToolNames: () => ["unity_install_player", "unity_list_install_targets", "unity_build_player"],
    get: (name: string) =>
      name === "unity_build_player" ? { inputSchema: { type: "object", properties: { iosSdk: {} } } } : undefined,
    execute,
  };
  const result = await initializeTaskRuntimeStage(
    {
      daemonMode: false,
      config,
      logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() } as unknown as winston.Logger,
      orchestrator: { setTaskManager: vi.fn(), setCommandGate: vi.fn() } as never,
      providerManager: { getProvider: vi.fn(() => ({ name: "invented" })), listExecutionCandidates: vi.fn(() => []), getProviderByName: vi.fn() } as never,
      channel: { name: "invented", sendMarkdown: vi.fn(async () => {}) } as never,
      dmPolicy: {} as never,
      soulLoader: {} as never,
      activityRegistry: { getActiveChatIds: vi.fn(() => []) } as never,
      startupNotices: [],
      toolRegistry: (opts.tools ?? registry) as never,
    },
    {
      createTaskStorage: () => ({ initialize: vi.fn() }) as never,
      createBackgroundExecutor: () => ({ setTaskManager: vi.fn(), setCampaignDesignDocs: vi.fn(), setWorkspaceCommittedListener: vi.fn() }) as never,
      createTaskManager: () => Object.assign(new EventEmitter(), { recoverOnStartup: vi.fn(), findLatestUserChat: vi.fn() }) as never,
      createCommandHandler: () => ({ setProviderRouter: vi.fn(), setProjectPath: vi.fn(), setCampaignManager: vi.fn(), setRealTreeGuardian: vi.fn(), commandGate: vi.fn() }) as never,
      createMessageRouter: () => ({ setCampaignManager: vi.fn() }) as never,
      createProgressReporter: vi.fn(),
    },
  );
  cleanups.push(async () => {
    result.realTreeGuardian?.stop();
    await result.campaignManager?.dispose();
  });
  const installer = (result.campaignManager as unknown as { deviceInstaller?: DeviceInstaller } | undefined)?.deviceInstaller;
  return { installer, execute, root, campaignManager: result.campaignManager };
}

describe("production construction wires the device stage", () => {
  it("the manager's installer calls unity_install_player with the owner's two settings", async () => {
    const { installer, execute, root } = await boot({ CAMPAIGN_DEVICE_ID: "R5CT90ABCDE", CAMPAIGN_ALLOW_PROVISIONING_UPDATES: "true" });
    expect(installer?.namesADevice).toBe(true);
    await installer!.install(root, join(root, "Builds", "ios"), "ios", "run-9");
    expect(execute).toHaveBeenLastCalledWith(
      "unity_install_player",
      { artifactPath: join(root, "Builds", "ios"), evidenceRunId: "run-9", deviceId: "R5CT90ABCDE", allowProvisioningUpdates: true },
      expect.objectContaining({ projectPath: root }),
    );
  });

  it("the manager's installer asks unity_build_player for a simulator export, and reads its verdict", async () => {
    const { installer, execute, root } = await boot({});
    const source = installer!.simulatorExport!(root);
    if ("unavailable" in source) throw new Error(source.unavailable);
    const built = await source.build("run-9");
    expect(execute).toHaveBeenLastCalledWith(
      "unity_build_player",
      { target: "ios", iosSdk: "simulator", evidenceRunId: "run-9" },
      expect.objectContaining({ projectPath: root }),
    );
    // The fake builder answered "Error: nothing here": read as no verdict, never as a build.
    expect(built.ok).not.toBe(true);
  });

  it("with neither setting, neither is passed", async () => {
    const { installer, execute, root } = await boot({});
    expect(installer?.namesADevice).toBe(false);
    await installer!.install(root, join(root, "Builds", "android", "Game.apk"), "android", "run-9");
    expect(execute).toHaveBeenLastCalledWith(
      "unity_install_player",
      { artifactPath: join(root, "Builds", "android", "Game.apk"), evidenceRunId: "run-9" },
      expect.anything(),
    );
  });
});

describe("the owner's limits do not depend on the campaign layer", () => {
  it("holds a worker's own call when the campaign layer could not be built", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const tools = new ToolRegistry();
    tools.register({
      name: "unity_install_player",
      description: "install",
      inputSchema: { type: "object", properties: {} },
      execute: async (input: Record<string, unknown>) => {
        asked.push(input);
        return { toolCallId: "t", content: "ok" };
      },
    } as never);
    // A file where the memory directory belongs: campaigns.db cannot be opened.
    const { campaignManager } = await boot({ CAMPAIGN_DEVICE_ID: "R5CT90ABCDE" }, {
      tools,
      dbPath: (root) => {
        writeFileSync(join(root, "memory"), "not a directory");
        return join(root, "memory");
      },
    });
    expect(campaignManager).toBeUndefined();
    const context = { projectPath: "/p", workingDirectory: "/p", readOnly: false } as never;
    await tools.execute("unity_install_player", { deviceId: "SOMEONES-PHONE", uninstallExisting: true, allowProvisioningUpdates: true }, context);
    await tools.execute("unity_install_player", { deviceId: "R5CT90ABCDE" }, context);
    expect(asked).toEqual([{}, { deviceId: "R5CT90ABCDE" }]);
  });
});

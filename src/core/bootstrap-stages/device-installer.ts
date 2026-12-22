/**
 * unity_install_player as the campaign's device installer, and the owner's
 * limits on every call of it.
 *
 * The limits are the owner's words, not rules about devices: a physical device
 * is used only when they named it (CAMPAIGN_DEVICE_ID), an installed app and
 * its data are never uninstalled, and Xcode may change the developer account's
 * provisioning only when CAMPAIGN_ALLOW_PROVISIONING_UPDATES says so. The
 * campaign's own call keeps them by construction; a worker's call is held to
 * them on the registered tool, before and apart from the campaign layer.
 */

import type { DeviceInstaller, SimulatorExport } from "../../campaign/device-run.js";
import type { PlayerBuildEvidence } from "../../campaign/types.js";
import { extractReceipt } from "./producer-receipt-text.js";

const INSTALL_TOOL = "unity_install_player";
const LIST_TOOL = "unity_list_install_targets";
const BUILD_TOOL = "unity_build_player";

export interface DeviceSettings {
  readonly deviceId?: string;
  readonly allowProvisioningUpdates?: boolean;
}

interface ToolAnswer {
  readonly content?: unknown;
  readonly isError?: boolean;
}

interface InstallRegistry {
  getAvailableToolNames(): readonly string[];
  execute(name: string, input: Record<string, unknown>, context: unknown): Promise<ToolAnswer>;
  get?(name: string): unknown;
}

export function makeDeviceInstaller(
  registry: InstallRegistry,
  settings: DeviceSettings = {},
  /** How unity_build_player's answer is read; without it no simulator export is made. */
  readBuild?: (result: ToolAnswer) => PlayerBuildEvidence,
): DeviceInstaller {
  holdToOwnerLimits(registry, settings);
  return {
    namesADevice: settings.deviceId !== undefined,
    ...(readBuild === undefined ? {} : { simulatorExport: (root: string) => simulatorExport(registry, readBuild, root) }),
    async install(projectRoot, artifactPath, platform, evidenceRunId) {
      if (!registry.getAvailableToolNames().includes(INSTALL_TOOL)) {
        return { content: `${INSTALL_TOOL} is not offered by this Strada.MCP server (update Strada.MCP, then deliver again).`, unavailable: true };
      }
      const context = contextFor(projectRoot);
      // The owner names ONE device: it goes to the platform the listing places
      // it on, and to neither when the listing does not place it.
      const named = settings.deviceId;
      const placed = named === undefined ? undefined : await platformOfDevice(registry, named, context);
      const deviceId = placed === platform ? named : undefined;
      const note = named !== undefined && placed === undefined
        ? `the device named in CAMPAIGN_DEVICE_ID ${named} was not among the targets unity_list_install_targets listed, so it was not used`
        : undefined;
      const result = await registry.execute(
        INSTALL_TOOL,
        {
          artifactPath,
          evidenceRunId,
          ...(deviceId === undefined ? {} : { deviceId }),
          ...(settings.allowProvisioningUpdates === true ? { allowProvisioningUpdates: true } : {}),
        },
        context,
      );
      // A failed install is an answer too: its verdict is in the content.
      const content = String(result.content ?? "");
      const receipt = extractReceipt(content);
      return { content, ...(receipt === undefined ? {} : { receipt }), ...(note === undefined ? {} : { note }) };
    },
  };
}

const contextFor = (root: string) => ({ projectPath: root, workingDirectory: root, readOnly: false });

/** Asked only of a builder that offers the option: one that does not would rebuild over the delivered export. */
function simulatorExport(
  registry: InstallRegistry,
  readBuild: (result: ToolAnswer) => PlayerBuildEvidence,
  projectRoot: string,
): SimulatorExport {
  const tool = registry.get?.(BUILD_TOOL) as { inputSchema?: { properties?: Record<string, unknown> } } | undefined;
  if (!registry.getAvailableToolNames().includes(BUILD_TOOL) || tool?.inputSchema?.properties?.["iosSdk"] === undefined) {
    return {
      unavailable:
        "no simulator export could be asked for: the unity_build_player offered here has no iosSdk option " +
        "(update Strada.MCP, and Strada.Core in the project, which takes it as -stradaIosSdk)",
    };
  }
  return {
    build: async (evidenceRunId) =>
      readBuild(await registry.execute(BUILD_TOOL, { target: "ios", iosSdk: "simulator", evidenceRunId }, contextFor(projectRoot))),
  };
}

/** Which platform the listing places this id on; undefined when it does not, or cannot be read. */
async function platformOfDevice(registry: InstallRegistry, deviceId: string, context: unknown): Promise<string | undefined> {
  if (!registry.getAvailableToolNames().includes(LIST_TOOL)) return undefined;
  try {
    const listed = String((await registry.execute(LIST_TOOL, {}, context)).content ?? "");
    const { targets } = JSON.parse(/```json\s*\n([\s\S]*?)\n```/.exec(listed)?.[1] ?? "") as {
      targets: Array<{ platform?: string; id?: string; udid?: string }>;
    };
    return targets.find((t) => t.id === deviceId || t.udid === deviceId)?.platform;
  } catch {
    return undefined;
  }
}

/** Tools already held: a second call adds no second wrapper. */
const held = new WeakSet<object>();

/**
 * A worker may call the tool itself: the same limits, stated in its answer.
 * Put on the registered tool object, which is what every caller executes.
 */
export function holdToOwnerLimits(registry: Pick<InstallRegistry, "get">, settings: DeviceSettings = {}): void {
  const tool = registry.get?.(INSTALL_TOOL) as
    | { execute(input: Record<string, unknown>, context: unknown): Promise<ToolAnswer> }
    | undefined;
  if (!tool || held.has(tool)) return;
  held.add(tool);
  const run = tool.execute.bind(tool);
  tool.execute = async (input, context) => {
    const allowed = { ...input };
    const left: string[] = [];
    const id = allowed["deviceId"];
    if (id !== undefined && !(typeof id === "string" && (id === settings.deviceId || /^emulator-\d+$/.test(id)))) {
      delete allowed["deviceId"];
      left.push("deviceId was not passed: only an emulator, or the device the owner named in CAMPAIGN_DEVICE_ID, can be chosen by id (without one, a booted simulator or emulator is used)");
    }
    if (allowed["uninstallExisting"] !== undefined) {
      delete allowed["uninstallExisting"];
      left.push("uninstallExisting was not passed: an installed app and its data are never removed");
    }
    if (allowed["allowProvisioningUpdates"] !== undefined && settings.allowProvisioningUpdates !== true) {
      delete allowed["allowProvisioningUpdates"];
      left.push("allowProvisioningUpdates was not passed: CAMPAIGN_ALLOW_PROVISIONING_UPDATES is off");
    }
    const result = await run(allowed, context);
    return left.length === 0 ? result : { ...result, content: `${String(result.content ?? "")}\n\nNote: ${left.join("; ")}.` };
  };
}

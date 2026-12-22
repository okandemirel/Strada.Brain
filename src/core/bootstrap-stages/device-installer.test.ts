/**
 * The adapter between the campaign's device stage and unity_install_player,
 * and the limits it puts on every call of that tool: a physical device only
 * when the owner named it, never an uninstall, provisioning only when allowed.
 */
import { describe, expect, it } from "vitest";
import { ToolRegistry } from "../tool-registry.js";
import { makeDeviceInstaller } from "./device-installer.js";

const NAMED = "R5CT90ABCDE";

/** A registry offering the two tools, recording what the install tool was asked. */
function registry(targets: Array<{ platform: string; id: string; udid?: string }> = [], offered = ["unity_install_player", "unity_list_install_targets"]) {
  const asked: Array<Record<string, unknown>> = [];
  const tool = {
    execute: async (input: Record<string, unknown>) => {
      asked.push(input);
      return { content: "PLAYER INSTALLED AND RUNNING.\n\n```strada-evidence\n{\"runId\":\"r1\"}\n```", isError: false };
    },
  };
  const list = { content: `2 target(s).\n\n\`\`\`json\n${JSON.stringify({ targets, avds: [], problems: [] })}\n\`\`\``, isError: false };
  return {
    asked,
    tool,
    getAvailableToolNames: () => offered,
    get: (name: string) => (name === "unity_install_player" && offered.includes(name) ? tool : undefined),
    execute: async (name: string, input: Record<string, unknown>, context: unknown) =>
      name === "unity_list_install_targets" ? list : tool.execute.call(tool, input, context as never),
  };
}

describe("makeDeviceInstaller", () => {
  it("asks for this artifact under this run, and nothing else: no device, no uninstall, no provisioning", async () => {
    const tools = registry();
    const installer = makeDeviceInstaller(tools);
    const answer = await installer.install("/p", "/p/Builds/android/Game.apk", "android", "run-1");
    expect(installer.namesADevice).toBe(false);
    expect(tools.asked).toEqual([{ artifactPath: "/p/Builds/android/Game.apk", evidenceRunId: "run-1" }]);
    expect(answer.receipt).toBe('{"runId":"r1"}');
    expect(answer.unavailable).toBeUndefined();
  });

  it("passes the owner's device to its own platform only", async () => {
    const tools = registry([{ platform: "android", id: NAMED }]);
    const installer = makeDeviceInstaller(tools, { deviceId: NAMED, allowProvisioningUpdates: false });
    expect(installer.namesADevice).toBe(true);
    await installer.install("/p", "/p/Builds/android/Game.apk", "android", "run-1");
    await installer.install("/p", "/p/Builds/ios", "ios", "run-2");
    expect(tools.asked[0]).toMatchObject({ deviceId: NAMED });
    expect(tools.asked[1]).not.toHaveProperty("deviceId");
  });

  it("a named device the listing does not place is given to neither platform, and the answer says so", async () => {
    for (const offered of [["unity_install_player", "unity_list_install_targets"], ["unity_install_player"]]) {
      // A phone that is not plugged in: adb lists only what is connected.
      const tools = registry([{ platform: "ios", id: "SIM-1" }], offered);
      const installer = makeDeviceInstaller(tools, { deviceId: NAMED, allowProvisioningUpdates: false });
      const android = await installer.install("/p", "/p/Builds/android/Game.apk", "android", "run-1");
      const ios = await installer.install("/p", "/p/Builds/ios", "ios", "run-2");
      expect(tools.asked).toHaveLength(2);
      expect(tools.asked[0]).not.toHaveProperty("deviceId");
      expect(tools.asked[1]).not.toHaveProperty("deviceId");
      for (const answer of [android, ios]) {
        expect(answer.note).toContain(`CAMPAIGN_DEVICE_ID ${NAMED} was not among`);
      }
    }
  });

  it("an iOS device named by its hardware UDID is that platform's, and nothing is noted on the other", async () => {
    const tools = registry([{ platform: "ios", id: "CORE-ID", udid: NAMED }]);
    const installer = makeDeviceInstaller(tools, { deviceId: NAMED, allowProvisioningUpdates: false });
    const android = await installer.install("/p", "/p/Builds/android/Game.apk", "android", "run-1");
    const ios = await installer.install("/p", "/p/Builds/ios", "ios", "run-2");
    expect(tools.asked[0]).not.toHaveProperty("deviceId");
    expect(tools.asked[1]).toMatchObject({ deviceId: NAMED });
    expect(android.note).toBeUndefined();
    expect(ios.note).toBeUndefined();
  });

  it("asks for provisioning updates only when the setting is on", async () => {
    const tools = registry();
    await makeDeviceInstaller(tools, { allowProvisioningUpdates: true }).install("/p", "/p/Builds/ios", "ios", "run-1");
    expect(tools.asked[0]).toMatchObject({ allowProvisioningUpdates: true });
    expect(tools.asked[0]).not.toHaveProperty("uninstallExisting");
  });

  it("says the tool is not offered instead of calling anything", async () => {
    const tools = registry([], []);
    const answer = await makeDeviceInstaller(tools).install("/p", "/p/Builds/android/Game.apk", "android", "run-1");
    expect(answer.unavailable).toBe(true);
    expect(answer.content).toContain("unity_install_player is not offered");
    expect(tools.asked).toEqual([]);
  });

  it("a worker's own call keeps to the same limits, and is told what was left out", async () => {
    const tools = registry();
    makeDeviceInstaller(tools, { deviceId: NAMED, allowProvisioningUpdates: false });
    const worker = (input: Record<string, unknown>) => tools.get("unity_install_player")!.execute(input);
    const result = await worker({ platform: "android", deviceId: "SOMEONES-PHONE", uninstallExisting: true, allowProvisioningUpdates: true });
    expect(tools.asked[0]).toEqual({ platform: "android" });
    expect(String(result.content)).toContain("not passed");
    expect(String(result.content)).toContain("CAMPAIGN_DEVICE_ID");
    // An emulator is nobody's phone, and the named device is the owner's.
    await worker({ deviceId: "emulator-5554" });
    await worker({ deviceId: NAMED, watchSeconds: 10 });
    expect(tools.asked[1]).toEqual({ deviceId: "emulator-5554" });
    expect(tools.asked[2]).toEqual({ deviceId: NAMED, watchSeconds: 10 });
  });

  it("passes a deviceId only when it is the named one or an emulator, whatever its type", async () => {
    const tools = registry();
    makeDeviceInstaller(tools);
    const worker = (input: Record<string, unknown>) => tools.get("unity_install_player")!.execute(input);
    await worker({ deviceId: 12345 });
    await worker({ deviceId: ["SOMEONES-PHONE"] });
    await worker({ deviceId: null });
    expect(tools.asked).toEqual([{}, {}, {}]);
  });

  it("asks for a simulator export only of a builder that offers one", async () => {
    const asked: Array<[string, Record<string, unknown>]> = [];
    const builder = (properties: Record<string, unknown>) => ({
      getAvailableToolNames: () => ["unity_build_player"],
      get: (name: string) => (name === "unity_build_player" ? { inputSchema: { type: "object", properties } } : undefined),
      execute: async (name: string, input: Record<string, unknown>) => {
        asked.push([name, input]);
        return { content: "built" };
      },
    });
    const readBuild = (result: { content?: unknown }) => ({ ran: true, ok: true, detail: String(result.content) });

    const older = makeDeviceInstaller(builder({ target: {} }), {}, readBuild).simulatorExport!("/p");
    expect(older).toMatchObject({ unavailable: expect.stringContaining("no iosSdk option") });
    expect(asked).toEqual([]);

    const current = makeDeviceInstaller(builder({ target: {}, iosSdk: {} }), {}, readBuild).simulatorExport!("/p");
    if ("unavailable" in current) throw new Error(current.unavailable);
    expect(await current.build("run-3")).toMatchObject({ detail: "built" });
    expect(asked).toEqual([["unity_build_player", { target: "ios", iosSdk: "simulator", evidenceRunId: "run-3" }]]);
  });

  it("holds on the daemon's own registry: what a worker executes is what was limited", async () => {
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
    makeDeviceInstaller(tools);
    await tools.execute("unity_install_player", { deviceId: "SOMEONES-PHONE", uninstallExisting: true }, { projectPath: "/p", workingDirectory: "/p", readOnly: false } as never);
    expect(asked).toEqual([{}]);
  });
});

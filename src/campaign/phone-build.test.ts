/**
 * Which phone platform is chosen for a design that names none, and what the
 * worker and the reader are told about that build. The route through the
 * campaign is in campaign-manager.test.ts.
 */
import { describe, expect, it } from "vitest";
import { deviceArtifactsOf, deviceDefectClause, deviceReportLines, runDeviceStage } from "./device-run.js";
import { refusedTargets } from "./gdd-platform.js";
import { phoneCandidates, withPhoneBuild } from "./phone-build.js";
import type { PlayerBuildEvidence } from "./types.js";

const PHONE = "A tide-pool sorting game for tablets.";

describe("the phone platform of a design that names none", () => {
  it("is ios on macOS and android elsewhere, the other one second", () => {
    expect(phoneCandidates(PHONE, "darwin")).toEqual(["ios", "android"]);
    expect(phoneCandidates(PHONE, "win32")).toEqual(["android", "ios"]);
    expect(phoneCandidates(PHONE, "linux")).toEqual(["android", "ios"]);
  });

  it("is never one the document refuses", () => {
    expect(refusedTargets(`${PHONE} No iOS version.`)).toEqual(["ios"]);
    expect(phoneCandidates(`${PHONE} No iOS version.`, "darwin")).toEqual(["android"]);
    expect(phoneCandidates(`${PHONE} Not on Android.`, "linux")).toEqual(["ios"]);
  });

  it("is not built when nothing could try it, or when the project's build did not prove", async () => {
    const context = {
      gddText: PHONE,
      projectRoot: "/p",
      installer: undefined,
      build: async () => { throw new Error("not to be built"); },
      ticketed: async () => { throw new Error("not to be asked"); },
    };
    const proven: PlayerBuildEvidence = { ran: true, ok: true, target: "StandaloneOSX", artifactPath: "/p/Game.app" };
    expect(await withPhoneBuild(proven, context)).toBe(proven);
    const broken: PlayerBuildEvidence = { ran: true, ok: false, reasons: ["CS0103"] };
    const installer = { namesADevice: false, install: async () => ({ content: "" }) };
    expect(await withPhoneBuild(broken, { ...context, installer })).toBe(broken);
  });
});

/** A bare "build again" would build the project's own target, not the phone one. */
describe("a device run of the chosen phone build", () => {
  const run = async (platform: "android" | "ios", iosSdk: string | undefined, verdict: Record<string, unknown>) => {
    const artifactPath = platform === "ios" ? "/p/Builds/ios-simulator" : "/p/Builds/android/Game.apk";
    const build: PlayerBuildEvidence = {
      ran: true, ok: true, target: "StandaloneOSX", artifactPath: "/p/Game.app",
      artifacts: [{ target: platform, artifactPath, ...(iosSdk ? { iosSdk } : {}) }],
      phoneBuild: { platform, outcome: "built" },
    };
    return runDeviceStage({
      projectRoot: "/p",
      installer: {
        namesADevice: false,
        install: async () => ({ content: `\`\`\`json\n${JSON.stringify(verdict)}\n\`\`\`` }),
      },
      artifacts: deviceArtifactsOf(PHONE, build),
      ticketed: async (_binding, dispatch) => (await dispatch("run-1")).value,
    });
  };
  const crashed = { installed: true, launched: true, stillRunning: false };
  const absent = { installed: false, launched: false, reasons: ["nothing is booted."] };

  it("names the platform to rebuild when it crashes", async () => {
    expect(deviceDefectClause(await run("android", undefined, crashed))).toContain('unity_build_player (target "android")');
    expect(deviceDefectClause(await run("ios", "simulator", crashed))).toContain('unity_build_player (target "ios", iosSdk "simulator")');
  });

  it("says how to try a simulator export as one", async () => {
    const [line] = deviceReportLines(PHONE, await run("ios", "simulator", absent));
    expect(line).toContain("choose a simulator and press Run");
    expect(line).not.toContain("Device-SDK export");
  });
});

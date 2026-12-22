/**
 * Reading what unity_install_player answered, and choosing what to hand it.
 */
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { looksLikePlayer, parsePlayerBuildOutput } from "../core/bootstrap-stages/stage-runtime.js";
import {
  deviceArtifactsOf, deviceDefectClause, deviceReportLines, installBinding, readInstall, runDeviceStage, type DeviceInstaller, type SimulatorExport,
} from "./device-run.js";
import type { EvidenceDecision, ProducerEvidence } from "./producer-evidence.js";

const dirs: string[] = [];
const tmp = (): string => {
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "device-run-")));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** The folder unity_build_player leaves for iOS. */
function xcodeExport(root: string): string {
  const out = join(root, "Builds", "ios");
  mkdirSync(join(out, "Unity-iPhone.xcodeproj"), { recursive: true });
  writeFileSync(join(out, "Unity-iPhone.xcodeproj", "project.pbxproj"), "SDKROOT = iphoneos;\n");
  mkdirSync(join(out, "Data"), { recursive: true });
  writeFileSync(join(out, "Data", "globalgamemanagers"), Buffer.alloc(8 * 1024, 1));
  return out;
}

const installer = (namesADevice: boolean): DeviceInstaller => ({ namesADevice, install: async () => ({ content: "" }) });
const admittedSaying = (payload: Record<string, unknown>): EvidenceDecision => ({ admitted: true, recordSha256: "a".repeat(64), record: { payload } as unknown as ProducerEvidence });
const admitted = admittedSaying({ ok: true, installed: true, launched: true, stillRunning: true });
const refused = (refusal: "ARTIFACT_MISMATCH" | "SOURCE_DIRTY"): EvidenceDecision => ({ admitted: false, refusal, detail: "invented" });
const verdict = (over: Record<string, unknown>): string =>
  `PLAYER\n\n\`\`\`json\n${JSON.stringify({
    ok: true, installed: true, launched: true, stillRunning: true, crashLines: [], exceptionLines: [], reasons: [], watchSeconds: 30,
    screenshotPath: null, target: { kind: "simulator", name: "iPhone 16", id: "ABCD" }, ...over,
  })}\n\`\`\``;

describe("what goes on a device", () => {
  it("an iOS export is a proven player and the iOS artifact of a handheld design", () => {
    const out = xcodeExport(tmp());
    expect(looksLikePlayer(out, "darwin")).toBe(true);
    const build = { ran: true, ok: true, target: "iOS", artifactPath: out };
    expect(deviceArtifactsOf("Ships on iOS.", build)).toEqual([{ platform: "ios", artifactPath: out }]);
  });

  it("nothing for a desktop design, a failed build or a desktop artifact", () => {
    const apk = { ran: true, ok: true, target: "Android", artifactPath: "/b/Game.apk" };
    expect(deviceArtifactsOf("Ships on Windows.", apk)).toEqual([]);
    expect(deviceArtifactsOf("Ships on Android.", { ...apk, ok: false })).toEqual([]);
    expect(deviceArtifactsOf("Ships on Android.", { ran: true, ok: true, target: "StandaloneOSX", artifactPath: "/b/Game.app" })).toEqual([]);
    expect(deviceArtifactsOf("Ships on Android and iOS.", {
      ran: true, ok: true, artifacts: [{ target: "Android", artifactPath: "/b/Game.apk" }, { target: "iOS", artifactPath: "/b/ios" }],
    }).map((a) => a.platform)).toEqual(["android", "ios"]);
  });

  it("takes each build that was proven, whatever the first platform's build did", () => {
    const artifacts = [{ target: "android", artifactPath: "/b/Game.apk" }];
    for (const build of [
      { ran: true, ok: false, target: "StandaloneWindows64", artifacts },
      { ran: false, detail: "the player-build receipt was refused", artifacts },
    ]) {
      expect(deviceArtifactsOf("Ships on Windows and Android.", build)).toEqual([{ platform: "android", artifactPath: "/b/Game.apk" }]);
    }
  });

  it("says the stage did not run when there is no record of it, not that nothing was built", () => {
    const [line] = deviceReportLines("Ships on Android.", undefined);
    expect(line).toContain("NOT TRIED ON A DEVICE: the device stage did not run");
    expect(line).not.toContain("no proven");
  });

  it("admits a physical device only when one was named, and lets an Xcode export change while it is built", () => {
    const out = xcodeExport(tmp());
    expect(installBinding(installer(false), "ios", out)).toMatchObject({ medium: ["emulator", "simulator"], artifactBuiltInPlace: true, processOwned: false });
    expect(installBinding(installer(true), "android", "/b/Game.apk")).toMatchObject({ medium: ["emulator", "simulator", "device"], artifactBuiltInPlace: false });
  });
});

describe("what the answer is taken to mean", () => {
  const read = (content: string, decision: EvidenceDecision | undefined, root = tmp()) =>
    readInstall(root, "ios", join(root, "Builds", "ios"), { content, receipt: "r" }, decision);

  it("a crash is a defect even when the receipt was refused for the tree", () => {
    expect(read(verdict({ ok: false, stillRunning: false }), refused("SOURCE_DIRTY")).status).toBe("defect");
  });

  it("a record about other bytes is neither a pass nor a crash", () => {
    expect(read(verdict({ ok: false, stillRunning: false }), refused("ARTIFACT_MISMATCH")).status).toBe("unverified");
  });

  it("a pass needs an admitted receipt and an app still running", () => {
    expect(read(verdict({}), admitted).status).toBe("ran");
    expect(read(verdict({}), undefined).status).toBe("unverified");
    expect(read(verdict({ ok: false, stillRunning: null, reasons: ["could not be measured."] }), admitted))
      .toMatchObject({ status: "unverified", detail: "could not be measured." });
  });

  it("a pass is what the admitted record says, not the text beside it", () => {
    expect(read(verdict({}), admittedSaying({ ok: false, stillRunning: true })).status).toBe("unverified");
    expect(read(verdict({}), admittedSaying({ ok: true, stillRunning: null })).status).toBe("unverified");
  });

  it("a refusal before anything was measured is not tried, in the producer's words", () => {
    const run = read("Error: no build at /p/Builds/ios: run unity_build_player first.", undefined);
    expect(run).toMatchObject({ status: "not-tried", detail: "no build at /p/Builds/ios: run unity_build_player first." });
  });

  it("says why a Device-SDK export was not tried on a simulator and how to try it", () => {
    const root = tmp();
    const out = xcodeExport(root);
    const why = "this build is for the Device SDK and iPhone 16 is a simulator: set Player Settings > iOS > Target SDK to Simulator SDK and rebuild.";
    const run = readInstall(root, "ios", out, { content: verdict({ ok: false, installed: false, launched: false, reasons: [why] }) }, undefined);
    const [line] = deviceReportLines("Ships on iOS.", [run]);
    expect(line).toContain("NOT TRIED ON A DEVICE (ios): this build is for the Device SDK");
    expect(line).toContain("CAMPAIGN_DEVICE_ID");
    expect(line).toContain("Target SDK set to Simulator SDK");
  });

  it("carries the installer's note into the delivery line", () => {
    const root = tmp();
    const note = "the device named in CAMPAIGN_DEVICE_ID R5CT90ABCDE was not among the targets listed, so it was not used";
    const run = readInstall(root, "ios", join(root, "Builds", "ios"), { content: verdict({}), receipt: "r", note }, admitted);
    expect(deviceReportLines("Ships on iOS.", [run])[0]).toContain(note);
  });

  it("a desktop or web design that only mentions a phone is untouched", () => {
    const apk = { ran: true, ok: true, target: "Android", artifactPath: "/b/Game.apk" };
    for (const gdd of [
      "Platform: Windows. There is no mobile version.",
      "Ships on Windows. The hero answers ringing phones.",
      "A WebGL game in the web browser. Not for tablets.",
      "A desktop puzzle game. Not for phones.",
    ]) {
      expect(deviceReportLines(gdd, []), gdd).toEqual([]);
      expect(deviceArtifactsOf(gdd, apk), gdd).toEqual([]);
    }
  });

  it("a design that asks for a phone or tablet build still hears that it was not tried", () => {
    for (const gdd of [
      "A mobile puzzle game.",
      "Played on phones.",
      "Ships on Windows and mobile.",
      "Platforms: PC, tablets.",
      "Ships on Windows. A mobile version follows.",
    ]) {
      expect(deviceReportLines(gdd, [])[0], gdd).toContain("NOT TRIED ON A DEVICE");
    }
  });

  it("caps the device's log lines and takes a screenshot only from inside the project", () => {
    const root = tmp();
    const outside = join(tmp(), "screen.png");
    writeFileSync(outside, "png");
    const run = read(verdict({ ok: false, exceptionLines: [`Exception: a\u0007 ${"x".repeat(900)}`], screenshotPath: outside }), admitted, root);
    expect(run.screenshot).toBeUndefined();
    expect(run.lines![0]!.length).toBeLessThanOrEqual(300);
    expect(run.lines![0]).not.toContain("\u0007");
  });

  it("a handheld design with nothing to install says so; a desktop one says nothing", () => {
    expect(deviceReportLines("Ships on Android.", [])[0]).toContain("NOT TRIED ON A DEVICE");
    expect(deviceReportLines("Ships on Windows.", undefined)).toEqual([]);
  });
});

/**
 * A Device-SDK export cannot run on a simulator. The delivered build stays as
 * it is; the trial asks for a simulator export of its own.
 */
describe("an iOS export the simulator will not take", () => {
  const WHY = 'this build is for the Device SDK and iPhone 16 is a simulator: build again with unity_build_player iosSdk "simulator" (Simulator SDK).';
  const refusal = verdict({ ok: false, installed: false, launched: false, stillRunning: null, reasons: [WHY] });

  /** The stage on one iOS export; `answers` are what each install says, in order. */
  async function stage(
    source: SimulatorExport | undefined,
    answers: string[] = [refusal, verdict({})],
    opts: { buildDecision?: EvidenceDecision; iosSdk?: string } = {},
  ) {
    const root = tmp();
    const delivered = xcodeExport(root);
    const installed: string[] = [];
    const asked: string[] = [];
    const runs = await runDeviceStage({
      projectRoot: root,
      installer: {
        namesADevice: false,
        install: async (_root, artifactPath) => {
          installed.push(artifactPath);
          return { content: answers[installed.length - 1]!, receipt: "r" };
        },
        ...(source === undefined ? {} : { simulatorExport: () => source }),
      },
      artifacts: deviceArtifactsOf("Ships on iOS.", {
        ran: true, ok: true, target: "ios", artifactPath: delivered, ...(opts.iosSdk === undefined ? {} : { iosSdk: opts.iosSdk }),
      }),
      ticketed: async (binding, run, onDecision) => {
        asked.push(binding.kind);
        const { value } = await run(`run-${asked.length}`);
        onDecision(binding.kind === "player-build" ? (opts.buildDecision ?? admitted) : admitted);
        return value;
      },
    });
    return { runs, installed, asked, delivered };
  }

  const exportAt = (artifactPath: string): SimulatorExport => ({ build: async () => ({ ran: true, ok: true, target: "iOS", artifactPath }) });

  it("is tried as a simulator export under its own build ticket, and the line says which ran", async () => {
    const out = "/p/Builds/ios-simulator";
    const { runs, installed, asked, delivered } = await stage(exportAt(out));
    expect(installed).toEqual([delivered, out]);
    expect(asked).toEqual(["player-install", "player-build", "player-install"]);
    expect(runs).toMatchObject([{ status: "ran", artifactPath: out, onSimulatorExport: true }]);
    const [line] = deviceReportLines("Ships on iOS.", runs);
    expect(line).toContain("ON A DEVICE (ios): installed and ran");
    expect(line).toContain(`a simulator export built for this trial (${out}), not the delivered build (${delivered})`);
  });

  it("a crash in it goes back into work, saying how that build is made", async () => {
    const crashed = verdict({ ok: false, stillRunning: false, crashLines: ["Terminating app"] });
    const { runs } = await stage(exportAt("/p/Builds/ios-simulator"), [refusal, crashed]);
    expect(runs).toMatchObject([{ status: "defect" }]);
    expect(deviceDefectClause(runs)).toContain('iosSdk "simulator"');
  });

  it("a Strada.Core too old to export for it leaves the delivered run, with the producer's words", async () => {
    const said = "the build result does not state the iOS SDK: the Strada.Core in this project is too old to know -stradaIosSdk. Update Strada.Core.";
    const old: SimulatorExport = {
      build: async () => ({ ran: true, ok: false, target: "iOS", artifactPath: "/p/Builds/ios-simulator", reasons: [said] }),
    };
    const { runs, installed, delivered } = await stage(old);
    expect(installed).toEqual([delivered]);
    expect(runs).toMatchObject([{ status: "not-tried", artifactPath: delivered }]);
    const [line] = deviceReportLines("Ships on iOS.", runs);
    expect(line).toContain("NOT TRIED ON A DEVICE (ios): this build is for the Device SDK");
    expect(line).toContain("Update Strada.Core");
  });

  it("an export whose build receipt is missing or refused is not installed", async () => {
    for (const refusalCode of ["EVIDENCE_MISSING", "SOURCE_DIRTY"] as const) {
      const { runs, installed, delivered } = await stage(exportAt("/p/Builds/ios-simulator"), undefined, {
        buildDecision: { admitted: false, refusal: refusalCode, detail: "invented" },
      });
      expect(installed).toEqual([delivered]);
      expect(runs[0]!.status).toBe("not-tried");
      expect(runs[0]!.note).toContain(refusalCode);
    }
  });

  it("builds nothing more when the delivered build already states the Simulator SDK", async () => {
    const built = parsePlayerBuildOutput('```json\n{"ok":true,"result":{"target":"ios","iosSdk":"simulator"},"artifact":null}\n```');
    expect(built.iosSdk).toBe("simulator");
    const { asked } = await stage(exportAt("/x"), [refusal], { iosSdk: built.iosSdk });
    expect(asked).toEqual(["player-install"]);
  });

  it("a server whose builder has no such option is named in the line", async () => {
    const { runs, asked } = await stage({ unavailable: "unity_build_player offered here has no iosSdk option (update Strada.MCP)" });
    expect(asked).toEqual(["player-install"]);
    expect(deviceReportLines("Ships on iOS.", runs)[0]).toContain("no iosSdk option (update Strada.MCP)");
  });

  it("no export is asked for when the refusal came from a phone, or from no target at all", async () => {
    for (const target of [{ kind: "device", name: "Phone", id: "P1" }, null]) {
      const { asked } = await stage(exportAt("/x"), [verdict({ ok: false, installed: false, launched: false, reasons: ["locked."], target })]);
      expect(asked).toEqual(["player-install"]);
    }
  });
});

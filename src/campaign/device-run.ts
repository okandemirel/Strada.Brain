/**
 * The device stage: a handheld design's proven build, put on an emulator, a
 * simulator or the device the owner named (unity_install_player), launched and
 * watched.
 *
 * Two answers only, and one of them is a refusal to answer. A crash, an
 * exception or an app that quit is a defect of the GAME and goes back into
 * work. Everything the run could not reach (no target, a locked phone, no
 * signing identity, the wrong iOS SDK, a server without the tool) is a missing
 * MEANS: the delivery says the game was not tried, why, and how to try it, and
 * it is never reported as tried. What was measured, and what each word means,
 * is the producer's: its verdict and its receipt are read, its rules are not
 * repeated here.
 *
 * An iOS export a simulator would not take is tried once more as a simulator
 * export (unity_build_player iosSdk "simulator"), which the producer writes
 * beside the delivered build and never over it.
 */

import { existsSync, realpathSync, statSync } from "node:fs";
import { relative } from "node:path";
import { isAtOrInside } from "../common/path-containment.js";
import { sanitizeSecrets } from "../security/secret-sanitizer.js";
import { asksForMobile, MOBILE_TARGETS, targetOfBuild } from "./gdd-platform.js";
import type { EvidenceDecision, EvidenceKind, EvidenceMedium } from "./producer-evidence.js";
import type { PlayerBuildEvidence } from "./types.js";

export type MobilePlatform = "android" | "ios";

/** Where unity_install_player writes its screenshots, under Recordings/. */
export const DEVICE_CAPTURE_DIR = "device-install";

/** What the server answered to one install. `unavailable`: there was nothing to ask. */
export interface InstallAnswer {
  readonly content: string;
  readonly receipt?: string;
  readonly unavailable?: boolean;
  /** Something about what was asked that the delivery has to say. */
  readonly note?: string;
}

/** A simulator export of the project's iOS build, or why none can be asked for. */
export type SimulatorExport =
  | { readonly unavailable: string }
  | { build(evidenceRunId: string): Promise<PlayerBuildEvidence> };

export interface DeviceInstaller {
  /** The owner named a physical device: only then may its receipt be admitted. */
  readonly namesADevice: boolean;
  install(projectRoot: string, artifactPath: string, platform: MobilePlatform, evidenceRunId: string): Promise<InstallAnswer>;
  simulatorExport?(projectRoot: string): SimulatorExport;
}

export interface DeviceRunEvidence {
  readonly platform: MobilePlatform;
  readonly artifactPath: string;
  /** `unverified`: it was launched, and whether it stayed up and clean is not known. */
  readonly status: "ran" | "defect" | "unverified" | "not-tried";
  readonly detail: string;
  /** Emulator, simulator or device, with its name and id. */
  readonly target?: string;
  /** The producer's word for what the target is. */
  readonly targetKind?: string;
  /** What ran is a simulator export built for this trial, not the delivered build. */
  readonly onSimulatorExport?: boolean;
  /** The campaign chose this platform and built it beside the project's own build (phone-build.ts). */
  readonly chosenPlatform?: true;
  /** The build installed was made as a simulator export. */
  readonly simulatorSdk?: true;
  readonly watchedSeconds?: number;
  /** Relative to the project root. */
  readonly screenshot?: string;
  /** The crash and exception lines, for the work that fixes them. */
  readonly lines?: readonly string[];
  /** What else the reader has to know about this run. */
  readonly note?: string;
}

export interface MobileArtifact {
  readonly platform: MobilePlatform;
  readonly artifactPath: string;
  /** The builder stated this is already a Simulator-SDK export: there is no other one to make. */
  readonly simulatorSdk?: true;
  readonly chosenPlatform?: true;
}

/** The mobile artifacts a handheld design's proven build left, one per platform. */
export function deviceArtifactsOf(
  gddText: string | undefined,
  build: PlayerBuildEvidence | undefined,
): MobileArtifact[] {
  if (!asksForMobile(gddText) || build === undefined) return [];
  // Each listed artifact was proven on its own, whatever the first platform's
  // build did; the single artifactPath is only as good as the build's verdict.
  const built = build.artifacts?.length
    ? build.artifacts
    : build.ran === true && build.ok === true && build.artifactPath
      ? [{ target: build.target, artifactPath: build.artifactPath, iosSdk: build.iosSdk }]
      : [];
  const byPlatform = new Map<MobilePlatform, MobileArtifact>();
  for (const { target, artifactPath, iosSdk } of built) {
    const platform = (targetOfBuild(target) ?? targetOfBuild(artifactPath)) as MobilePlatform | undefined;
    if (platform === undefined || !MOBILE_TARGETS.has(platform) || byPlatform.has(platform)) continue;
    const chosen = build.phoneBuild?.outcome === "built" && build.phoneBuild.platform === platform;
    byPlatform.set(platform, {
      platform,
      artifactPath,
      ...(iosSdk === "simulator" ? { simulatorSdk: true as const } : {}),
      ...(chosen ? { chosenPlatform: true as const } : {}),
    });
  }
  return [...byPlatform.values()];
}

/** The ticket one install is dispatched under. */
export function installBinding(
  installer: DeviceInstaller,
  platform: MobilePlatform,
  artifactPath: string,
): {
  kind: EvidenceKind;
  medium: readonly EvidenceMedium[];
  target: MobilePlatform;
  artifactPath: string;
  processOwned: boolean;
  artifactBuiltInPlace: boolean;
} {
  return {
    kind: "player-install",
    medium: installer.namesADevice ? ["emulator", "simulator", "device"] : ["emulator", "simulator"],
    target: platform,
    artifactPath,
    processOwned: false,
    // An Xcode project is BUILT by the run that installs it, so its folder may
    // not be byte-identical afterwards. The producer measured it before the
    // run, and that digest is still held against the ticket's.
    artifactBuiltInPlace: platform === "ios" && !/\.(?:app|ipa)\/?$/i.test(artifactPath) && isDirectory(artifactPath),
  };
}

function isDirectory(path: string): boolean {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

export interface DeviceStage {
  readonly projectRoot: string;
  readonly installer: DeviceInstaller;
  readonly artifacts: readonly MobileArtifact[];
  readonly ticketed: <T>(
    binding: ReturnType<typeof installBinding> | { kind: "player-build"; medium: "builder"; target: "ios" },
    run: (runId: string) => Promise<{ value: T; receipt?: string }>,
    onDecision: (decision: EvidenceDecision) => void,
  ) => Promise<T>;
}

/** The stage: each artifact installed under its own ticket, one after the other. */
export async function runDeviceStage(params: DeviceStage): Promise<DeviceRunEvidence[]> {
  const runs: DeviceRunEvidence[] = [];
  for (const { platform, artifactPath, simulatorSdk, chosenPlatform } of params.artifacts) {
    const installed = await installOne(params, platform, artifactPath);
    const run = {
      ...installed,
      ...(simulatorSdk ? { simulatorSdk } : {}),
      ...(chosenPlatform ? { chosenPlatform } : {}),
    };
    const refusedBySimulator = platform === "ios" && !simulatorSdk && run.status === "not-tried" && run.targetKind === "simulator";
    runs.push(refusedBySimulator ? await onSimulatorExport(params, run) : run);
  }
  return runs;
}

export const withReceipt = <T extends { readonly receipt?: string }>(value: T): { value: T; receipt?: string } =>
  ({ value, ...(value.receipt === undefined ? {} : { receipt: value.receipt }) });

const why = (err: unknown): string => oneLine(err instanceof Error ? err.message : String(err));

async function installOne(params: DeviceStage, platform: MobilePlatform, artifactPath: string): Promise<DeviceRunEvidence> {
  let decision: EvidenceDecision | undefined;
  try {
    const answer = await params.ticketed(
      installBinding(params.installer, platform, artifactPath),
      async (runId) => withReceipt(await params.installer.install(params.projectRoot, artifactPath, platform, runId)),
      (d) => {
        decision = d;
      },
    );
    return readInstall(params.projectRoot, platform, artifactPath, answer, decision);
  } catch (err) {
    return { platform, artifactPath, status: "not-tried", detail: `the install could not be carried out: ${why(err)}` };
  }
}

/**
 * The simulator was there and the delivered export did not get onto it: build
 * one for the simulator and try that. When none can be made, the first run
 * stands and says why.
 */
async function onSimulatorExport(params: DeviceStage, delivered: DeviceRunEvidence): Promise<DeviceRunEvidence> {
  const without = (reason: string): DeviceRunEvidence => ({ ...delivered, note: noted(delivered.note, reason) });
  const source = params.installer.simulatorExport?.(params.projectRoot);
  if (source === undefined) return delivered;
  if ("unavailable" in source) return without(source.unavailable);
  let decision: EvidenceDecision | undefined;
  let built: PlayerBuildEvidence;
  try {
    built = await params.ticketed(
      { kind: "player-build", medium: "builder", target: "ios" },
      async (runId) => withReceipt(await source.build(runId)),
      (d) => {
        decision = d;
      },
    );
  } catch (err) {
    return without(`a simulator export could not be made: ${why(err)}`);
  }
  // A build with no receipt is refused too: whatever an earlier run left in the folder would be reported as tried.
  const refused = decision?.admitted === false
    ? `its build receipt was refused (${decision.refusal}: ${decision.detail})`
    : undefined;
  if (refused !== undefined || built.ok !== true || !built.artifactPath) {
    const said = refused ?? (built.reasons?.join("; ") || built.detail || "it named no artifact");
    return without(`a simulator export was asked of unity_build_player and not made: ${oneLine(said, 600)}`);
  }
  const again = await installOne(params, "ios", built.artifactPath);
  const which = `this was a simulator export built for this trial (${built.artifactPath}), not the delivered build (${delivered.artifactPath})`;
  return { ...again, onSimulatorExport: true, note: noted(again.note, which) };
}

const noted = (before: string | undefined, more: string): string => (before === undefined ? more : `${before}; ${more}`);

/** The producer's own JSON verdict, out of the tool's answer. */
interface ProducerVerdict {
  readonly ok?: unknown;
  readonly installed?: unknown;
  readonly launched?: unknown;
  readonly stillRunning?: unknown;
  readonly crashLines?: unknown;
  readonly exceptionLines?: unknown;
  readonly reasons?: unknown;
  readonly watchSeconds?: unknown;
  readonly screenshotPath?: unknown;
  readonly target?: { readonly kind?: unknown; readonly name?: unknown; readonly id?: unknown } | null;
}

function parseVerdict(content: string): ProducerVerdict | undefined {
  for (const match of content.matchAll(/```json\s*\n([\s\S]*?)\n```/g)) {
    try {
      const parsed = JSON.parse(match[1]!) as ProducerVerdict;
      if (typeof parsed?.installed === "boolean" && typeof parsed.launched === "boolean") return parsed;
    } catch {
      /* not this block */
    }
  }
  return undefined;
}

/** Device log text goes into a report and a worker's prompt: one capped line each. */
export function oneLine(text: string, max = 300): string {
  return sanitizeSecrets(text.replace(/[\u0000-\u001f\u007f]+/g, " ").trim()).slice(0, max);
}

const strings = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((v): v is string => typeof v === "string" && v.trim() !== "") : [];

export function readInstall(
  projectRoot: string,
  platform: MobilePlatform,
  artifactPath: string,
  answer: InstallAnswer,
  decision: EvidenceDecision | undefined,
): DeviceRunEvidence {
  const base = { platform, artifactPath, ...(answer.note === undefined ? {} : { note: answer.note }) };
  const verdict = answer.unavailable ? undefined : parseVerdict(answer.content);
  if (verdict === undefined) {
    const said = oneLine(answer.content.replace(/^Error:\s*/, ""), 600);
    return { ...base, status: "not-tried", detail: said || "unity_install_player answered nothing" };
  }
  const target = verdict.target
    ? oneLine(`${String(verdict.target.kind)} ${String(verdict.target.name)} (${String(verdict.target.id)})`, 160)
    : undefined;
  const on = verdict.target ? { target: target!, targetKind: String(verdict.target.kind) } : {};
  const screenshot = screenshotIn(projectRoot, verdict.screenshotPath);
  const seen = {
    ...base,
    ...on,
    ...(screenshot === undefined ? {} : { screenshot }),
    ...(typeof verdict.watchSeconds === "number" ? { watchedSeconds: verdict.watchSeconds } : {}),
  };
  const reasons = oneLine(strings(verdict.reasons).join("; "), 600);
  if (verdict.installed !== true || verdict.launched !== true) {
    return { ...base, ...on, status: "not-tried", detail: reasons || "the app was not launched" };
  }
  const crash = strings(verdict.crashLines);
  const exception = strings(verdict.exceptionLines);
  // What the admitted record itself says: a pass is read from it, not from the text beside it.
  const stamped = decision?.admitted === true ? decision.record.payload : undefined;
  // A FAILURE needs no receipt to be believed; only a pass does. The one
  // exception is a record about other bytes than the ones built.
  const otherBytes = decision?.admitted === false && decision.refusal === "ARTIFACT_MISMATCH";
  if (!otherBytes && (verdict.stillRunning === false || crash.length > 0 || exception.length > 0)) {
    const what = [
      ...(verdict.stillRunning === false ? ["the app was no longer running when the watch ended"] : []),
      ...(crash.length > 0 ? [`${crash.length} crash line(s) in its log`] : []),
      ...(exception.length > 0 ? [`${exception.length} exception line(s) in its log`] : []),
    ].join(", ");
    return { ...seen, status: "defect", detail: what, lines: [...crash, ...exception].slice(0, 10).map((l) => oneLine(l)) };
  }
  if (decision?.admitted !== true) {
    const why = decision === undefined ? "no receipt was judged" : `${decision.refusal}: ${decision.detail}`;
    return { ...seen, status: "unverified", detail: oneLine(`its receipt was not admitted (${why})${reasons ? `; ${reasons}` : ""}`, 600) };
  }
  if (verdict.ok !== true || stamped?.["ok"] !== true || stamped["stillRunning"] !== true) {
    return { ...seen, status: "unverified", detail: reasons || "the producer did not call the run ok" };
  }
  return { ...seen, status: "ran", detail: "it was still running, with no crash or exception line" };
}

/** The screenshot's project-relative path, when it is a file inside the project. */
function screenshotIn(projectRoot: string, path: unknown): string | undefined {
  if (typeof path !== "string" || !existsSync(path)) return undefined;
  try {
    const root = realpathSync.native(projectRoot);
    const real = realpathSync.native(path);
    return isAtOrInside(root, real) ? relative(root, real).replace(/\\/g, "/") : undefined;
  } catch {
    return undefined;
  }
}

/** The step or command that would try this build, when the campaign could not. */
function howToTry(run: DeviceRunEvidence): string {
  if (run.platform === "android") {
    const install = /\.apk$/i.test(run.artifactPath)
      ? `\`adb install -r "${run.artifactPath}"\``
      : `unity_install_player with artifactPath "${run.artifactPath}"`;
    return `start an Android emulator (\`emulator -list-avds\`, then \`emulator -avd <name>\`) or unlock a connected phone, then run ${install} and open the app; ` +
      "to have the campaign use a phone, set CAMPAIGN_DEVICE_ID to its `adb devices` serial.";
  }
  if (run.chosenPlatform && run.simulatorSdk) {
    return `open "${run.artifactPath}/Unity-iPhone.xcodeproj" in Xcode, choose a simulator and press Run, ` +
      `or boot one and run unity_install_player with artifactPath "${run.artifactPath}".`;
  }
  const open = /\.app\/?$/i.test(run.artifactPath)
    ? `\`xcrun simctl install booted "${run.artifactPath}"\``
    : `open "${run.artifactPath}/Unity-iPhone.xcodeproj" in Xcode and press Run`;
  return `${open}; a Device-SDK export runs on a phone only (set CAMPAIGN_DEVICE_ID to its id from \`xcrun devicectl list devices\`). ` +
    'For a simulator, build with unity_build_player target "ios" iosSdk "simulator" and run unity_install_player on it ' +
    "(a Strada.MCP or Strada.Core without that option needs Player Settings > iOS > Target SDK set to Simulator SDK and a new build).";
}

/**
 * The delivery report's lines. A handheld design with nothing to install says
 * so: silence here reads as "it was tried".
 */
export function deviceReportLines(
  gddText: string | undefined,
  runs: readonly DeviceRunEvidence[] | undefined,
): string[] {
  if (!asksForMobile(gddText)) return [];
  if (runs === undefined) {
    return ["NOT TRIED ON A DEVICE: the device stage did not run for this build."];
  }
  if (runs.length === 0) {
    return ["NOT TRIED ON A DEVICE: there was no proven Android or iOS build to install."];
  }
  return runs.map((run) => {
    const note = run.note === undefined ? "" : ` Note: ${run.note}.`;
    const shot = run.screenshot === undefined ? "" : ` Screenshot: ${run.screenshot}`;
    const on = run.target === undefined ? "" : ` on ${run.target}`;
    const watched = run.watchedSeconds === undefined ? "" : ` for ${run.watchedSeconds} s`;
    switch (run.status) {
      case "ran":
        return `ON A DEVICE (${run.platform}): installed and ran${on}${watched}; ${run.detail}.${shot}${note}`;
      case "defect":
        return `ON A DEVICE (${run.platform}): FAILED${on}${watched}: ${run.detail}.${shot}${note}`;
      case "unverified":
        return `ON A DEVICE (${run.platform}): launched${on}${watched} but NOT VERIFIED: ${run.detail}.${shot}${note} To try it: ${howToTry(run)}`;
      default:
        return `NOT TRIED ON A DEVICE (${run.platform}): ${run.detail}${note} To try it: ${howToTry(run)}`;
    }
  });
}

/** One sentence per defect, for the missing proofs. No log text: these are read by word. */
export function deviceProofs(runs: readonly DeviceRunEvidence[] | undefined): string[] {
  return (runs ?? [])
    .filter((r) => r.status === "defect")
    .map((r) => `the game failed on the ${r.platform} target it was installed on: ${r.detail}`.slice(0, 220));
}

/** What the next attempt is told: the lines the device logged are its evidence. */
export function deviceDefectClause(runs: readonly DeviceRunEvidence[] | undefined): string {
  return (runs ?? [])
    .filter((r) => r.status === "defect")
    .map((r) =>
      `\nDEVICE RUN FAILED: the campaign installed the ${r.platform} build on ${r.target ?? "a device"} (unity_install_player) and ${r.detail}.` +
      (r.lines?.length ? ` Its log:\n${r.lines.map((l) => `  ${l}`).join("\n")}\n` : " ") +
      `Fix what it shows and build again with unity_build_player${rebuildArguments(r)}; ` +
      "unity_install_player runs that build the same way, and the delivery installs it again itself.",
    )
    .join("");
}

/** What unity_build_player is asked so that it rebuilds what ran, not the project's own target. */
function rebuildArguments(run: DeviceRunEvidence): string {
  if (run.onSimulatorExport || (run.chosenPlatform && run.simulatorSdk)) return ' (target "ios", iosSdk "simulator")';
  return run.chosenPlatform ? ` (target "${run.platform}")` : "";
}

/** Is this unrunnable-here build the one the device stage answers for? */
export function deviceStageAnswers(runs: readonly DeviceRunEvidence[] | undefined, targetOrArtifact: string | undefined): boolean {
  const platform = targetOfBuild(targetOrArtifact);
  return platform !== undefined && (runs ?? []).some((r) => r.platform === platform);
}

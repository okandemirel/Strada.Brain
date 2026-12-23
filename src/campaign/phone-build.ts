/**
 * The phone build of a design that asks for a phone or tablet and names no
 * system.
 *
 * The campaign built such a design with no target at all, so on a desktop
 * machine it made a desktop player and nothing ever reached a device
 * (device-run.ts). The project's own build stays as it is; beside it one phone
 * platform that can be tried on this machine is built and handed to the device
 * stage among the build's artifacts.
 *
 * Only what the producer says is read: its exit for an Editor without the
 * target's build support, the SDK its report states, its own reasons.
 */

import { oneLine, withReceipt, type DeviceInstaller, type MobilePlatform } from "./device-run.js";
import { asksForMobile, buildSatisfiesTarget, gddPlatform, refusedTargets, targetOfBuild, type BuildTarget } from "./gdd-platform.js";
import type { EvidenceDecision } from "./producer-evidence.js";
import type { CampaignMilestone, PhoneBuildRecord, PlayerBuildEvidence } from "./types.js";

/** `result.exitCode` of Strada.Core's player builder when the Editor has no build support for the target. */
const NO_BUILD_SUPPORT_EXIT = 23;

export interface TicketedBuild {
  /** What the campaign may credit: a refused receipt leaves a build that did not run. */
  readonly built: PlayerBuildEvidence;
  /** What the producer answered, whatever was made of its receipt. */
  readonly said: PlayerBuildEvidence;
}

/** One player build under its ticket. `dispatch` issues it; `refusalOf` reads the receiver's decision. */
export async function ticketedBuild(
  dispatch: (
    run: (runId: string) => Promise<{ value: PlayerBuildEvidence; receipt?: string }>,
    onDecision: (decision: EvidenceDecision) => void,
  ) => Promise<PlayerBuildEvidence>,
  refusalOf: (decision: EvidenceDecision | undefined) => string | undefined,
  make: (runId: string) => Promise<PlayerBuildEvidence>,
): Promise<TicketedBuild> {
  let decision: EvidenceDecision | undefined;
  let said: PlayerBuildEvidence;
  try {
    said = await dispatch(async (runId) => withReceipt(await make(runId)), (d) => { decision = d; });
  } catch (err) {
    said = { ran: false, detail: `the player build could not run (${err instanceof Error ? err.message : String(err)})` };
  }
  const refused = refusalOf(decision);
  return { said, built: refused === undefined ? said : { ran: false, detail: refused } };
}

/** The phone platforms to try, the one this machine can run first; one the document refuses is left out. */
export function phoneCandidates(gddText: string | undefined, host: NodeJS.Platform = process.platform): MobilePlatform[] {
  const order: MobilePlatform[] = host === "darwin" ? ["ios", "android"] : ["android", "ios"];
  const refused = refusedTargets(gddText);
  const left = order.filter((platform) => !refused.includes(platform));
  return left.length > 0 ? left : order;
}

/**
 * The project's own target, once a phone build has been made beside it. The
 * builder leaves the Editor on what it last built, so asking for no target
 * would from then on build the phone. Undefined until then.
 */
export function keptProjectTarget(milestones: readonly CampaignMilestone[] | undefined): BuildTarget | undefined {
  return targetOfBuild([...(milestones ?? [])].reverse().find((m) => m.projectBuildTarget !== undefined)?.projectBuildTarget);
}

export interface PhoneBuildContext {
  /** Where the project's own target is kept. */
  readonly milestone?: CampaignMilestone;
  readonly gddText: string | undefined;
  readonly projectRoot: string;
  /** Without one nothing can try a phone build, and none is made. */
  readonly installer: DeviceInstaller | undefined;
  readonly build: (target: MobilePlatform, runId: string) => Promise<PlayerBuildEvidence>;
  readonly ticketed: (target: MobilePlatform, make: (runId: string) => Promise<PlayerBuildEvidence>) => Promise<TicketedBuild>;
}

type Attempt =
  | { readonly outcome: "built"; readonly artifactPath: string; readonly iosSdk?: string }
  | { readonly outcome: "no-module" | "not-built" | "failed"; readonly why: string; readonly simulatorSdk?: true };

/** The project's build with the phone build beside it, when the design needs one. */
export async function withPhoneBuild(project: PlayerBuildEvidence, context: PhoneBuildContext): Promise<PlayerBuildEvidence> {
  const { gddText, installer } = context;
  // A project build that did not prove goes back to work as it is.
  if (installer === undefined || project.ran !== true || project.ok !== true) return project;
  if (gddPlatform(gddText).targets.length > 0 || !asksForMobile(gddText)) return project;
  const own = targetOfBuild(project.target) ?? targetOfBuild(project.artifactPath);
  if (own === "android" || own === "ios") {
    return { ...project, phoneBuild: { platform: own, outcome: "project" } };
  }
  if (context.milestone && project.target !== undefined) context.milestone.projectBuildTarget = project.target;
  const missing: string[] = [];
  const record = (rest: Omit<PhoneBuildRecord, "missing">): PhoneBuildRecord =>
    ({ ...rest, ...(missing.length > 0 ? { missing } : {}) });
  const candidates = phoneCandidates(gddText);
  for (const platform of candidates) {
    const tried = await attempt(platform, context, installer, project);
    if (tried.outcome === "no-module") {
      missing.push(`${platform}: ${tried.why}`);
      continue;
    }
    if (tried.outcome !== "built") {
      const { outcome, why, simulatorSdk } = tried;
      return { ...project, phoneBuild: record({ platform, outcome, why, ...(simulatorSdk ? { simulatorSdk } : {}) }) };
    }
    const { artifactPath, iosSdk } = tried;
    return {
      ...project,
      artifacts: [...(project.artifacts ?? []), { target: platform, artifactPath, ...(iosSdk ? { iosSdk } : {}) }],
      phoneBuild: record({ platform, outcome: "built", ...(iosSdk === "simulator" ? { simulatorSdk: true } : {}) }),
    };
  }
  return { ...project, phoneBuild: record({ platform: candidates.at(-1)!, outcome: "not-built" }) };
}

async function attempt(
  platform: MobilePlatform,
  context: PhoneBuildContext,
  installer: DeviceInstaller,
  project: PlayerBuildEvidence,
): Promise<Attempt> {
  const ordinary = () => context.ticketed(platform, (runId) => context.build(platform, runId));
  // With no device named, the campaign installs on a simulator, which refuses
  // a Device-SDK export: the simulator's is asked for at once, not after one.
  const simulator = platform === "ios" && !installer.namesADevice ? installer.simulatorExport?.(context.projectRoot) : undefined;
  if (simulator === undefined || "unavailable" in simulator) return judge(platform, await ordinary(), project);
  const asked = await context.ticketed(platform, (runId) => simulator.build(runId));
  // A failure that states no SDK was no confirmed simulator export (an older
  // Strada.Core, or a builder never reached): the ordinary build is judged.
  const { said } = asked;
  if (said.ran && said.ok !== true && said.iosSdk === undefined && said.builderExitCode !== NO_BUILD_SUPPORT_EXIT) {
    return judge(platform, await ordinary(), project);
  }
  const tried = judge(platform, asked, project);
  return tried.outcome === "built" ? tried : { ...tried, simulatorSdk: true };
}

function judge(platform: MobilePlatform, { built, said }: TicketedBuild, project: PlayerBuildEvidence): Attempt {
  // A FAILURE needs no receipt to be believed (the receiver refuses a
  // producer's non-zero exit); only a pass does.
  const failed = said.ran && said.ok !== true;
  const answer = failed ? said : built;
  const why = oneLine(answer.reasons?.slice(0, 4).join("; ") || answer.detail || "no reason recorded", 600);
  if (failed && answer.builderExitCode === NO_BUILD_SUPPORT_EXIT) return { outcome: "no-module", why };
  if (!answer.ran) return { outcome: "not-built", why };
  if (failed) return { outcome: "failed", why };
  const { artifactPath, iosSdk } = answer;
  const own = artifactPath !== undefined && !project.artifacts?.some((a) => a.artifactPath === artifactPath);
  if (!own || !buildSatisfiesTarget(platform, answer.target, artifactPath)) {
    return { outcome: "failed", why: `the build asked for ${platform} and produced ${answer.target ?? artifactPath ?? "an unnamed artifact"}` };
  }
  return { outcome: "built", artifactPath, ...(iosSdk ? { iosSdk } : {}) };
}

/** The missing proof a phone build that failed for the game's reasons is. */
export function phoneBuildProofs(build: PlayerBuildEvidence | undefined): string[] {
  const phone = build?.phoneBuild;
  if (phone?.outcome !== "failed") return [];
  return [`the design asks for a phone build and the ${phone.platform} one failed: ${phone.why}`.slice(0, 220)];
}

const howBuilt = (phone: PhoneBuildRecord): string =>
  `unity_build_player target "${phone.platform}"${phone.simulatorSdk ? ', iosSdk "simulator"' : ""}`;

/** What the next attempt is told about it. */
export function phoneBuildClause(build: PlayerBuildEvidence | undefined): string {
  const phone = build?.phoneBuild;
  if (phone?.outcome !== "failed") return "";
  return (
    `\nPHONE BUILD FAILED: the design asks for a phone or tablet and names no system, so the campaign built ${phone.platform} ` +
    `(${howBuilt(phone)}) beside the project's own build and it did not produce a runnable player: ${phone.why}. ` +
    "Fix what it names and run that build until it reports the artifact's path and size."
  );
}

/** The delivery report's lines: what the document left open and what was chosen. */
export function phoneBuildLines(build: PlayerBuildEvidence | undefined): string[] {
  const phone = build?.phoneBuild;
  if (phone === undefined) return [];
  const asks = "PHONE PLATFORM: the design asks for a phone or tablet and names no system";
  const without = phone.missing?.length
    ? ` Not built: ${phone.missing.join(" | ")}. Add the Build Support module in Unity Hub > Installs > Add modules.`
    : "";
  switch (phone.outcome) {
    case "project":
      return [`${asks}; the project's own build is already for ${phone.platform}, so that is the one.`];
    case "built":
      return [
        `${asks}, so ${phone.platform} was chosen and built beside the project's own build.` +
          (phone.simulatorSdk
            ? " It is a simulator export, not one for a phone or a store: for a phone, set CAMPAIGN_DEVICE_ID to its id and deliver again."
            : "") +
          without,
      ];
    case "failed":
      return [`${asks}; ${phone.platform} was chosen and its build FAILED: ${phone.why}.${without}`];
    default:
      return [
        `${asks}, and NO PHONE BUILD was made.${without}` +
          (phone.why === undefined
            ? " Then deliver again."
            : ` The ${phone.platform} build could not run: ${phone.why}. To get it, fix that and build with ${howBuilt(phone)}.`),
      ];
  }
}

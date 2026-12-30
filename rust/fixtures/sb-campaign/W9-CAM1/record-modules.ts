// Records phone-build.ts, campaign-budget-wait.ts, delivery-failure-kinds.ts and
// supplied-gdd-path.ts. SB_SEED draws held-out inputs.
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  keptProjectTarget, phoneBuildClause, phoneBuildLines, phoneBuildProofs, phoneCandidates, ticketedBuild, withPhoneBuild,
} from "../../../../src/campaign/phone-build.js";
import { holdForBudget, workedMs } from "../../../../src/campaign/campaign-budget-wait.js";
import { deliveryFailureKinds } from "../../../../src/campaign/delivery-failure-kinds.js";
import { unusedDocsPath } from "../../../../src/campaign/supplied-gdd-path.js";
import { BUDGET_WAIT_MARKER } from "../../../../src/tasks/budget-wait.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W9-CAM1 (modules)");
const rand = random(Number(process.env.SB_SEED ?? 4177));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;
pin({ now: 1_800_000_000_000, seed: 5 });
// The order of the phone platforms follows the machine: pinned, so every machine records the same.
Object.defineProperty(process, "platform", { value: "linux" });

const GDDS = [
  undefined, "", "A game for phones.", "Mobile puzzle game, touch controls.", "Runs on Android phones and tablets.", "iOS and Android release.",
  "A desktop PC game for Windows.", "Phone game. Not for iOS.", "Tablet game; no Android version.", "A mobile game. No iOS, no Android.",
  "Telefon için bir oyun.", "Mobile game, also on WebGL.", "**Platform:** mobile (phone/tablet)", "Platform: Mobile", "A game about a lighthouse.",
];
const PATHS = ["build/Game.app", "build/Game.apk", "out/Game.exe", "Builds/ios/Game.app", "build/web/index.html", "build/Game.x86_64", "build/Game.ipa", "build/Player", ""];
const TARGETS = ["android", "ios", "macos", "windows", "webgl", "StandaloneOSX", "iOS", "Android", "", undefined];
const WHY = ["no scenes", "exit 23: no Android Build Support", "sk-" + "notakey", "line1\nline2\ttab", "x".repeat(700), "", "😀".repeat(320)];
const build = (): any => {
  const out: any = { ran: chance(0.85), ok: chance(0.7) ? true : chance(0.5) ? false : undefined };
  if (chance(0.7)) out.target = pick(TARGETS);
  if (chance(0.8)) out.artifactPath = pick(PATHS);
  if (chance(0.4)) out.reasons = Array.from({ length: int(6) }, () => pick(WHY));
  if (chance(0.4)) out.detail = pick(WHY);
  if (chance(0.2)) out.iosSdk = pick(["simulator", "device", ""]);
  if (chance(0.3)) out.builderExitCode = pick([0, 1, 23]);
  if (chance(0.2)) out.artifacts = [{ target: "macos", artifactPath: pick(PATHS) }];
  if (chance(0.1)) out.receipt = "r1";
  return JSON.parse(JSON.stringify(out));
};
const phone = () => ({
  platform: pick(["android", "ios"]), outcome: pick(["project", "built", "failed", "not-built"]),
  ...(chance(0.4) ? { missing: chance(0.2) ? [] : ["android: exit 23", "ios: nothing"] } : {}),
  ...(chance(0.6) ? { why: pick(WHY) } : {}),
  ...(chance(0.3) ? { simulatorSdk: chance(0.8) } : {}),
});

for (let i = 0; i < 60; i++) {
  const b: any = chance(0.1) ? undefined : { ran: true, ...(chance(0.9) ? { phoneBuild: phone() } : {}) };
  record.case(`report ${i}`, "report", { build: b ?? null }, () => ({ proofs: phoneBuildProofs(b), clause: phoneBuildClause(b), lines: phoneBuildLines(b) }));
}
for (const gdd of GDDS) {
  for (const host of ["darwin", "linux", "win32"] as const) {
    record.case(`candidates ${host} ${gdd}`, "candidates", { gdd: gdd ?? null, host }, () => phoneCandidates(gdd, host));
  }
}
for (let i = 0; i < 40; i++) {
  const milestones: any[] | undefined = chance(0.1) ? undefined : Array.from({ length: int(4) }, () => (chance(0.6) ? { projectBuildTarget: pick(TARGETS) } : {}));
  record.case(`kept ${i}`, "kept", { milestones: milestones ?? null }, () => keptProjectTarget(JSON.parse(JSON.stringify(milestones ?? null)) ?? undefined) ?? null);
}

// The answers are scripted: one for each build the campaign asks for, in order.
type Answer = { built: any; said?: any } | { error: string };
for (let i = 0; i < 400; i++) {
  const project = chance(0.75) ? { ran: true, ok: true, target: pick(["macos", "windows", "linux", "android", "ios", undefined, "StandaloneOSX"]), artifactPath: pick(PATHS), ...(chance(0.2) ? { artifacts: [{ target: "macos", artifactPath: pick(PATHS) }] } : {}) } : build();
  const gdd = pick(GDDS.slice(2));
  const installer = chance(0.93) ? { namesADevice: chance(0.3), simulator: pick(["none", "unavailable", "build", "build"]) } : null;
  const answers: Answer[] = Array.from({ length: 4 }, () => {
    if (chance(0.06)) return { error: "ticket failed" };
    const built = chance(0.5)
      ? { ran: true, ok: true, target: pick(["android", "ios", undefined]), artifactPath: pick(["build/G.apk", "build/ios/G.app", "build/G.app", "build/Game.app"]), ...(chance(0.3) ? { iosSdk: "simulator" } : {}) }
      : build();
    return JSON.parse(JSON.stringify({ built, said: chance(0.5) ? build() : built }));
  });
  const input = JSON.parse(JSON.stringify({ project, gdd, installer, answers }));
  await record.caseAsync(`phone ${i}`, "phone", input, async () => {
    const asked: unknown[] = [];
    let at = 0;
    const milestone: any = chance(0.9) ? {} : undefined;
    const fake = installer && {
      namesADevice: installer.namesADevice,
      install: async () => ({}),
      ...(installer.simulator === "none" ? {} : {
        simulatorExport: (root: string) => {
          asked.push(["simulatorExport", root]);
          return installer.simulator === "unavailable" ? { unavailable: "no simulator" } : { build: async (runId: string) => ({ ran: true, detail: `sim ${runId}` }) };
        },
      }),
    };
    try {
      const out = await withPhoneBuild(input.project, {
        milestone, gddText: gdd, projectRoot: "/p", installer: (fake ?? undefined) as never,
        build: async (target, runId) => ({ ran: true, detail: `${target} ${runId}` }),
        ticketed: async (target, make) => {
          const made = await make(`run${at}`);
          asked.push(["ticketed", target, made.detail]);
          const answer: any = input.answers[Math.min(at++, 3)];
          if (answer.error) throw new Error(answer.error);
          return answer;
        },
      });
      return { ok: out, asked, kept: milestone?.projectBuildTarget ?? null, milestone: milestone !== undefined };
    } catch (err) {
      return { error: (err as Error).message, asked, kept: milestone?.projectBuildTarget ?? null, milestone: milestone !== undefined };
    }
  });
}

for (let i = 0; i < 120; i++) {
  const said = build();
  const input = { said, refused: chance(0.5) ? "receipt refused: stale" : null, decision: pick(["admitted", "refused", "none"]), throws: chance(0.15) };
  await record.caseAsync(`ticket ${i}`, "ticket", input, async () => {
    const out = await ticketedBuild(
      async (run, onDecision) => {
        const answered = await run("id1");
        if (input.throws) throw new Error("coordinator down");
        if (input.decision !== "none") onDecision(input.decision === "admitted" ? ({ decision: "admitted" } as never) : ({ decision: "refused" } as never));
        return answered.value;
      },
      (decision) => (decision ? (input.refused ?? undefined) : input.refused ? `${input.refused} (no decision)` : undefined),
      async () => said,
    );
    return out;
  });
}

// ── budget wait ────────────────────────────────────────────────────────────
const T0 = 1_800_000_000_000;
for (let i = 0; i < 150; i++) {
  const steps = Array.from({ length: 1 + int(6) }, (_, k) => ({
    now: T0 + k * 1_000_000 + int(6_000_000),
    status: pick(["blocked", "blocked", "failed", "completed", "executing"]),
    output: chance(0.85) ? `stopped ${BUDGET_WAIT_MARKER}` : "stopped",
    taskId: chance(0.93) ? "task_a" : null,
    parked: chance(0.9) ? { id: pick(["task_a", "task_a", "task_b"]), updatedAt: T0 + k * 1_000_000 + int(2_000_000) - pick([0, 0, 5_000_000]) } : null,
    startedAtMs: pick([T0 - 1000, T0 - 1000, T0 - 1000, T0, 0, null]),
    withMilestone: chance(0.85),
  }));
  record.case(`budget ${i}`, "budget", { steps }, () => {
    let parked: any = null;
    const tasks = { findLatestLineageTask: () => parked };
    const milestone: any = {};
    return steps.map((s) => {
      parked = s.parked;
      if (s.startedAtMs === null) delete milestone.startedAtMs;
      else milestone.startedAtMs = s.startedAtMs;
      const did: unknown[] = [];
      const held = holdForBudget({
        tasks, taskId: s.taskId ?? undefined, milestone: s.withMilestone ? milestone : undefined, status: s.status as never, output: s.output,
        recheck: (ms) => did.push(["recheck", ms]), resubmit: (t) => did.push(["resubmit", t.id]),
      }, s.now);
      return { held, did, wait: milestone.budgetWait ? { ...milestone.budgetWait } : null, worked: workedMs(milestone, s.now + 5000) };
    });
  });
}

// ── delivery failure kinds, supplied path ──────────────────────────────────
const FLAGS = ["compile", "tests", "player", "playerPerf", "playerLoop", "playthrough", "structure", "sprites", "audio", "coverage", "scene", "criticalFinding", "visual"];
const source = (await import("node:fs")).readFileSync(new URL("../../../../src/campaign/delivery-failure-kinds.ts", import.meta.url), "utf8");
const names = [...source.matchAll(/^\s+(\w+)\??: boolean;/gm)].map((m) => m[1]!);
for (let i = 0; i < 100; i++) {
  const flags: Record<string, boolean> = {};
  for (const name of names.length ? names : FLAGS) flags[name] = name === "playthroughStale" ? false : chance(i % 4 === 0 ? 0.9 : 0.3);
  record.case(`kinds ${i}`, "kinds", { flags }, () => deliveryFailureKinds(flags as never));
}
const TEXTS = ["# GDD\n", "# Other\n", "", "😀\n", "é"];
for (let i = 0; i < 60; i++) {
  const base = pick(["GDD.md", "Lantern Moor.md", "İskele.MD", "noext", ".hidden", "a.b.c.txt"]);
  const taken = Array.from({ length: int(4) }, (_, k) => ({ name: k === 0 ? base : base.replace(/(\.[^.]*)?$/, (ext) => ` (${k})${ext}`), text: pick(TEXTS), dir: chance(0.1) }));
  const text = pick(TEXTS);
  record.case(`path ${i}`, "path", { base, taken, text }, () => {
    const root = mkdtempSync(join(tmpdir(), "w9cam1-"));
    try {
      mkdirSync(join(root, "docs"));
      for (const f of taken) {
        try {
          if (f.dir) mkdirSync(join(root, "docs", f.name));
          else writeFileSync(join(root, "docs", f.name), f.text, "utf8");
        } catch { /* the name is already there */ }
      }
      return unusedDocsPath(root, base, text).replace(root, "<root>");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}
// The copies that are taken already, and one with another text.
for (const [i, [texts, text]] of ([
  [["one"], "two"], [["one", "two"], "two"], [["one", "two"], "three"], [["one", "two", "three"], "one"], [["one", null, "two"], "two"],
] as Array<[Array<string | null>, string]>).entries()) {
  const taken = texts.map((held, k) => ({ name: k === 0 ? "Lantern.md" : `Lantern-${k + 1}.md`, text: held ?? "", dir: held === null }));
  record.case(`copy ${i}`, "path", { base: "Lantern", taken, text }, () => {
    const root = mkdtempSync(join(tmpdir(), "w9cam1-"));
    try {
      mkdirSync(join(root, "docs"));
      for (const f of taken) {
        if (f.dir) mkdirSync(join(root, "docs", f.name));
        else writeFileSync(join(root, "docs", f.name), f.text, "utf8");
      }
      return unusedDocsPath(root, "Lantern", text);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}
// A parked row whose time is no number: one re-check, and no second one.
{
  const steps = [0, 1].map((k) => ({
    now: T0 + k, status: "blocked", output: BUDGET_WAIT_MARKER, taskId: "task_a", parked: { id: "task_a", updatedAt: NaN }, startedAtMs: T0, withMilestone: false,
  }));
  record.case("budget without a time", "budget", { steps }, () => {
    const tasks = { findLatestLineageTask: () => steps[0]!.parked as any };
    return steps.map((s) => {
      const did: unknown[] = [];
      const held = holdForBudget({
        tasks, taskId: s.taskId, status: s.status as never, output: s.output,
        recheck: (ms) => did.push(["recheck", ms]), resubmit: (t) => did.push(["resubmit", t.id]),
      }, s.now);
      return { held, did, wait: null, worked: workedMs({ startedAtMs: T0 } as never, s.now + 5000) };
    });
  });
}
record.write(process.argv[2]!);

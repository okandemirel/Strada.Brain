// Records objects as the original producers build them, for the campaign storage's codec: the
// Rust decoder and encoder must give the same JSON text. Everything is invented. SB_SEED draws
// held-out inputs.
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { measureAcceptance } from "../../../../src/campaign/acceptance-gate.js";
import { runDeviceStage } from "../../../../src/campaign/device-run.js";
import { withPhoneBuild } from "../../../../src/campaign/phone-build.js";
import { PLAYTHROUGH_VERDICT_REL, readPlaythroughVerdict } from "../../../../src/campaign/playthrough-verdict.js";
import { assignOwners, requirementLedgerFrom } from "../../../../src/campaign/requirement-rows.js";
import { judgeMilestone } from "../../../../src/campaign/scope-verdict.js";
import { visualAcceptance } from "../../../../src/campaign/visual-conformance.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC4 (codec)");
const rand = random(Number(process.env.SB_SEED ?? 4411));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(least: number, most: number, one: (i: number) => T): T[] =>
  Array.from({ length: least + int(most - least + 1) }, (_, i) => one(i));
const plain = (value: unknown) => JSON.parse(JSON.stringify(value));
const keep = (name: string, op: string, value: unknown) => record.case(name, op, [plain(value)], () => null);

const RULES = [
  "The kiln must never fire above its rating.",
  "The game must hold 60 fps on the reference phone.",
  "A level lasts 74–95 s.",
  "The player has at least 3 lives.",
  "Tapping a tile rotates it 90 degrees.",
  "The pause screen shows the score.",
  "Retention: 40% day-one retention is the goal.",
  "The board should feel warm and calm.",
  "There are exactly 12 levels.",
  "Boot takes less than 4 seconds 😀.",
  "Hız en fazla 7,5 m/s olmalıdır.",
  "Energy refills every 30 s, at most 5 times.",
];
const HEADS = ["Core rules", "7.4 Kiln", "Screens", "Controls", "Goals", "Look and feel"];
const gdd = () =>
  many(1, 3, (i) => {
    const head = `## ${i + 1}. ${pick(HEADS)}`;
    const lines = many(1, 5, (j) => (chance(2) ? `- G-0${j + 1}: ${pick(RULES)}` : `- ${pick(RULES)}`));
    return [head, ...lines].join("\n");
  }).join("\n\n") + "\n\n## Levels\n\n| ID | Rule | Value |\n|---|---|---|\n| R-1 | Jump height | 3 m |\n| R-3 | Fall speed | 9 m/s |\n";

const ledgers: any[] = [];
for (let i = 0; i < 12; i++) {
  const text = gdd();
  const ledger = requirementLedgerFrom({ gddText: text, gddRevision: 1 + int(3) }, { atMs: 1_700_000_000_000 + int(1e6) })!;
  const milestones = [
    { id: "m1", title: "Core", prompt: "Build §1 and §2.", ...(chance(2) ? { coveredSections: ["Core rules", "Kiln"] } : {}) },
    { id: "m2", title: "Screens", prompt: "Build the rest.", coveredSections: ["Screens", "Controls"] },
  ];
  const owned = chance(4) ? ledger.rows : assignOwners(ledger.rows, milestones, { excluded: chance(3) ? ["Jump height: not in this build"] : [], atMs: 1_700_000_100_000 }).rows;
  const full = { ...ledger, rows: owned, ...(chance(3) ? { modelPassRevision: 1 } : {}) };
  ledgers.push(full);
  keep(`ledger-${i}`, "ledger", full);
}

const REVS = ["rev-a", "rev-b"];
const outcome = () => pick(["pass", "pass", "pass", "fail", "flaky", "not-run", "check-fault", "unmeasured"]);
for (let i = 0; i < 40; i++) {
  const ledger = pick(ledgers);
  const rows = ledger.rows.filter(() => chance(2)).slice(0, 5).map((row: any) => ({
    ...row,
    ...(chance(3) ? { status: pick(["passing", "failing", "waived"]) } : {}),
    ...(chance(3)
      ? { checks: [{ kind: "test", testName: `Strada.Acceptance.M1.A.R_${row.rid}`, path: "Assets/StradaAcceptance/M1/A.cs", bodySha: "b1", ...(chance(2) ? { constructs: ["Harness.Tap"] } : {}), ...(chance(3) ? { weak: "asserts a literal" } : {}), ...(chance(3) ? { supersededAtMs: 5 } : {}) }, { kind: "claim", claimKind: "fps" }, { kind: "scenario", requirement: "win" }].slice(0, 1 + int(3)) }
      : {}),
  }));
  const results: Record<string, unknown> = {};
  for (const row of rows) {
    if (chance(4)) continue;
    results[row.rid] = {
      revision: pick(REVS), ...(chance(2) ? { runId: "run-7" } : {}), atMs: int(1e6), outcome: outcome(), detail: pick(["", "expected 3 but was 2", "İ 😀"]),
      ...(chance(3) ? { compiledBefore: chance(2) } : {}), ...(chance(3) ? { checkSha: "abc" } : {}), ...(chance(4) ? { passedWith: "def" } : {}),
    };
  }
  const writer = () => ({ provider: pick(["openai", "kimi"]), model: pick(["m-1", "m-2"]), independence: pick(["different-model", "same-model"]) });
  const sources = chance(3) ? [] : [{
    milestoneId: "m1", path: "Assets/StradaAcceptance/M1/A.cs", sha256: "00ff", source: "", writer: writer(), revisions: 1 + int(3),
    tests: rows.slice(0, 3).map((row: any) => ({
      rid: row.rid, testName: `Strada.Acceptance.M1.A.R_${row.rid}`, bodySha: "b1", ...(chance(3) ? { constructs: [] } : {}),
      ...(chance(2) ? { check: { rid: row.rid, ...(chance(2) ? { setup: "s();" } : {}), act: "a();", ...(chance(2) ? { observe: "x == 1" } : { body: "Assert.Pass();" }) } } : {}),
      ...(chance(3) ? { writer: writer() } : {}),
    })),
  }];
  const keys = pick([["done"], ["error"], ["cut_short", "done"], ["provider_quota", "error"]]);
  const input: any = {
    milestoneId: "m1",
    mode: pick(["on", "shadow"]),
    revision: pick(REVS),
    compile: { ran: !chance(6), ok: !chance(5), ...(chance(3) ? { detail: "CS0103: x" } : {}) },
    tamper: chance(5) ? ["Assets/StradaAcceptance/M1/A.cs"] : [],
    own: rows.slice(0, 3),
    regression: rows.slice(3),
    results,
    ...(chance(2) ? { run: { admitted: true, runId: "run-7", total: 3, failedNames: [], unattributed: chance(5) ? 1 : 0, flaky: [], acceptanceCompileErrors: chance(5) ? [{ path: "Assets/StradaAcceptance/M1/A.cs", line: 4, code: "CS1002", message: "; expected" }] : [], tamper: [], failures: chance(4) ? [{ name: "T", message: "boom" }] : [], expected: ["T"], revision: "rev-a" } } : {}),
    sources,
    integrity: chance(8) ? undefined : { terminalKeys: keys, worst: keys[0], source: pick(["spine", "legacy-stamp"]), workerModels: chance(2) ? [] : ["kimi/m-1"], ...(chance(3) ? { infrastructureErrors: int(2) } : {}) },
    gates: { ...(chance(2) ? { visualEvidence: pick(["pass", "not-armed", "fail"]) } : {}), noWork: pick(["pass", "fail"]), art: "pass", ...(chance(3) ? {} : { prosOnly: "pass" }) },
    proseFailure: chance(6),
    ...(chance(4) && rows[0] ? { unbound: { [rows[0].rid]: { missingObservable: "no score accessor", told: chance(2) } } } : {}),
  };
  // Some with nothing to fault, so that green verdicts are recorded too.
  if (i % 5 === 0) {
    Object.assign(input, { compile: { ran: true, ok: true }, tamper: [], own: [], regression: [], results: {}, gates: { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" }, proseFailure: false });
    delete input.unbound;
    delete input.run;
    input.integrity = { terminalKeys: ["done"], worst: "done", source: "spine", workerModels: [] };
  }
  keep(`input-${i}`, "input", input);
  record.case(`judge-${i}`, "judge", [plain(input)], () => plain(judgeMilestone(input)));
}

for (let i = 0; i < 24; i++) {
  const result: any = {
    status: pick(["checked", "not-checked"]), detail: pick(["looks right", "the board is empty"]),
    ...(chance(2) ? { matches: chance(2) } : {}), ...(chance(2) ? { framePath: "/p/Recordings/a.png" } : {}),
    ...(chance(2) ? { provider: "openai" } : {}), ...(chance(3) ? { reason: "no-frame" } : {}),
  };
  const frame: any = chance(3) ? { truncated: true } : {};
  const opts = chance(2) ? { unresolved: chance(2), bounces: int(3) } : undefined;
  keep(`visual-${i}`, "visual", visualAcceptance(result, frame, opts));
}

const work = mkdtempSync(join(tmpdir(), "sb-codec-"));
try {
  const since = Date.now() - 60_000;
  for (let i = 0; i < 24; i++) {
    const project = join(work, `p${i}`);
    const file = join(project, PLAYTHROUGH_VERDICT_REL);
    mkdirSync(join(file, ".."), { recursive: true });
    const session = (n: number) => ({
      ...(chance(4) ? {} : { index: n + 1 }), outcome: pick(["Won", "Lost"]), ...(chance(3) ? {} : { actions: int(9) }),
      ...(chance(2) ? { reachedOutcome: chance(2) } : {}), ...(chance(2) ? { identityVerified: chance(2) } : {}),
      ...(chance(2) ? { requestedIndex: n + 1 } : {}), ...(chance(2) ? { identitySource: "active-session" } : {}),
      ...(chance(2) ? { observedIndex: n } : {}), ...(chance(2) ? { contentFingerprint: "fp" } : {}), ...(chance(2) ? { seconds: int(90) } : {}),
    });
    writeFileSync(file, chance(8) ? "[1]" : JSON.stringify({
      total: 3, failed: 0, ok: !chance(5), reasons: ["r1"], measuredAt: new Date(Date.now() - 1000).toISOString(),
      record: {
        outcome: "Won", autoStarted: chance(2), actions: 1 + int(9), session: int(3), scene: "Main", ...(chance(4) ? { missing: "no menu" } : {}),
        ...(chance(2) ? { sessionCount: int(20) } : {}),
        ...(chance(2) ? { runtime: { renderers: int(9), canvases: 1, sprites: ["a", "b"], meshes: [] } } : {}),
        ...(chance(2) ? { sessions: many(1, 3, session) } : {}),
      },
      frames: { count: 1 + int(9), flat: int(2), maxMotionShare: 0.25 },
      ...(chance(2) ? { perf: { medium: "editor", ...(chance(2) ? { bootSeconds: 1.5 } : {}), playSeconds: 9, playFrames: 540, ...(chance(2) ? { avgFps: 59.9, worstFrameMs: 33.3 } : {}) } } : {}),
    }));
    if (chance(8)) utimesSync(file, new Date(0), new Date(0));
    const read: any = readPlaythroughVerdict(project, since);
    const { scenarios: _scenarios, malformed: _malformed, ...kept } = read;
    keep(`playthrough-${i}`, "playthrough", kept);
  }

  const runner = async (i: number) => {
    const early = int(6);
    const names = ["Strada.Acceptance.M1.A.R_a", "Strada.Acceptance.M1.A.R_b"];
    const measured = await measureAcceptance(
      {
        projectRoot: join(work, "gate"),
        ...(early === 0 ? {} : {
          runBatch: async () => {
            if (early === 1) throw new Error("the editor is closed");
            return {
              runId: `run-${i}`,
              record: { found: true, runId: `run-${i}`, filter: names.join(";"), total: chance(3) ? 1 : 2, passed: 2, failed: 0, failedNames: [] },
              content: chance(3) ? "Assets/StradaAcceptance/M1/A.cs(3,1): error CS1002: ; expected" : "",
            };
          },
        }),
        revision: () => (early === 2 ? "" : "rev-a"),
        restore: () => {
          if (early === 3) throw new Error("disk full");
          return { tamper: chance(4) ? ["Assets/StradaAcceptance/M1/A.cs"] : [] } as any;
        },
        removeEphemeral: () => {},
        ...(early === 4 ? { assemblyRefusal: () => ({ kind: "no-assembly" as const, detail: "no Strada.Core" }) } : {}),
      },
      { sources: [], expected: names.map((testName) => ({ rid: "r", testName, path: "Assets/StradaAcceptance/M1/A.cs", bodySha: "b" }) as any), mode: "ephemeral", compiledBefore: new Set() },
    );
    return measured.run;
  };
  for (let i = 0; i < 24; i++) keep(`run-${i}`, "run", await runner(i));

  for (let i = 0; i < 24; i++) {
    const project = join(work, "device");
    mkdirSync(project, { recursive: true });
    const verdict = () => "```json\n" + JSON.stringify({
      installed: !chance(5), launched: !chance(5), ...(chance(3) ? {} : { target: { kind: pick(["simulator", "emulator"]), name: "Pixel", id: "e-1" } }),
      ...(chance(2) ? { watchSeconds: 30 } : {}), stillRunning: !chance(3), ok: !chance(3), reasons: chance(2) ? ["slow"] : [],
      crashLines: chance(4) ? ["SIGSEGV"] : [], exceptionLines: chance(4) ? ["NullReference"] : [],
    }) + "\n```";
    const installer: any = {
      namesADevice: false,
      install: async () => ({ content: chance(6) ? "Error: nothing to ask" : verdict(), ...(chance(4) ? { note: "a note" } : {}) }),
    };
    const runs = await runDeviceStage({
      projectRoot: project,
      installer,
      artifacts: [{ platform: pick(["android", "ios"]), artifactPath: "/b/Game.apk", simulatorSdk: chance(3), chosenPlatform: chance(3) }],
      ticketed: async (_binding: unknown, run: any, onDecision: any) => {
        const out = await run("run-d");
        if (chance(2)) onDecision({ admitted: false, refusal: "NO_RECEIPT", detail: "none" });
        return out.value;
      },
    } as any);
    keep(`device-${i}`, "device", runs[0]);
  }

  for (let i = 0; i < 12; i++) {
    const result = int(4);
    const build = await withPhoneBuild(
      { ran: true, ok: true, reasons: [], target: "StandaloneOSX", durationMs: 4, scenes: 1, artifactPath: "/b/Game.app", sizeBytes: 9, detail: "built", measuredAt: "now" },
      {
        gddText: "A phone game played with touch on mobile devices.",
        projectRoot: join(work, "device"),
        installer: { namesADevice: true } as any,
        build: async () => ({ ran: true, ok: result === 0, reasons: ["no module"], target: "Android", ...(result === 2 ? { builderExitCode: 3 } : {}), ...(result === 0 ? { artifactPath: "/b/Game.apk" } : {}) }),
        ticketed: async (_t: unknown, make: any) => {
          const made = await make("run-p");
          return { built: made, said: made };
        },
      } as any,
    );
    keep(`build-${i}`, "build", build);
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}

record.write();

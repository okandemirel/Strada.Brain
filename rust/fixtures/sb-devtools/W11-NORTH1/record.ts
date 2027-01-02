// Records the original north-star scorecard and cache-hit report:
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-devtools/W11-NORTH1/record.ts
//     rust/fixtures/sb-devtools/W11-NORTH1/cases.json
// The seeding helpers between the two marks are copied from the original tests.
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import Database from "better-sqlite3";
import * as ns from "../../../../scripts/eval/north-star-scorecard.mjs";
import * as ch from "../../../../scripts/eval/cache-hit-report.mjs";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import type { Campaign, CampaignMilestone } from "../../../../src/campaign/types.js";
import { TaskStorage } from "../../../../src/tasks/task-storage.js";
import { TaskStatus, type Task, type TaskId } from "../../../../src/tasks/types.js";
import { LearningStorage } from "../../../../src/learning/storage/learning-storage.js";
import type { Instinct } from "../../../../src/learning/types.js";
import { MetricsStorage } from "../../../../src/metrics/metrics-storage.js";
import { SqliteVaultStore } from "../../../../src/vault/sqlite-vault-store.js";

const REPO = fileURLToPath(new URL("../../../../", import.meta.url));
const OUT = process.env.SB_REPLAY_OUT!;
const T0 = 1_800_000_000_000;
const HOUR = 3_600_000;
// Ids and clock are pinned: a second recording gives the same worlds.
let ids = 0;
const guid = (): string => (++ids).toString(16).padStart(32, "0");
Date.now = () => T0 + 200 * HOUR;

/* --- from the original tests ------------------------------------------------- */

function write(root: string, files: Record<string, string>): void {
  for (const [rel, text] of Object.entries(files)) {
    const path = join(root, rel);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
  }
}

/** A C# file plus the .meta Unity writes next to it; returns the script guid. */
function script(root: string, rel: string, source: string): string {
  const id = guid();
  write(root, { [rel]: source, [`${rel}.meta`]: `fileFormatVersion: 2\nguid: ${id}\n` });
  return id;
}

function asset(root: string, rel: string, body: string): string {
  const id = guid();
  write(root, { [rel]: `%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n${body}`, [`${rel}.meta`]: `fileFormatVersion: 2\nguid: ${id}\n` });
  return id;
}

/** An invented, Strada-conformant project: every check the tree can answer holds. */
function cleanProject(root: string): void {
  const config = script(
    root,
    "Assets/Modules/Beacon/Scripts/BeaconModuleConfig.cs",
    `using Strada.Core.Modules;
namespace Invented.Beacon
{
    public sealed class BeaconModuleConfig : ModuleConfig
    {
        protected override void Configure(IModuleBuilder builder)
        {
            builder.RegisterService<IBeaconService, BeaconService>();
        }
    }
}
`,
  );
  script(
    root,
    "Assets/Modules/Beacon/Scripts/BeaconService.cs",
    `using Strada.Core.Patterns;
namespace Invented.Beacon
{
    public interface IBeaconService { void Sweep(); }
    public sealed class BeaconService : Service, IBeaconService
    {
        // A literal holding "//" and a brace must not end the line or open a block.
        private const string Probe = "http://example.invalid/{";
        public void Sweep() { UnityEngine.Application.targetFrameRate = 60; }
    }
}
`,
  );
  script(
    root,
    "Assets/Modules/Beacon/Scripts/BeaconSystem.cs",
    `using Strada.Core.ECS;
namespace Invented.Beacon
{
    public struct BeamComponent : IComponent { public float Angle; }
    public sealed class BeaconSystem : SystemBase
    {
        protected override void OnUpdate(float deltaTime)
        {
            ForEach<BeamComponent>((int entity, ref BeamComponent beam) => { beam.Angle += deltaTime; });
        }
    }
}
`,
  );
  script(
    root,
    "Assets/Modules/Beacon/Scripts/BeaconScreens.cs",
    `using Strada.Core.Modules;
using Strada.Modules.Screen;
namespace Invented.Beacon
{
    public sealed class BeaconScreens { private readonly IScreenService _screens; }
}
`,
  );
  const moduleAsset = asset(root, "Assets/Settings/BeaconModuleConfig.asset", `  m_Script: {fileID: 11500000, guid: ${config}, type: 3}\n  m_Name: BeaconModuleConfig\n`);
  const gameConfig = asset(
    root,
    "Assets/Settings/GameConfig.asset",
    `  m_Script: {fileID: 11500000, guid: ${guid()}, type: 3}\n  _modules:\n  - _config: {fileID: 11400000, guid: ${moduleAsset}, type: 2}\n    _enabled: 1\n`,
  );
  const clip = guid();
  const pipeline = guid();
  write(root, {
    "Assets/Scenes/Harbor.unity": `--- !u!114 &1\nMonoBehaviour:\n  _gameConfig: {fileID: 11400000, guid: ${gameConfig}, type: 2}\n`,
    "Assets/Scenes/Harbor.unity.meta": `fileFormatVersion: 2\nguid: ${guid()}\n`,
    "Assets/Audio/chime.wav": "RIFF",
    "Assets/Audio/chime.wav.meta": `fileFormatVersion: 2\nguid: ${clip}\n`,
    "Assets/Prefabs/Sound.prefab": `AudioSource:\n  m_audioClip: {fileID: 8300000, guid: ${clip}, type: 3}\n`,
    "ProjectSettings/EditorBuildSettings.asset": "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Harbor.unity\n    guid: 0\n",
    "ProjectSettings/ProjectSettings.asset": [
      "PlayerSettings:",
      "  defaultScreenOrientation: 0",
      "  companyName: Invented Studio",
      "  productName: Thistle Mill",
      "  allowedAutorotateToLandscapeRight: 0",
      "  allowedAutorotateToLandscapeLeft: 0",
      "  applicationIdentifier:",
      "    Android: com.invented.beaconkeeper",
      "    iPhone: com.invented.beaconkeeper",
      "  buildNumber: {}",
      "",
    ].join("\n"),
    "ProjectSettings/GraphicsSettings.asset": `GraphicsSettings:\n  m_CustomRenderPipeline: {fileID: 11400000, guid: ${pipeline}, type: 2}\n`,
    "ProjectSettings/QualitySettings.asset": [
      "QualitySettings:",
      "  m_QualitySettings:",
      "  - serializedVersion: 4",
      "    name: Low",
      `    customRenderPipeline: {fileID: 11400000, guid: ${pipeline}, type: 2}`,
      "  - serializedVersion: 4",
      "    name: High",
      `    customRenderPipeline: {fileID: 11400000, guid: ${pipeline}, type: 2}`,
      "",
    ].join("\n"),
    "Packages/manifest.json": JSON.stringify({
      dependencies: { "com.unity.render-pipelines.universal": "17.0.3", "com.strada.modules": "file:../Vendor/Strada.Modules" },
    }),
    "Builds/BeaconKeeper.apk": "apk",
  });
}

/** An invented project that breaks each conformance measure once. */
function brokenProject(root: string): void {
  script(
    root,
    "Assets/Modules/Orchard/Scripts/OrchardModuleConfig.cs",
    `using Strada.Core.Modules;
public sealed class OrchardModuleConfig : ModuleConfig
{
    protected override void Configure(IModuleBuilder builder) { builder.RegisterService<IGroveService, GroveService>(); }
}
`,
  );
  script(root, "Assets/Modules/Orchard/Scripts/OrchardService.cs", "using Strada.Core.Patterns;\npublic sealed class OrchardService : Service { }\n");
  script(
    root,
    "Assets/Modules/Orchard/Scripts/OrchardSystem.cs",
    `using Strada.Core.ECS;
public sealed class OrchardSystem : SystemBase
{
    protected override void OnUpdate(float deltaTime)
    {
        // TODO: Implement system logic
        // ForEach<PickerComponent>((int entity, ref PickerComponent p) => { });
        /* nothing here yet { } */
    }
}
`,
  );
  // The same service again in another module: a parallel implementation.
  script(root, "Assets/Modules/Grove/Scripts/OrchardService.cs", "using Strada.Core.Patterns;\nnamespace Grove { public sealed class OrchardService : Service { } }\n");
  script(root, "Assets/Modules/Grove/Scripts/GroveService.cs", "using Strada.Core.Patterns;\npublic interface IGroveService { }\npublic sealed class GroveService : Service, IGroveService { }\n");
  script(root, "Assets/Modules/Grove/Scripts/GroveSystem.cs", "using Strada.Core.ECS;\npublic sealed class GroveSystem : SystemBase { protected override void OnUpdate(float dt) { Tick(dt); } }\n");
  script(
    root,
    "Assets/Scripts/Finder.cs",
    `using UnityEngine;
// Strada.Core is named only in this comment.
public sealed class Finder : MonoBehaviour
{
    private void Start()
    {
        var self = FindObjectOfType<Finder>();
        var grove = new GroveService();
        var label = "Strada.Core";
    }
}
`,
  );
  // Tests are not game code: a third OrchardService there is no duplicate.
  script(root, "Assets/Tests/OrchardTests.cs", "public sealed class OrchardService { }\n");
}

function milestone(id: string, fields: Partial<CampaignMilestone> = {}): CampaignMilestone {
  return { id, title: `Sprint ${id}`, prompt: "(synthetic)", status: "green", attempts: 1, ...fields } as CampaignMilestone;
}

function row(rid: string, kind: string, owner: string | null, fields: Record<string, unknown> = {}) {
  return {
    rid,
    encoded: rid,
    text: `invented requirement ${rid}`,
    section: "3",
    line: 1,
    span: { start: 0, end: 1 },
    kind,
    source: "extracted",
    ...(owner ? { owner, ownership: [{ milestoneId: owner, reason: "covered-section", atMs: T0 }] } : { ownership: [] }),
    status: "passing",
    checks: [],
    gddRevision: 1,
    ...fields,
  };
}

function ledger(rows: unknown[]) {
  return { version: 1, gddSha256: "0".repeat(64), gddRevision: 1, extractedAtMs: T0, rows, overflow: { count: 0, sections: [] }, numberingGaps: [], llmAdded: 0 };
}

function campaign(fields: Partial<Campaign>): Campaign {
  return {
    id: "campaign_x",
    chatId: "chat-invented",
    channelType: "cli",
    userId: "user-invented",
    projectRoot: "/nonexistent/invented-project",
    state: "executing",
    draftAttempts: 0,
    milestones: [],
    currentMilestone: 0,
    createdAt: T0,
    updatedAt: T0 + 10 * HOUR,
    ...fields,
  } as Campaign;
}

function task(id: string, createdAt: number, fields: Partial<Task> = {}): Task {
  return {
    id: id as TaskId,
    chatId: "chat-invented",
    channelType: "cli",
    userId: "user-invented",
    title: `Task ${id}`,
    status: TaskStatus.completed,
    prompt: "(synthetic)",
    progress: [],
    origin: "user",
    createdAt,
    updatedAt: createdAt,
    ...fields,
  } as Task;
}

const PROOF_ID = "campaign_1800000000000_beacn";
const RUN = { admitted: true, revision: "rev-b", expected: ["Lit_lane_saves_ship"], total: 1, failedNames: [], unattributed: 0, flaky: [], acceptanceCompileErrors: [], tamper: [], failures: [] };
const WRITER = { provider: "second-provider", model: "model-b", independence: "different-model" };

interface ProofOptions {
  ownerMessageDuringRun?: boolean;
  /** The session that minted the lesson (instincts.origin_session_id); production writes none. */
  lessonOrigin?: string;
  /**
   * The records rungs 4, 8 and 9 need and no production code writes yet: a
   * framework construct on each ledger row, the play-through's input route, and
   * the lesson's origin session. Without this the fixture is what production writes.
   */
  futureRecords?: boolean;
}

/** Databases of a campaign that did everything the north star asks. */
function seedProof(memory: string, opts: ProofOptions = {}): void {
  const play = {
    found: true,
    ok: true,
    sessions: [{ index: 0, outcome: "Won" }, { index: 1, outcome: "Lost" }],
    ...(opts.futureRecords ? { inputRoute: "input" } : {}),
  };
  // The construct a row maps to is read from its own acceptance check, not
  // claimed on the row: a check may not use reflection, so the framework types
  // its body names are what the row's behaviour went through
  // (src/campaign/acceptance-constructs.ts).
  const construct = opts.futureRecords
    ? {
        checks: [
          {
            kind: "test",
            testName: "Strada.Acceptance.M1.Acceptance_M1.R1",
            path: "Assets/StradaAcceptance/Acceptance_M1.cs",
            bodySha: "a".repeat(64),
            constructs: ["Strada.Core.DI:Game.Modules.Harbor.IBeamService", "Strada.Core.Sync.EntityView"],
          },
        ],
      }
    : {};
  const storage = new CampaignStorage(join(memory, "campaigns.db"));
  try {
    storage.save(
      campaign({
        id: PROOF_ID,
        state: "done",
        ideaText: "make a calm orchard game where you drag a cart between rows, 3 levels",
        gddPath: "docs/Orchard_GDD.md",
        startedFrom: "idea",
        deliveryReported: true,
        scopeGateSince: T0,
        updatedAt: T0 + 30 * HOUR,
        milestones: [
          milestone("m1", { compileVerdict: { ok: true, ran: true }, placeholderArtAtStart: { sprites: 4, placeholders: 0 } }),
          milestone("m2", {
            compileVerdict: { ok: true, ran: true },
            buildVerdict: { ran: true, ok: true },
            playerRunsByTarget: [{ ok: true, detail: "launched" }],
            playthroughVerdict: play as CampaignMilestone["playthroughVerdict"],
          }),
        ],
        requirements: ledger([
          row("R1", "input", "m1", construct),
          row("R2", "rule", "m2", construct),
          row("A1", "aspiration", null, { status: "excluded" }),
          row("S9", "screen", null, { status: "excluded", excludedBecause: "deferred past the MVP" }),
        ]) as Campaign["requirements"],
      }),
    );
    for (const [i, id] of ["m1", "m2"].entries()) {
      storage.appendJudgement({
        campaignId: PROOF_ID,
        attemptKey: `${id}#1`,
        atMs: T0 + (i + 1) * HOUR,
        input: { milestoneId: id, mode: "on", revision: "rev-b", run: RUN, sources: [{ writer: WRITER }] } as never,
        judgement: { green: true, basis: "proven", caveats: [] },
      });
    }
  } finally {
    storage.close();
  }
  const tasks = new TaskStorage(join(memory, "tasks.db"));
  tasks.initialize();
  try {
    tasks.save(task("t-before", T0 - HOUR)); // the message that started it
    tasks.save(task("t-m1", T0 + HOUR, { campaignId: PROOF_ID }));
    tasks.save(task("t-m2", T0 + 2 * HOUR, { campaignId: PROOF_ID }));
    tasks.save(task("t-other-chat", T0 + 3 * HOUR, { chatId: "chat-elsewhere" }));
    if (opts.ownerMessageDuringRun) tasks.save(task("t-owner", T0 + 4 * HOUR));
  } finally {
    tasks.close();
  }
  const learningPath = join(memory, "learning.db");
  const now = Date.now();
  const learning = new LearningStorage(learningPath);
  learning.initialize();
  try {
    // Written the way learning-pipeline.ts mints a lesson: no origin session,
    // because no production code sets one. A test that needs it says so.
    learning.createInstinct({
      id: "ins-1",
      name: "cart lane lesson",
      type: "workflow_pattern",
      status: "active",
      confidence: 0.8,
      triggerPattern: "cart lane",
      action: "register the lane service",
      contextConditions: [],
      stats: { timesSuggested: 0, timesApplied: 0, timesFailed: 0, successRate: 0, averageExecutionMs: 0 },
      createdAt: now - 2 * HOUR,
      updatedAt: now - 2 * HOUR,
      sourceTrajectoryIds: [],
      tags: ["milestone:m1"],
      ...(opts.lessonOrigin || opts.futureRecords ? { originSessionId: opts.lessonOrigin ?? "run-1" } : {}),
    } as unknown as Instinct);
    learning.recordInstinctExposure({ instinctId: "ins-1", sessionId: "run-2", taskRunId: "t-m2", shownAt: now - HOUR });
  } finally {
    learning.close();
  }
  const metrics = new MetricsStorage(learningPath);
  metrics.initialize();
  metrics.close();
  const db = new Database(learningPath);
  try {
    db.prepare("INSERT INTO retrieval_metrics (id, retrieval_time_ms, candidates_loaded, instincts_scanned, scope_filtered, insights_returned, recorded_at) VALUES ('r1', 3, 24, 9, 1, 2, ?)").run(now - HOUR);
    const obs = db.prepare("INSERT INTO observations (id, type, session_id, tool_name, success, timestamp) VALUES (?, 'success', 'run-2', ?, 1, ?)");
    obs.run("o1", "unity_build_player", now - HOUR);
    obs.run("o2", "unity_run_player", now - HOUR);
  } finally {
    db.close();
  }
}

/** Databases shaped like the measured state: campaigns from a GDD, no gate, retrieval that returns nothing. */
function seedToday(memory: string): void {
  const storage = new CampaignStorage(join(memory, "campaigns.db"));
  try {
    storage.save(campaign({ id: "campaign_a", state: "done", gddPath: "docs/Invented_GDD.md", deliveryReported: true, milestones: [milestone("m1"), milestone("m2")] }));
    storage.save(campaign({ id: "campaign_b", state: "failed", gddPath: "docs/Invented_GDD.md", createdAt: T0 + HOUR, milestones: [milestone("m1", { status: "failed" })] }));
    // Green in shadow is recorded and not acted on: it proves nothing.
    for (const id of ["m1", "m2"]) {
      storage.appendJudgement({
        campaignId: "campaign_a",
        attemptKey: `${id}#1`,
        atMs: T0 + HOUR,
        input: { milestoneId: id, mode: "shadow", revision: "rev-a", run: RUN, sources: [{ writer: WRITER }] } as never,
        judgement: { green: true, basis: "proven", caveats: [] },
      });
    }
  } finally {
    storage.close();
  }
  const tasks = new TaskStorage(join(memory, "tasks.db"));
  tasks.initialize();
  try {
    tasks.save(task("u1", T0 + HOUR, { status: TaskStatus.blocked }));
    tasks.save(task("u2", T0 + 2 * HOUR));
  } finally {
    tasks.close();
  }
  const learningPath = join(memory, "learning.db");
  const learning = new LearningStorage(learningPath);
  learning.initialize();
  learning.close();
  const metrics = new MetricsStorage(learningPath);
  metrics.initialize();
  metrics.close();
  const db = new Database(learningPath);
  try {
    const now = Date.now();
    const insert = db.prepare("INSERT INTO retrieval_metrics (id, retrieval_time_ms, candidates_loaded, instincts_scanned, scope_filtered, insights_returned, recorded_at) VALUES (?, 2, 40, 40, 0, 0, ?)");
    for (const id of ["r1", "r2", "r3"]) insert.run(id, now - HOUR);
    db.prepare("INSERT INTO observations (id, type, session_id, tool_name, success, timestamp) VALUES ('o1', 'success', 's', 'unity_playmode_verify', 1, ?)").run(now);
  } finally {
    db.close();
  }
}

function seedVault(projectRoot: string, files: string[]): void {
  const dir = join(projectRoot, ".strada", "vault");
  mkdirSync(dir, { recursive: true });
  const store = new SqliteVaultStore(join(dir, "index.db"));
  try {
    store.migrate();
    for (const path of files) {
      store.upsertFile({ path, blobHash: "h", mtimeMs: T0, size: 1, lang: path.endsWith(".cs") ? "csharp" : "markdown", kind: path.endsWith(".cs") ? "source" : "doc", indexedAt: T0 });
    }
  } finally {
    store.close();
  }
}

// The daemon log as the logger's file transport writes it: one JSON object a line.
const logEntry = (message: string, timestamp: string, fields: Record<string, unknown> = {}): string =>
  `${JSON.stringify({ level: "info", message, service: "strada-brain", timestamp, ...fields })}\n`;
/** bootstrap.ts: the first line every boot writes. */
const booted = (at: string): string => logEntry("Bootstrapping Strada Brain", at, { channel: "cli", projectPath: "/invented/project", readOnly: false });
/** tool-registry.ts: the line a boot writes once Strada.MCP's tools are registered. */
const mcpLoaded = (at: string, fields: Record<string, unknown> = {}): string =>
  logEntry("Loaded Strada.MCP tools into main toolchain", at, { sourcePath: "/invented/Strada.MCP", registered: 111, bridgeState: "connected", ...fields });
/**
 * provider-call-log.ts: one line per LLM call, naming the chat it served when
 * it had one — the campaign planner's own asks and the daemon's housekeeping
 * do not.
 */
const providerCall = (at: string, chatId?: string, ok = true): string =>
  logEntry(ok ? "Provider call" : "Provider call failed", at, {
    label: "turn",
    provider: "invented",
    ms: 1200,
    ...(chatId === undefined ? {} : { chatId }),
  });
/** stage-finalization.ts: the last line of a boot that finished. */
const bootReport = (at: string): string => logEntry("Boot report", at, { summary: "Boot report clean." });
/** One boot that loaded Strada.MCP: its marker, the load, its report. */
const goodBoot = (day: string, fields: Record<string, unknown> = {}): string =>
  `${booted(`${day} 00:00:00`)}${mcpLoaded(`${day} 00:00:05`, fields)}${bootReport(`${day} 00:00:09`)}`;

// An invented landscape game for laptops and tablets: a glider rides thermals
// over a valley and inks every ridge it crosses into a survey map.
const PLAY = [
  "## 3. Play",
  "The glider rides thermals over a valley. Every ridge it crosses is inked into the survey map;",
  "a gust that tears the line ends the flight and keeps what was inked.",
  "",
].join("\n");

function gliderSpec(orientation: "landscape" | "portrait"): string {
  return [
    "# Glider Survey: design notes",
    "",
    "## 2. Platform",
    `- Screen orientation: ${orientation}, held in two hands.`,
    "- The frame rate is capped at 30 fps to keep laptop fans quiet.",
    "- Rendering: the Built-in Render Pipeline.",
    "",
    PLAY,
  ].join("\n");
}

const NO_PLATFORM_SPEC = ["# Glider Survey: design notes", "", PLAY].join("\n");

interface ProjectOptions {
  orientation?: number;
  autorotate?: { portrait: number; portraitUpsideDown: number; landscapeRight: number; landscapeLeft: number };
  /** The C# statement(s) inside the game's Awake. */
  frameRate?: string;
  /** Extra members of the game's class (constants the statement may name). */
  members?: string;
  pipeline?: "built-in" | "urp" | "hdrp";
  /** Quality levels that assign the pipeline asset, of two (scriptable pipelines only). */
  levelsWithAsset?: number;
}

/** The glider game's project tree: as much of it as criterion G reads. */
function gliderProject(root: string, opts: ProjectOptions = {}): void {
  const {
    orientation = 4,
    autorotate = { portrait: 0, portraitUpsideDown: 0, landscapeRight: 1, landscapeLeft: 1 },
    frameRate = "Application.targetFrameRate = 30;",
    members = "",
    pipeline = "built-in",
    levelsWithAsset = 2,
  } = opts;
  const asset = guid();
  const ref = (on: boolean) => (on ? `{fileID: 11400000, guid: ${asset}, type: 2}` : "{fileID: 0}");
  const srp = pipeline !== "built-in";
  const dependencies: Record<string, string> = { "com.unity.inputsystem": "1.11.2" };
  if (pipeline === "urp") dependencies["com.unity.render-pipelines.universal"] = "17.0.3";
  if (pipeline === "hdrp") dependencies["com.unity.render-pipelines.high-definition"] = "17.0.3";
  write(root, {
    "Assets/Modules/Flight/Scripts/GliderFlight.cs": [
      "using UnityEngine;",
      "namespace Invented.GliderSurvey",
      "{",
      "    public sealed class GliderFlight : MonoBehaviour",
      "    {",
      `        ${members}`,
      `        private void Awake() { ${frameRate} }`,
      "    }",
      "}",
      "",
    ].join("\n"),
    "Assets/Modules/Flight/Scripts/GliderFlight.cs.meta": `fileFormatVersion: 2\nguid: ${guid()}\n`,
    "ProjectSettings/ProjectSettings.asset": [
      "PlayerSettings:",
      "  companyName: Invented Gliderworks",
      "  productName: Glider Survey",
      `  defaultScreenOrientation: ${orientation}`,
      `  allowedAutorotateToPortrait: ${autorotate.portrait}`,
      `  allowedAutorotateToPortraitUpsideDown: ${autorotate.portraitUpsideDown}`,
      `  allowedAutorotateToLandscapeRight: ${autorotate.landscapeRight}`,
      `  allowedAutorotateToLandscapeLeft: ${autorotate.landscapeLeft}`,
      "  applicationIdentifier:",
      "    Standalone: org.invented.glidersurvey",
      "  buildNumber: {}",
      "",
    ].join("\n"),
    "ProjectSettings/GraphicsSettings.asset": `GraphicsSettings:\n  m_CustomRenderPipeline: ${ref(srp)}\n`,
    "ProjectSettings/QualitySettings.asset": [
      "QualitySettings:",
      "  m_QualitySettings:",
      "  - serializedVersion: 4",
      "    name: Breeze",
      `    customRenderPipeline: ${ref(srp && levelsWithAsset >= 1)}`,
      "  - serializedVersion: 4",
      "    name: Gale",
      `    customRenderPipeline: ${ref(srp && levelsWithAsset >= 2)}`,
      "",
    ].join("\n"),
    "Packages/manifest.json": JSON.stringify({ dependencies }),
  });
}

function settingsMilestone(id: string, fields: Partial<CampaignMilestone> = {}): CampaignMilestone {
  return { id, title: `Flight ${id}`, prompt: "(synthetic)", status: "green", attempts: 1, ...fields } as CampaignMilestone;
}

/** One campaign on `project`, written by production's storage. */
function seedCampaign(memory: string, project: string, fields: Partial<Campaign>): void {
  mkdirSync(memory, { recursive: true });
  const storage = new CampaignStorage(join(memory, "campaigns.db"));
  try {
    storage.save({
      id: "campaign_glider",
      chatId: "chat-invented",
      channelType: "cli",
      userId: "user-invented",
      projectRoot: project,
      state: "executing",
      draftAttempts: 0,
      milestones: [settingsMilestone("m1")],
      currentMilestone: 0,
      createdAt: T0,
      updatedAt: T0 + 3_600_000,
      ...fields,
    } as Campaign);
  } finally {
    storage.close();
  }
}

/* --- end of the copied helpers ------------------------------------------------ */

/* --- worlds ------------------------------------------------------------------ */

const NODE = process.execPath;
const GIT = '#!/bin/sh\nif [ -f "$2/HEADTIME" ]; then /bin/cat "$2/HEADTIME"; else echo fatal >&2; exit 128; fi\n';

function newRoot(): string {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "nr-")));
  mkdirSync(join(root, "brain"), { recursive: true });
  // 2050-01-01, as the original tests commit.
  writeFileSync(join(root, "brain", "HEADTIME"), "2524608000\n");
  return root;
}

type Entry =
  | { path: string; dir: true }
  | { path: string; text: string }
  | { path: string; b64: string }
  | { path: string; link: string }
  | { path: string; db: string[]; wal: boolean };

const quoted = (name: string) => `"${name.replaceAll('"', '""')}"`;

/** A database as the statements that make it again. Virtual tables and triggers are left out. */
function dump(path: string): { db: string[]; wal: boolean } | null {
  const bytes = readFileSync(path);
  if (!bytes.subarray(0, 15).equals(Buffer.from("SQLite format 3"))) return null;
  const wal = bytes[18] === 2;
  const db = new Database(path);
  try {
    const master = db.prepare("SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY rowid").all() as Array<{ type: string; name: string; tbl_name: string; sql: string }>;
    const virtual = master.filter((m) => /^CREATE VIRTUAL/i.test(m.sql)).map((m) => m.name);
    const skip = (name: string) => name.startsWith("sqlite_") || virtual.some((v) => name === v || name.startsWith(`${v}_`));
    const out: string[] = [];
    for (const m of master) {
      if (m.type === "trigger" || skip(m.name) || skip(m.tbl_name)) continue;
      out.push(m.sql);
      if (m.type !== "table") continue;
      const columns = (db.prepare(`PRAGMA table_info(${quoted(m.name)})`).all() as Array<{ name: string }>).map((c) => c.name);
      const values = columns.map((c) => `quote(${quoted(c)})`).join(` || ',' || `);
      for (const r of db.prepare(`SELECT ${values} AS v FROM ${quoted(m.name)}`).all() as Array<{ v: string }>) {
        out.push(`INSERT INTO ${quoted(m.name)} (${columns.map(quoted).join(",")}) VALUES (${r.v})`);
      }
    }
    return { db: out, wal };
  } finally {
    db.close();
  }
}

function snapshot(root: string): Entry[] {
  const out: Entry[] = [];
  const mask = (s: string) => s.replaceAll(root, "<ROOT>");
  const walk = (dir: string) => {
    for (const name of readdirSync(dir).sort()) {
      const path = join(dir, name);
      const rel = path.slice(root.length + 1);
      if (rel === "bin") continue;
      const stat = lstatSync(path);
      if (stat.isSymbolicLink()) out.push({ path: rel, link: mask(readlinkSync(path)) });
      else if (stat.isDirectory()) {
        out.push({ path: rel, dir: true });
        walk(path);
      } else if (/-(wal|shm)$/.test(name) && existsSync(path.slice(0, -4))) continue;
      else {
        const dumped = name.endsWith(".db") ? dump(path) : null;
        if (dumped) out.push({ path: rel, db: dumped.db.map(mask), wal: dumped.wal });
        else {
          const bytes = readFileSync(path);
          const text = bytes.toString("utf8");
          if (Buffer.from(text, "utf8").equals(bytes)) out.push({ path: rel, text: mask(text) });
          else out.push({ path: rel, b64: bytes.toString("base64") });
        }
      }
    }
  };
  walk(root);
  return out;
}

interface Run {
  tool: "north-star" | "cache-hit-report";
  args: string[];
  env?: Record<string, string>;
  /** No git on PATH. */
  noGit?: boolean;
  /** A database kept open in WAL mode while the tool runs. */
  hold?: string;
}

const cases: unknown[] = [];

function record(name: string, build: (root: string) => Run[]): void {
  const root = newRoot();
  const runs = build(root);
  mkdirSync(join(root, "bin"), { recursive: true });
  writeFileSync(join(root, "bin", "git"), GIT);
  chmodSync(join(root, "bin", "git"), 0o755);
  mkdirSync(join(root, "home-of-user"), { recursive: true });
  const world = snapshot(root);
  // The checkout is what the port is told is its root: never this machine's folder.
  const mask = (s: string) => s.replaceAll(root, "<ROOT>").replaceAll(REPO.replace(/\/$/, ""), "<ROOT>");
  const recorded = runs.map((run) => {
    let holder: Database.Database | undefined;
    if (run.hold) {
      holder = new Database(join(root, run.hold));
      holder.pragma("journal_mode = WAL");
      holder.exec("CREATE TABLE IF NOT EXISTS held (x)");
    }
    const script = run.tool === "north-star" ? "north-star-scorecard.mjs" : "cache-hit-report.mjs";
    const env: Record<string, string> = { PATH: run.noGit ? join(root, "empty") : join(root, "bin"), HOME: join(root, "home-of-user"), TMPDIR: tmpdir(), TZ: "UTC" };
    for (const [k, v] of Object.entries(run.env ?? {})) env[k] = v.replaceAll("<ROOT>", root);
    const child = spawnSync(NODE, [join(REPO, "scripts", "eval", script), ...run.args.map((a) => a.replaceAll("<ROOT>", root))], { cwd: root, env, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
    holder?.close();
    const clock = (s: string) => s.replace(/(North-star scorecard, |"generatedAt": ")\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/, "$1<NOW>");
    // Of a stack only its first line is compared: the frames are Node's.
    let err = mask(child.stderr);
    const trace = /^    at /m.exec(err);
    if (trace) err = err.slice(0, trace.index);
    return { ...run, code: child.status, out: clock(mask(child.stdout)), err };
  });
  cases.push({ name, world, runs: recorded });
  rmSync(root, { recursive: true, force: true });
}

/** The JSON and the text of one scorecard invocation. */
const both = (args: string[], more: Partial<Run> = {}): Run[] => [
  { tool: "north-star", args: [...args, "--json"], ...more },
  { tool: "north-star", args, ...more },
];
const card = (root: string, extra: string[] = [], more: Partial<Run> = {}): Run[] => both(["--home", "<ROOT>/home", "--brain-root", "<ROOT>/brain", ...extra], more);

/* --- the scorecard's own test cases ------------------------------------------ */

function proofHome(root: string, opts: ProofOptions = {}) {
  const home = join(root, "home");
  const memory = join(home, ".strada-memory");
  mkdirSync(memory, { recursive: true });
  seedProof(memory, opts);
  writeFileSync(
    join(home, "strada-brain.log"),
    [
      goodBoot("2099-01-01"),
      providerCall("2027-01-15 23:00:00", "chat-invented"),
      providerCall("2027-01-16 00:00:00", "chat-invented"),
      providerCall("2027-01-16 01:00:00", "chat-invented", false),
      providerCall("2027-01-16 02:00:00"),
      providerCall("2027-01-14 02:00:00", "chat-invented"),
    ].join(""),
  );
  const project = join(root, "BeaconKeeper");
  cleanProject(project);
  seedVault(project, [
    "Packages/Strada.Core/Documentation~/Modules.md",
    "Packages/Strada.Core/Runtime/Bootstrap/Bootstrapper.cs",
    "Packages/Strada.Modules/ScreenModule/Runtime/ScreenService.cs",
    "Packages/Strada.Core/README.md",
    "Assets/Modules/Beacon/Scripts/BeaconService.cs",
  ]);
  mkdirSync(join(root, "upstream", "Strada.Core"), { recursive: true });
  return { home, memory, project };
}
const PROOF = ["--project", "<ROOT>/BeaconKeeper", "--upstream", "<ROOT>/upstream"];
const proof = (name: string, change: (p: ReturnType<typeof proofHome>, root: string) => void = () => {}, opts: ProofOptions = {}, extra: string[] = []) =>
  record(name, (root) => {
    change(proofHome(root, opts), root);
    return card(root, [...PROOF, ...extra]);
  });

function addCampaigns(memory: string, campaigns: Campaign[], judgements: Array<{ campaignId: string; milestoneId: string; mode: string; green: boolean }> = []): void {
  const storage = new CampaignStorage(join(memory, "campaigns.db"));
  try {
    for (const c of campaigns) storage.save(c);
    for (const j of judgements) {
      storage.appendJudgement({
        campaignId: j.campaignId,
        attemptKey: `${j.milestoneId}#1`,
        atMs: T0 - 50 * HOUR,
        input: { milestoneId: j.milestoneId, mode: j.mode, revision: "rev-old", run: RUN, sources: [{ writer: WRITER }] } as never,
        judgement: { green: j.green, basis: "proven", caveats: [] },
      });
    }
  } finally {
    storage.close();
  }
}

function replaceDb(path: string, sql: string): void {
  for (const p of [path, `${path}-wal`, `${path}-shm`]) rmSync(p, { force: true });
  const db = new Database(path);
  try {
    db.exec(sql);
  } finally {
    db.close();
  }
}

function exec(path: string, sql: string, ...params: unknown[]): void {
  const db = new Database(path);
  try {
    if (params.length === 0) db.exec(sql);
    else db.prepare(sql).run(...params);
  } finally {
    db.close();
  }
}

proof("scores what production records: rung 4 fails for want of a construct map, rungs 8 and 9 are not measured, the rest pass");
proof("passes all ten rungs, each on a measured number, once the records production does not write yet are there", undefined, { futureRecords: true });
proof("judges the proof criteria from records, and keeps what no record holds as not measured");
proof("counts the calls of a campaign whose row stopped updating before its sprint did", ({ home, memory }) => {
  const campaigns = new CampaignStorage(join(memory, "campaigns.db"));
  try {
    const run = campaigns.get(PROOF_ID)!;
    campaigns.save({ ...run, updatedAt: T0 + HOUR, milestones: run.milestones.map((m) => ({ ...m, startedAtMs: T0 + HOUR })) });
  } finally {
    campaigns.close();
  }
  const tasks = new TaskStorage(join(memory, "tasks.db"));
  tasks.initialize();
  try {
    tasks.save(task("t-m1-late", T0 + HOUR, { campaignId: PROOF_ID, updatedAt: T0 + 20 * HOUR }));
  } finally {
    tasks.close();
  }
  writeFileSync(join(home, "strada-brain.log"), [goodBoot("2099-01-01"), providerCall("2027-01-15 23:00:00", "chat-invented")].join(""));
});
proof("fails rung 10 when the owner wrote to the campaign's chat while it ran", undefined, { ownerMessageDuringRun: true });
proof("fails rung 1 on a boot older than HEAD", ({ home }) => writeFileSync(join(home, "strada-brain.log"), goodBoot("2000-01-02")));
proof("opens every database read-only: not one byte of the memory directory changes");
proof("prints JSON from the command line");
proof("does not pass rung 9 on a lesson that records no origin session, which is how production writes every lesson");
proof("fails rung 9 when the only exposure went to the run that learned the lesson", undefined, { lessonOrigin: "run-2" });
record("scopes rung 5 to campaigns under the scope gate when no --campaign is given, as rungs 2, 3 and 10 are", (root) => {
  const { memory } = proofHome(root);
  addCampaigns(
    memory,
    [campaign({ id: "campaign_before_gate", state: "done", createdAt: T0 - 100 * HOUR, updatedAt: T0 - 60 * HOUR, milestones: [milestone("m1"), milestone("m2")] })],
    [{ campaignId: "campaign_before_gate", milestoneId: "m1", mode: "shadow", green: true }],
  );
  return [...card(root, PROOF), ...card(root, [...PROOF, "--campaign", "campaign_before_gate"])];
});
proof("still fails rung 5 on a green the gate never proved in a campaign under the gate, and counts only legacy greens out", ({ memory }) =>
  addCampaigns(memory, [
    campaign({
      id: "campaign_gated_bypass",
      createdAt: T0 - 100 * HOUR,
      scopeGateSince: T0 - 90 * HOUR,
      milestones: [milestone("m1", { judgementBasis: "legacy" } as Partial<CampaignMilestone>), milestone("m2")],
    }),
  ]));
proof("counts the greens of a campaign created after the gate first decided that never ran under it", ({ memory }) =>
  addCampaigns(memory, [campaign({ id: "campaign_gate_off", createdAt: T0 + 5 * HOUR, milestones: [milestone("m1")] })]));
proof("makes owner messages and task facts not measured, not a crash, when tasks.db lacks the columns they read", ({ memory }) =>
  replaceDb(
    join(memory, "tasks.db"),
    `CREATE TABLE tasks (id TEXT PRIMARY KEY, chat_id TEXT, campaign_id TEXT, status TEXT, created_at INTEGER);
     INSERT INTO tasks VALUES ('t-m1', 'chat-invented', '${PROOF_ID}', 'completed', ${T0 + HOUR});`,
  ));
proof("makes rung 9's later-run check not measured when instincts has no provenance column", ({ memory }) =>
  replaceDb(
    join(memory, "learning.db"),
    `CREATE TABLE instincts (id TEXT PRIMARY KEY, created_at INTEGER, tags TEXT);
     CREATE TABLE instinct_exposure_log (instinct_id TEXT, session_id TEXT, task_run_id TEXT, shown_at INTEGER);
     CREATE TABLE observations (id TEXT PRIMARY KEY, tool_name TEXT, success INTEGER, timestamp INTEGER);
     INSERT INTO instincts VALUES ('ins-1', ${T0}, '[]');
     INSERT INTO instinct_exposure_log VALUES ('ins-1', 'run-2', 't-m2', ${T0 + HOUR});
     INSERT INTO observations VALUES ('o1', 'unity_build_player', 1, ${T0});`,
  ));
proof("makes the campaign rungs not measured when campaigns.db holds a judgements table of another shape", ({ memory }) =>
  exec(join(memory, "campaigns.db"), "DROP TABLE campaign_judgements; CREATE TABLE campaign_judgements (seq INTEGER PRIMARY KEY, campaign_id TEXT, milestone_id TEXT);"));
proof("makes a vault index of another shape not measured, not a crash", ({ project }) =>
  replaceDb(join(project, ".strada", "vault", "index.db"), "CREATE TABLE vault_files (id INTEGER PRIMARY KEY);"));
record("refuses an unknown --campaign", (root) => {
  proofHome(root);
  return [{ tool: "north-star", args: ["--home", "<ROOT>/home", "--campaign", "campaign_none"] }];
});

const withRetrievals = (name: string, rows: Array<{ id: string; loaded: number }>, legacy = false) =>
  proof(name, ({ memory }) => {
    const db = new Database(join(memory, "learning.db"));
    try {
      db.exec("DROP TABLE retrieval_metrics");
      const loaded = legacy ? "" : "candidates_loaded INTEGER NOT NULL DEFAULT 0,";
      db.exec(
        `CREATE TABLE retrieval_metrics (id TEXT PRIMARY KEY, retrieval_time_ms INTEGER NOT NULL, ${loaded}
           instincts_scanned INTEGER NOT NULL DEFAULT 0, scope_filtered INTEGER NOT NULL DEFAULT 0,
           insights_returned INTEGER NOT NULL DEFAULT 0, recorded_at INTEGER NOT NULL)`,
      );
      for (const r of rows) {
        if (legacy) db.prepare("INSERT INTO retrieval_metrics (id, retrieval_time_ms, instincts_scanned, scope_filtered, insights_returned, recorded_at) VALUES (?, 2, 0, 0, 0, ?)").run(r.id, Date.now() - 1000);
        else db.prepare("INSERT INTO retrieval_metrics (id, retrieval_time_ms, candidates_loaded, instincts_scanned, scope_filtered, insights_returned, recorded_at) VALUES (?, 2, ?, 0, 0, 0, ?)").run(r.id, r.loaded, Date.now() - 1000);
      }
    } finally {
      db.close();
    }
  });
withRetrievals("names learning that was loaded and did not match", [{ id: "a", loaded: 31 }, { id: "b", loaded: 11 }]);
withRetrievals("names a scope that held no learning at all", [{ id: "a", loaded: 0 }, { id: "b", loaded: 0 }]);
withRetrievals("says so when the rows predate the candidate count", [{ id: "a", loaded: 0 }], true);

function logHome(root: string, files: Record<string, string | Buffer>): void {
  const home = join(root, "home");
  mkdirSync(home, { recursive: true });
  for (const [name, body] of Object.entries(files)) writeFileSync(join(home, name), body);
}
const logs = (name: string, files: Record<string, string | Buffer>, more: Partial<Run> = {}) =>
  record(name, (root) => {
    logHome(root, files);
    return card(root, [], more);
  });
const laterBoot = (failure: string) =>
  goodBoot("2099-01-01") + booted("2099-01-02 00:00:00") + logEntry(failure, "2099-01-02 00:00:04", { level: "error", error: "Cannot find package 'invented-dep'" }) + bootReport("2099-01-02 00:00:09");
logs("fails when a later boot failed to load it, whatever an older boot loaded", { "strada-brain.log": laterBoot("Failed to load Strada.MCP tools") });
logs("fails when a later boot refused to load it, whatever an older boot loaded", { "strada-brain.log": laterBoot("Refused to load Strada.MCP from inside the Unity project") });
logs("fails when a later boot found no Strada.MCP install and so logged nothing about it", { "strada-brain.log": goodBoot("2099-01-01") + booted("2099-01-02 00:00:00") + bootReport("2099-01-02 00:00:09") });
const noise = logEntry("Heartbeat", "2099-01-03 00:00:00");
logs("reads the rotated archives, oldest first, when the current file holds no boot", { "strada-brain.log": noise, "strada-brain1.log.gz": gzipSync(goodBoot("2099-01-02")) });
logs("reads the rotated archives, oldest first, when the current file holds no boot (two archives)", {
  "strada-brain.log": noise,
  "strada-brain1.log.gz": gzipSync(booted("2099-01-02 00:00:00") + bootReport("2099-01-02 00:00:09")),
  "strada-brain2.log.gz": gzipSync(goodBoot("2099-01-01")),
});
logs("is not measured when no file holds a boot marker, not failed for a boot that rotated away", { "strada-brain.log": mcpLoaded("2099-01-02 00:00:05") });
logs("is not measured when the newest boot may sit in an archive that cannot be read", {
  "strada-brain.log": logEntry("Heartbeat", "2099-01-03 00:00:00"),
  "strada-brain1.log.gz": Buffer.from("not gzip"),
  "strada-brain2.log.gz": gzipSync(goodBoot("2099-01-01")),
});

record("counts a queued row as unowned, whatever owners its history names", (root) => {
  const memory = join(root, "home", ".strada-memory");
  mkdirSync(memory, { recursive: true });
  const queued = { ...row("R2", "rule", null), ownership: [{ milestoneId: "m2", reason: "covered-section", atMs: T0 }] };
  addCampaigns(memory, [
    campaign({
      id: "campaign_q",
      ideaText: "an invented puzzle about lanterns",
      milestones: [milestone("m1"), milestone("m2", { status: "pending" })],
      requirements: ledger([row("R1", "input", "m1"), queued]) as Campaign["requirements"],
    }),
  ]);
  return card(root);
});

function todayHome(root: string) {
  const home = join(root, "home");
  const memory = join(home, ".strada-memory");
  mkdirSync(memory, { recursive: true });
  seedToday(memory);
  writeFileSync(join(home, "strada-brain.log"), goodBoot("2000-01-02", { bridgeState: "disconnected" }));
  const project = join(root, "Orchard");
  brokenProject(project);
  const upstream = join(root, "upstream");
  mkdirSync(join(upstream, "Strada.Core", "docs"), { recursive: true });
  writeFileSync(join(upstream, "Strada.Core", "docs", "Upgrade.md"), "upstream doc");
  seedVault(project, [
    "Packages/Strada.Core/Runtime/Bootstrap/Bootstrapper.cs",
    "Packages/Strada.Core/docs/Upgrade.md",
    "Packages/Strada.Core/notes/sprint-4-report.md",
    "Assets/Modules/Orchard/Scripts/OrchardService.cs",
  ]);
  return { home, project };
}
const ORCHARD = ["--project", "<ROOT>/Orchard", "--upstream", "<ROOT>/upstream"];
const today = (name: string) => record(name, (root) => (todayHome(root), card(root, ORCHARD)));
today("fails every rung with the number that failed it");
today("measures Strada.Core conformance in the game's own code");
record("does not read framework copies installed under Assets as the game's code", (root) => {
  const { project } = todayHome(root);
  script(project, "Assets/Strada.Modules/Runtime/Screen/ScreenService.cs", "using Strada.Core.Patterns;\nnamespace Strada.Modules.Screen { public sealed class ScreenService : Service { } }\n");
  script(project, "Assets/ThirdParty/Strada.MCP/Runtime/Bridge.cs", "namespace Strada.Mcp { public sealed class OrchardService { } }\n");
  write(project, { "Assets/Strada.Modules/Audio/click.wav": "RIFF", "Assets/Strada.Modules/Audio/click.wav.meta": `fileFormatVersion: 2\nguid: ${guid()}\n` });
  return card(root, ORCHARD);
});
record("finds notes a run wrote into a framework copy, and only with upstream to compare", (root) => {
  todayHome(root);
  return [...card(root, ORCHARD), ...card(root, ["--project", "<ROOT>/Orchard"])];
});
record("reports every rung as not measured, naming the missing source", (root) => {
  mkdirSync(join(root, "home"));
  return card(root);
});
record("counts retrievals that were rolled up past the retention period", (root) => {
  const path = join(root, "learning.db");
  const metrics = new MetricsStorage(path);
  metrics.initialize();
  metrics.close();
  exec(path, "INSERT INTO retrieval_metrics_rollup (day_start, retrievals, retrieval_time_sum, instincts_scanned_sum, insights_returned_sum) VALUES (?, 40, 80, 400, 3)", T0);
  return both(["--home", "<ROOT>/nohome", "--learning-db", "<ROOT>/learning.db", "--brain-root", "<ROOT>/brain"]);
});

/* --- criterion G: the settings tests' cases ---------------------------------- */

interface GArgs {
  spec: string | null;
  project?: ProjectOptions;
  flags?: string[];
  campaign?: Partial<Campaign>;
}
function settings(name: string, list: GArgs[]): void {
  list.forEach((g, i) => {
    record(list.length === 1 ? name : `${name} #${i}`, (root) => {
      const home = join(root, "home");
      const projectRoot = join(root, "GliderSurvey");
      gliderProject(projectRoot, g.project ?? {});
      seedCampaign(join(home, ".strada-memory"), projectRoot, { ...(g.spec === null ? {} : { gddText: g.spec }), ...(g.campaign ?? {}) });
      return card(root, ["--project", "<ROOT>/GliderSurvey", ...(g.flags ?? [])]);
    });
  });
}

settings("passes a landscape game capped at 30 fps on the built-in pipeline when its spec asks for exactly that", [{ spec: gliderSpec("landscape") }]);
settings("fails the same project against a spec asking for portrait, on orientation alone", [{ spec: gliderSpec("portrait") }]);
settings("does not measure what a spec with no platform section does not state, and fails none of it", [{ spec: NO_PLATFORM_SPEC }]);
{
  const rows = ["The game is played in landscape on a laptop.", "The frame rate never exceeds 30 fps.", "Rendering uses the built-in pipeline."].map((text, i) => ({ rid: `R${i}`, encoded: `R${i}`, text, section: "2", line: i + 1, span: { start: 0, end: 1 }, kind: "constant", source: "extracted", ownership: [], status: "open", checks: [], gddRevision: 1 }));
  settings("reads the spec from the ledger rows' own words when the campaign stores no GDD text", [{ spec: null, campaign: { requirements: { ...ledger(rows) } as Campaign["requirements"] } }]);
}
{
  const claims = milestone("m1", { gddClaims: ['GDD frame rate ≥ 90 fps: NOT MEASURED — the play-through recorded no frame timing (GDD: "90 fps")'] });
  settings("takes the frame-rate target from production's own claim lines on the run before the text", [
    { spec: gliderSpec("landscape"), campaign: { milestones: [claims] } },
    { spec: gliderSpec("landscape"), project: { frameRate: "Application.targetFrameRate = 120;" }, campaign: { milestones: [claims] } },
  ]);
}
settings("holds a 120 fps target against the number the game sets, and a 30 fps cap against 60", [
  { spec: gliderSpec("landscape"), project: { frameRate: "Application.targetFrameRate = 60;" } },
  { spec: NO_PLATFORM_SPEC, project: { frameRate: "Application.targetFrameRate = 120;" }, flags: ["--expect-fps", ">=120"] },
]);
settings("reads a named constant, fails a game that sets no frame rate, and does not guess an expression", [
  { spec: gliderSpec("landscape"), project: { members: "private const int SurveyFps = 30;", frameRate: "Application.targetFrameRate = SurveyFps;" } },
  { spec: gliderSpec("landscape"), project: { frameRate: "var calm = Application.targetFrameRate == 30;" } },
  { spec: gliderSpec("landscape"), project: { frameRate: "Application.targetFrameRate = Settings.Fps;" } },
]);
settings("fails a URP project whose spec asks for HDRP, and still checks a scriptable pipeline's asset on every quality level", [
  { spec: NO_PLATFORM_SPEC, project: { pipeline: "urp", levelsWithAsset: 1 }, flags: ["--expect-pipeline", "hdrp"] },
  { spec: NO_PLATFORM_SPEC, project: { pipeline: "hdrp" }, flags: ["--expect-pipeline", "hdrp", "--expect-orientation", "landscape", "--expect-fps", "<=30"] },
  { spec: NO_PLATFORM_SPEC, flags: ["--expect-pipeline", "urp"] },
]);
{
  const orientation = { orientation: 4, autorotate: { portrait: 1, portraitUpsideDown: 0, landscapeRight: 1, landscapeLeft: 1 } };
  const spec = gliderSpec("landscape").replace("- Screen orientation: landscape, held in two hands.", "- The survey plays in either orientation.");
  settings("passes a game that allows both orientations only when its spec allows both", [{ spec, project: orientation }, { spec: gliderSpec("landscape"), project: orientation }]);
}
settings("does not choose between two orientations a spec names; it says so", [
  { spec: ["## 2. Platform", "- Orientation: portrait for the map screen.", "- The flight itself plays in landscape.", "- capped at 30 fps", "- Built-in RP", ""].join("\n") },
]);
record("judges the platform the flags state when there is no campaign, and exits 2 on a value it cannot read", (root) => {
  gliderProject(join(root, "GliderSurvey"));
  mkdirSync(join(root, "empty-home"));
  const args = ["--home", "<ROOT>/empty-home", "--project", "<ROOT>/GliderSurvey", "--brain-root", "<ROOT>/brain", "--json"];
  return [
    { tool: "north-star", args: [...args, "--expect-orientation", "landscape", "--expect-fps", "<=30", "--expect-pipeline", "built-in"] },
    { tool: "north-star", args },
    { tool: "north-star", args: [...args, "--expect-pipeline", "vulkan"] },
  ];
});

/* --- the cache-hit report's test cases --------------------------------------- */

const line = (fields: Record<string, unknown>) => JSON.stringify({ level: "info", service: "strada-brain", message: "Provider call", ...fields });
const cache = (more: string[] = []): Run[] => [
  { tool: "cache-hit-report", args: ["--log", "<ROOT>/strada-brain.log", ...more] },
  { tool: "cache-hit-report", args: ["--log", "<ROOT>/strada-brain.log", ...more, "--json"] },
];
const report = (name: string, files: Record<string, string | Buffer>, runs: Run[] = cache()) =>
  record(name, (root) => {
    for (const [file, body] of Object.entries(files)) writeFileSync(join(root, file), body);
    return runs;
  });

report("rates each label and provider on its own, counts a missing cache field as 0 cached, and reads the rotated archive", {
  "strada-brain1.log.gz": gzipSync(`${line({ timestamp: "2026-11-05 09:00:00", label: "turn", provider: "opencode", inputTokens: 1000, cachedInputTokens: 900 })}\n`),
  "strada-brain.log": [
    line({ timestamp: "2026-11-05 10:00:00", label: "turn", provider: "opencode", inputTokens: 2000, cachedInputTokens: 1500 }),
    line({ timestamp: "2026-11-05 10:01:00", label: "turn", provider: "opencode", inputTokens: 1000 }),
    line({ timestamp: "2026-11-05 10:02:00", label: "streaming", provider: "opencode", inputTokens: 4000 }),
    line({ timestamp: "2026-11-05 10:03:00", label: "turn", provider: "claude", inputTokens: 500, cachedInputTokens: 0 }),
    line({ timestamp: "2026-11-05 10:04:00", label: "turn", provider: "opencode" }),
    JSON.stringify({ timestamp: "2026-11-05 10:05:00", message: "Provider call failed", label: "turn", provider: "opencode" }),
    "2026-11-05 10:06:00 [info] not a json line",
    "",
  ].join("\n"),
});
report("rates a group of reported misses 0%, names the cache fields each group's lines came in, and keeps a group with no field unmeasured", {
  "strada-brain.log": [
    line({ timestamp: "2026-11-05 11:00:00", label: "turn", provider: "opencode", inputTokens: 3000, cachedInputTokens: 0, cacheField: "prompt_cache_hit_tokens" }),
    line({ timestamp: "2026-11-05 11:01:00", label: "turn", provider: "opencode", inputTokens: 1000, cachedInputTokens: 0, cacheField: "prompt_cache_hit_tokens" }),
    line({ timestamp: "2026-11-05 11:02:00", label: "turn", provider: "relay", inputTokens: 2000, cachedInputTokens: 500, cacheField: "prompt_tokens_details.cached_tokens" }),
    line({ timestamp: "2026-11-05 11:03:00", label: "turn", provider: "relay", inputTokens: 2000, cachedInputTokens: 0, cacheField: "prompt_cache_hit_tokens" }),
    line({ timestamp: "2026-11-05 11:04:00", label: "turn", provider: "silent", inputTokens: 1000 }),
  ].join("\n"),
});
report(
  "--since keeps only the calls logged at or after it",
  {
    "strada-brain.log": [
      line({ timestamp: "2026-11-05 09:59:59", label: "turn", provider: "opencode", inputTokens: 1000, cachedInputTokens: 0 }),
      line({ timestamp: "2026-11-05 10:00:00", label: "turn", provider: "opencode", inputTokens: 1000, cachedInputTokens: 800 }),
    ].join("\n"),
  },
  [...cache(["--since", "2026-11-05 10:00:00"]), ...cache()],
);
report("names a log with no provider call, and refuses a bad invocation or a missing log", { "strada-brain.log": `${JSON.stringify({ message: "Bootstrapping Strada Brain" })}\n` }, [
  ...cache(),
  { tool: "cache-hit-report", args: ["--log", "<ROOT>/absent.log"] },
  { tool: "cache-hit-report", args: ["--since", "not a time", "--log", "<ROOT>/strada-brain.log"] },
  { tool: "cache-hit-report", args: ["--unknown"] },
]);

/* --- odd inputs -------------------------------------------------------------- */

const bytesDb = (bytes: string) => bytes;

proof("odd: a database that is not one, an empty one, and a directory where one should be", ({ memory }) => {
  for (const p of ["tasks.db", "learning.db", "campaigns.db"]) for (const s of ["", "-wal", "-shm"]) rmSync(join(memory, p + s), { force: true });
  writeFileSync(join(memory, "campaigns.db"), bytesDb("not a database, only text long enough to be read as a header ........"));
  writeFileSync(join(memory, "tasks.db"), "");
  mkdirSync(join(memory, "learning.db"));
});
record("odd: databases in WAL mode without sidecars, and with them held open", (root) => {
  const { memory } = proofHome(root);
  for (const name of ["campaigns.db", "tasks.db", "learning.db"]) {
    const db = new Database(join(memory, name));
    db.pragma("journal_mode = WAL");
    db.close();
  }
  return [...card(root, PROOF), ...card(root, PROOF, { hold: "home/.strada-memory/tasks.db" })];
});
proof("odd: tables of another shape, one at a time", ({ memory }) => {
  exec(join(memory, "campaigns.db"), "DROP TABLE campaigns; CREATE TABLE campaigns (id TEXT); INSERT INTO campaigns VALUES ('x')");
  exec(join(memory, "learning.db"), "DROP TABLE observations; CREATE TABLE observations (id TEXT); DROP TABLE retrieval_metrics; CREATE TABLE retrieval_metrics (id TEXT)");
});
proof("odd: a campaign row whose JSON columns are broken or of another kind", ({ memory }) => {
  const db = new Database(join(memory, "campaigns.db"));
  try {
    const columns = (db.prepare("PRAGMA table_info(campaigns)").all() as Array<{ name: string }>).map((c) => c.name);
    const json = columns.filter((c) => /json|milestones|requirements|deliver|assum|scope|gdd/i.test(c));
    for (const [i, c] of json.entries()) {
      const value = ["{not json", "7", "null", '"text"', "[null]", "{}"][i % 6];
      try {
        db.prepare(`UPDATE campaigns SET ${quoted(c)} = ?`).run(value);
      } catch {
        // A column that takes no such value stays as it was.
      }
    }
  } finally {
    db.close();
  }
});
proof("odd: task and learning rows holding blobs, huge numbers and names JavaScript objects inherit", ({ memory }) => {
  const db = new Database(join(memory, "tasks.db"));
  try {
    db.prepare("UPDATE tasks SET status = 'constructor', updated_at = ? WHERE rowid = 1").run(2 ** 62);
    db.prepare("UPDATE tasks SET chat_id = ?, status = '__proto__' WHERE rowid = 2").run(Buffer.from("chat-invented"));
  } finally {
    db.close();
  }
  const learning = new Database(join(memory, "learning.db"));
  try {
    learning.prepare("INSERT INTO observations (id, session_id, type, tool_name, success, timestamp) VALUES ('odd', 's', 't', ?, 'yes', ?)").run("toString", "later");
  } catch {
    learning.exec("UPDATE observations SET tool_name = 'toString', success = 'yes'");
  } finally {
    learning.close();
  }
});
logs(
  "odd: boot times are read in the zone of the reader",
  { "strada-brain.log": goodBoot("2027-01-02") },
  { env: { TZ: "America/New_York" } },
);
logs("odd: log lines that are not what they should be", {
  "strada-brain.log": [
    "",
    "null",
    "7",
    '"text"',
    "[]",
    "{",
    JSON.stringify({ message: 7 }),
    JSON.stringify({ message: "Bootstrapping Strada Brain", timestamp: "not a time" }),
    JSON.stringify({ message: "Provider call", timestamp: "2027-01-02 10:00:00", chatId: 7, ok: "no" }),
    JSON.stringify({ message: "Strada.MCP tools loaded", timestamp: "2027-02-30 25:61:61", toolCount: "many", bridgeState: { a: 1 } }),
    "",
  ].join("\r\n"),
});
logs("odd: an archive with two members and trailing zeroes, and a cut one", {
  "strada-brain.log": noise,
  "strada-brain1.log.gz": Buffer.concat([gzipSync(booted("2099-01-02 00:00:00")), gzipSync(bootReport("2099-01-02 00:00:09")), Buffer.alloc(16)]),
  "strada-brain2.log.gz": gzipSync(goodBoot("2099-01-01")).subarray(0, 40),
});
record("odd: bad invocations", (root) => {
  // Both sides then see a source checkout where no --home is given.
  mkdirSync(join(root, ".git"));
  const bad = [["--unknown"], ["--home"], ["--project", "--json"], ["constructor"], ["__proto__"], ["--help"], ["-h"], ["--expect-fps", "0"], ["--expect-fps", ">= 1e3"], ["--expect-orientation", " ANY "], ["--vault"], ["--json", "--home", "<ROOT>/none", "--vault", "<ROOT>/none.db", "--vault", "<ROOT>", "--brain-root", "<ROOT>/brain"]];
  return bad.map((args): Run => ({ tool: "north-star", args }));
});
record("odd: no git on PATH, and a brain root that is no checkout", (root) => {
  logHome(root, { "strada-brain.log": goodBoot("2099-01-01") });
  return [...card(root, [], { noGit: true }), ...both(["--home", "<ROOT>/home", "--brain-root", "<ROOT>/home"])];
});
report("odd: cache-hit lines with wide labels, large and fractional numbers, and inherited names", {
  "strada-brain.log": [
    line({ timestamp: "2026-11-05 10:00:00", label: "😀😀-wide-label-that-is-long", provider: "__proto__", inputTokens: 1e21, cachedInputTokens: 5e20 }),
    line({ timestamp: "2026-11-05 10:00:01", label: "constructor", provider: "toString", inputTokens: 0, cachedInputTokens: 0 }),
    line({ timestamp: "2026-11-05 10:00:02", label: "ünï", provider: "é", inputTokens: 1234567.5, cachedInputTokens: -3, cacheField: "" }),
    line({ timestamp: "2026-11-05 10:00:03", label: 7, provider: null, inputTokens: "10" }),
    line({ timestamp: "bad", label: "a", provider: "b", inputTokens: 10, cacheField: 4 }),
    line({ label: "a", provider: "b", inputTokens: 10, cachedInputTokens: 10 }),
    "Provider call",
  ].join("\n"),
}, [...cache(), ...cache(["--since", "2026-11-05T10:00:01Z"]), ...cache(["--since", "2026-11-05"]), { tool: "cache-hit-report", args: ["--help"] }, { tool: "cache-hit-report", args: ["--log"] }, { tool: "cache-hit-report", args: ["--since"] }, { tool: "cache-hit-report", args: ["--log", "<ROOT>"] }]);
record("odd: C# text the scan must keep apart", (root) => {
  const { project } = todayHome(root);
  script(project, "Assets/Modules/Orchard/Scripts/Odd.cs", [
    "// 😀 class Commented {}",
    'namespace Invented.Orchard { public partial class Odd<T> : MonoBehaviour, IDisposable where T : class {',
    '  string a = @"class InVerbatim : Service { }"; string b = $@"{{ {1} class X }}"; char c = \'"\';',
    '  void Update() { var x = GameObject.Find("y"); FindObjectOfType<Odd<T>>(); Resources.Load("z"); }',
    '  [Inject] private IThing _thing; /* unterminated',
  ].join("\n"));
  script(project, "Assets/Modules/Orchard/Scripts/Bom.cs", "﻿using Strada.Core;\r\nnamespace N { struct S : IComponent { } class Sys : SystemBase { protected override void OnUpdate(float d) {\r\n // nothing\r\n } } }\r\n");
  return card(root, ORCHARD);
});

/** A home whose campaigns.db holds one delivered campaign, written as SQL: any column takes any value. */
function plainHome(root: string, row: { id?: string; projectRoot?: string; requirements?: unknown; input?: unknown }): void {
  const memory = join(root, "home", ".strada-memory");
  mkdirSync(memory, { recursive: true });
  mkdirSync(join(root, "Mill", "Assets"), { recursive: true });
  const id = row.id ?? "'c0'";
  const text = (v: unknown) => `'${JSON.stringify(v).replaceAll("'", "''")}'`;
  const requirements = row.requirements === undefined ? "NULL" : text(row.requirements);
  replaceDb(
    join(memory, "campaigns.db"),
    `CREATE TABLE campaigns (id, chat_id, project_root, state, milestones_json, requirements_json, created_at, updated_at, delivery_reported, scope_gate_since);
     CREATE TABLE campaign_judgements (seq INTEGER PRIMARY KEY, campaign_id, milestone_id, at, mode, green, basis, revision, input_json);
     INSERT INTO campaigns VALUES (${id}, 'chat', ${row.projectRoot ?? "'/invented/mill'"}, 'done', ${text([{ id: "m1", status: "green" }])}, ${requirements}, ${T0}, ${T0 + HOUR}, 1, ${T0});
     INSERT INTO campaign_judgements VALUES (1, ${id}, 'm1', ${T0}, 'on', 1, 'proven', 'rev-b', ${text(row.input ?? {})});`,
  );
  replaceDb(
    join(memory, "tasks.db"),
    `CREATE TABLE tasks (id, chat_id, parent_id, campaign_id, origin, status, created_at, updated_at, completed_at);
     INSERT INTO tasks VALUES ('t1', 'chat', NULL, ${id}, NULL, 'completed', ${T0}, ${T0 + 3 * HOUR}, NULL);`,
  );
}
const plain = (name: string, row: Parameters<typeof plainHome>[1], extra: string[] = []) =>
  record(name, (root) => {
    plainHome(root, row);
    return card(root, extra);
  });
plain("odd: an admitted acceptance run with neither a total nor the tests it expected", { input: { run: { admitted: true, revision: "rev-b", total: null }, sources: [{ writer: WRITER }] } });
plain("odd: a campaign whose id is a blob", { id: "x'633000ff'" });
plain("odd: a campaign whose project root is a blob", { projectRoot: "x'4d696c6c'" }, ["--project", "<ROOT>/Mill"]);
plain("odd: a campaign with no project root", { projectRoot: "NULL" }, ["--project", "<ROOT>/Mill"]);
plain("odd: a numbering gap with a series that has no text and a missing list that is none", { requirements: { rows: [], numberingGaps: [{ series: { toString: 1 }, missing: "3" }] } });
record("odd: vault indexes whose embedding mode is a blob, a number and nothing", (root) => {
  for (const [name, mode] of [["a", "x'4142'"], ["b", "5"], ["c", "NULL"]]) {
    replaceDb(join(root, `${name}.db`), `CREATE TABLE vault_files (path); INSERT INTO vault_files VALUES ('${name}.cs'); CREATE TABLE vault_meta (key, value); INSERT INTO vault_meta VALUES ('embedding_mode', ${mode});`);
  }
  return card(root, ["a", "b", "c"].flatMap((name) => ["--vault", `<ROOT>/${name}.db`]));
});

/* --- single functions -------------------------------------------------------- */

const calls: unknown[] = [];
const call = (fn: string, args: unknown[], run: () => unknown) => {
  try {
    calls.push({ fn, args, value: run() });
  } catch (err) {
    calls.push({ fn, args, error: (err as Error).message });
  }
};
const api = ns as unknown as Record<string, (...a: never[]) => unknown>;
for (const text of [
  'var url = "http://x/{"; var c = \'{\'; Call(); // trailing { comment\nvar v = @"line ""quoted"" }"; /* block { */ Next();\nvar i = $"{name} }"; Last();',
  '"open', "'open", "@\"open", "/* open", "// only", "$@\"a\"\"b\"x", "@$\"a\"y", '"a\\"b"z', "'\\''w", "x = a / b / c;", '$"{a["k"]}"', '"line\nbreak" end', "😀/*😀*/😀", "@@\"x\"", "$$\"{{x}}\"", '"""raw "quoted" text"""',
]) call("stripCSharp", [text], () => api.stripCSharp(text as never));
for (const text of [
  "Orientation — landscape", "A portrait-only layout for phones.", "| Screen orientation | Landscape |", "Supports portrait and landscape.",
  "The keeper's portrait sits beside each letter; old letters are held in portrait frames.", "Runs at no more than 24 fps on battery", "Smooth play at 75 frames per second",
  "Built on the High Definition Render Pipeline", "Uses URP for its 2D lights", "a leaking faucet is not a pipeline", "60 FPS minimum, max 30 fps in menus, 90fps, ≤ 45 fps, >= 50 fps, 30-60 fps, 1000 fps, 0 fps",
  "LANDSCAPE MODE only. portrait orientation too. Either portrait or landscape.", "İstanbul — Orientation: portrait\u2028plays in landscape", "built-in render pipeline, Universal RP and HDRP", "",
]) call("readSpecPlatform", [text], () => api.readSpecPlatform(text as never));
for (const flags of [
  { expectOrientation: "Landscape", expectFps: "<=30", expectPipeline: "builtin" }, { expectFps: "48" }, { expectOrientation: "diagonal" }, { expectFps: "fast" }, { expectPipeline: "vulkan" },
  { expectFps: " ≥ 60 FPS " }, { expectFps: "=30fps" }, { expectFps: "-1" }, { expectPipeline: " Built-In " }, { expectPipeline: "URP" }, { expectOrientation: "PORTRAİT" }, {},
]) call("parseExpectations", [flags], () => api.parseExpectations(flags as never));
for (const args of [[0], [1], [2], [3], [4], [4, {}], [4, { portrait: 0, portraitUpsideDown: 0, landscapeRight: 0, landscapeLeft: 0 }], [4, { portrait: 1, landscapeLeft: 1 }], [4, { portraitUpsideDown: 1 }], [5], [-1], [null]] as unknown[][]) {
  call("screenOrientationOf", args, () => api.screenOrientationOf(...(args as never[])));
}
for (const path of [
  "D:\\work\\p\\Packages\\Submodules\\Strada.Core\\Runtime\\Bootstrap\\GameBootstrapper.cs", "/w/p/Packages/Strada.Core/README.md", "/w/p/Packages/Strada.Core/Documentation~/x.md", "/w/p/Assets/Modules/A/B.cs",
  "/w/p/Assets/Strada.Modules/Runtime/x.cs", "/w/p/Packages/com.strada.mcp@1.0.0/x.md", "Strada.Core", "", "/w/p/Library/PackageCache/com.strada.core@abc/Runtime/x.cs",
]) call("classifyVaultPath", [path], () => api.classifyVaultPath(path as never, {} as never));

writeFileSync(OUT, `${JSON.stringify({ cases, calls }, null, 1)}\n`);

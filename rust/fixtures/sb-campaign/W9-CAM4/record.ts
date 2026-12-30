// Records parts of CampaignManager (campaign-manager.ts) over invented projects: the run spec, the
// player build, the player runs, the tree fingerprint, the git probes and the milestone commit,
// and the scope gate. The verification, git-less collaborators and other parts are stand-ins; the
// clock is pinned.
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import { createRequire, syncBuiltinESMExports } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

// Every string fed to a hash is kept: the fingerprint's lines are what is compared, its stamps
// being the machine's.
const crypto = createRequire(import.meta.url)("node:crypto");
let hashed: string[] | undefined;
const createHash = crypto.createHash;
crypto.createHash = (...args: unknown[]) => {
  const hash = createHash(...args);
  const update = hash.update.bind(hash);
  hash.update = (data: unknown, ...rest: unknown[]) => {
    if (hashed && typeof data === "string") hashed.push(data);
    update(data, ...rest);
    return hash;
  };
  return hash;
};
syncBuiltinESMExports();

const { CampaignManager } = await import("../../../../src/campaign/campaign-manager.js");
const { CampaignStorage } = await import("../../../../src/campaign/campaign-storage.js");
const { buildLedger } = await import("../../../../src/campaign/requirement-ledger.js");
const { ProviderHealthRegistry } = await import("../../../../src/agents/providers/provider-health.js");

const T0 = 1_800_000_000_000;
Date.now = () => T0;
const record = recorder("sb-campaign/W9-CAM4");

interface Setup {
  gdd?: string;
  files?: [string, string][];
  git?: boolean;
  gate?: string;
  receipts?: boolean;
  /** Fields put on the one milestone, or a whole ladder. */
  milestone?: Record<string, unknown>;
  ladder?: Record<string, unknown>[];
  campaign?: Record<string, unknown>;
  ledger?: boolean;
  builder?: boolean;
  player?: boolean;
  runner?: boolean;
  author?: boolean;
}

const git = (cwd: string, ...args: string[]): string =>
  execFileSync("git", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

/** A file of the project, its stamp the pinned clock's. */
function write(project: string, rel: string, content: string): void {
  const at = join(project, rel);
  mkdirSync(dirname(at), { recursive: true });
  writeFileSync(at, content);
  utimesSync(at, T0 / 1000, T0 / 1000);
}

async function world(setup: Setup, body: (w: any) => Promise<unknown>): Promise<unknown> {
  Math.random = random(7);
  ProviderHealthRegistry.resetInstance();
  const root = realpathSync(mkdtempSync(join(tmpdir(), "cam4-")));
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  for (const [rel, content] of setup.files ?? []) write(project, rel, content);
  if (setup.git) {
    git(project, "init", "-q", "-b", "main");
    git(project, "config", "user.name", "Recorder");
    git(project, "config", "user.email", "recorder@example.invalid");
    git(project, "config", "commit.gpgsign", "false");
    git(project, "add", "-A");
    git(project, "commit", "-q", "--allow-empty", "-m", "baseline");
  }
  const log: unknown[] = [];
  const script: any = { verdicts: [], builds: {}, runs: [], suite: {}, tasks: {}, prose: false, review: { reopened: [], added: [], disclosed: [], changed: 0 }, compile: {}, submitThrows: false };
  const storage = new CampaignStorage(join(root, "campaigns.db"));
  const side = new Database(join(root, "campaigns.db"));
  const taskManager: any = {
    on() {}, off() {},
    getStatus: (id: string) => script.tasks[id] ?? null,
    findLatestLineageTask: (id: string) => script.tasks[id] ?? null,
    findLineageRootId: (id: string) => (script.tasks[id] ? id : null),
    lineageHasDeliberateStop: () => false,
    listLiveInLineage: () => [],
    listTasks: () => [],
  };
  let runs = 0;
  const options: any = {
    storage, planner: {}, taskManager, projectRoot: project,
    messenger: async (_chat: string, markdown: string) => void log.push(["tell", markdown]),
    scopeGateMode: setup.gate ?? "on",
    receiptsExpected: setup.receipts,
  };
  if (setup.builder) {
    options.buildPlayer = async (_root: string, target: string | undefined, runId: string | undefined) => {
      log.push(["build", target ?? null, runId ?? null]);
      const answer = script.builds[target ?? "any"];
      if (answer?.throws) throw new Error(answer.throws);
      return structuredClone(answer ?? { ran: false, detail: "no module" });
    };
  }
  if (setup.player) {
    options.runPlayer = async (_root: string, artifact: string, spec: unknown, dispatch: any) => {
      log.push(["play", artifact.replaceAll(project, "<project>"), spec ?? null, dispatch?.runId ?? null, dispatch?.target ?? null]);
      const run = script.runs.shift() ?? {};
      if (run.verdict !== undefined) write(project, "Recordings/player-playthrough/playthrough-verdict.json", typeof run.verdict === "string" ? run.verdict : JSON.stringify(run.verdict));
      if (run.throws !== undefined) throw new Error(run.throws);
      return run.receipt === undefined ? undefined : { receipt: run.receipt };
    };
  }
  if (setup.runner) {
    options.runAcceptanceSuite = async (_root: string, runId: string, filter: { testFilter?: string }) => {
      const names = (filter.testFilter ?? "").split(";").filter(Boolean);
      log.push(["suite", runId, names]);
      const answer = script.suite;
      if (answer.throws) throw new Error(answer.throws);
      const outcome = (name: string): string => answer.outcomes?.[name.slice(name.lastIndexOf(".") + 1, name.lastIndexOf(".") + 5)] ?? "pass";
      // A flaky row fails once and passes when asked again alone.
      const failed = names.filter((n) => outcome(n) === "fail" || (outcome(n) === "flaky" && ++runs === 1));
      const skipped = names.filter((n) => outcome(n) === "skip");
      if (!answer.noRecord) {
        write(project, "Recordings/tests/playmode-last.json", JSON.stringify({
          runId: answer.foreign ? "someone-else" : runId, measuredAt: new Date(T0).toISOString(), total: names.length - skipped.length,
          passed: names.length - failed.length - skipped.length, failed: failed.length, skipped: 0, failedNames: failed, unfiltered: false, filter: filter.testFilter,
        }));
      }
      const content = answer.content ?? (failed.length ? `Failed:\n${failed.map((n) => `  ${n}\n    ${answer.message ?? "Expected: 10\n    But was: 12"}`).join("\n")}\n` : "All tests passed");
      return { content };
    };
  }
  if (setup.author) {
    const body = (row: any) => ({ rid: row.rid, observe: `Probe.Value("${row.label}")`, body: `Assert.IsTrue(Probe.Flag("${row.label}"));` });
    const answer = (rows: any[]) => ({ checks: rows.map(body), unbound: [], faulted: [], writer: { provider: "p", model: "writer-1", independence: "different-model" } });
    options.acceptanceAuthor = {
      describe: () => "writer-1",
      write: async (rows: any[]) => (log.push(["author", "write", rows.map((r) => r.label)]), answer(rows)),
      regenerate: async (row: any, problems: string[]) => (log.push(["author", "regenerate", row.label, problems]), answer([row])),
      repairCompile: async (file: any, errors: any[], ctx: any) => (log.push(["author", "repairCompile", file.path, errors.length]), answer(ctx.rows)),
      rebind: async (row: any) => (log.push(["author", "rebind", row.label]), answer([row])),
      revise: async (row: any, _body: string, reason: string) => (log.push(["author", "revise", row.label, reason]), answer([row])),
    };
  }
  const manager: any = new CampaignManager(options);
  manager.projectHistory = () => {};
  manager.submitCurrentMilestone = (c: any, o?: { countAttempt?: boolean }) => {
    log.push(["part", "submit", c.currentMilestone, o?.countAttempt ?? null]);
  };
  manager.onMilestoneOutcome = async (_c: any, m: any, status: string, output: string, o: any) =>
    void log.push(["part", "outcome", m.id, status, output, o?.countAttempt ?? null]);
  manager.treeForClosure = () => ({ revision: "rev1", dirty: false, tracked: true, unknown: false, forClosure: "rev1" });
  manager.changedOnlyProse = () => script.prose;
  manager.gatherIndependentReview = async () => structuredClone(script.review);
  let tickets = 0;
  manager.underTicket = async (campaign: unknown, _m: unknown, binding: any, run: any) => {
    if (!campaign) return (await run("")).value;
    log.push(["ticket", binding.kind, binding.medium, binding.target ?? null, binding.artifactPath?.replaceAll(project, "<project>") ?? null, binding.requestedSessions ?? null]);
    return (await run(`run-${++tickets}`)).value;
  };
  const milestone = { id: "m1", title: "Sprint 1 — loop", prompt: "Build the loop.", status: "running", attempts: 1, ...setup.milestone };
  const campaign: any = {
    id: "c1", chatId: "chat", channelType: "cli", userId: "u", projectRoot: project, draftAttempts: 0, state: "executing", currentMilestone: 0,
    createdAt: T0, updatedAt: T0, milestones: setup.ladder ?? [milestone], ...(setup.gdd === undefined ? {} : { gddText: setup.gdd }), ...setup.campaign,
  };
  if (setup.ledger) {
    const sha = createHash("sha256").update(setup.gdd!).digest("hex");
    campaign.gddSha256 = sha;
    campaign.gddRevision = 1;
    campaign.requirements = buildLedger({ gddText: setup.gdd!, gddSha256: sha, gddRevision: 1 } as any, campaign.milestones, { atMs: T0 } as any).ledger;
  }
  storage.save(campaign);
  const row = () => {
    const stored = side.prepare("SELECT * FROM campaigns").get() as Record<string, unknown>;
    // Written by the original and read by nothing: the port leaves them out (W6-22).
    const ladder = JSON.parse(stored.milestones_json as string);
    for (const m of ladder) {
      delete m.acceptanceFile;
      delete m.timeBoxSplitFrom;
    }
    return { ...stored, milestones_json: JSON.stringify(ladder) };
  };
  const stored = row();
  const mask = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null).replaceAll(project, "<project>"));
  const held = storage.get("c1")!;
  const w = {
    manager, project, script, log, mask, write: (rel: string, content: string) => write(project, rel, content),
    campaign: held,
    milestone: () => held.milestones[0]!,
    /** The stored row, after the campaign in hand is saved over it. */
    stored: () => {
      manager.persist(held);
      return mask(row());
    },
    judgements: () => mask(side.prepare("SELECT milestone_id, attempt_key, at, mode, green, state, basis, revision, reasons_json, caveats_json, input_json, input_sha256 FROM campaign_judgements ORDER BY rowid").all()),
    sources: () => mask(side.prepare("SELECT milestone_id, path, sha256, meta_json, written_at FROM campaign_acceptance ORDER BY path").all()),
  };
  try {
    const out = await body(w);
    return { row: mask(stored), out };
  } finally {
    await manager.dispose();
    side.close();
    rmSync(root, { recursive: true, force: true });
  }
}

/** One case: the setup, the steps the replay repeats, and what the original answered. */
async function scenario(name: string, setup: Setup, steps: unknown[][]): Promise<void> {
  const answer: any = await world(setup, async (w) => {
    const results: unknown[] = [];
    for (const [op, ...args] of steps as [string, ...any[]][]) {
      w.log.length = 0;
      let out: unknown = null;
      let error: string | null = null;
      try {
        out = await step(w, op, args);
      } catch (err) {
        error = (err as Error).message;
      }
      results.push({ out: w.mask(out), error, log: w.mask(w.log) });
    }
    return results;
  });
  record.case(name, "scenario", { setup, steps, row: answer.row }, () => answer.out);
}

async function step(w: any, op: string, args: any[]): Promise<unknown> {
  const { manager, campaign, project, script } = w;
  switch (op) {
    case "file":
      w.write(args[0], args[1]);
      return null;
    case "remove":
      rmSync(join(project, args[0]), { recursive: true, force: true });
      return null;
    case "link":
      mkdirSync(dirname(join(project, args[0])), { recursive: true });
      symlinkSync(args[1], join(project, args[0]));
      return null;
    case "script":
      Object.assign(script, structuredClone(args[0]));
      return null;
    case "fingerprint": {
      hashed = [];
      const value: string = manager.projectFingerprint();
      // The last lines are this walk's: a file's own digest is fed bytes, never a string.
      const lines = hashed.map((l) => l.replace(/^(.*:\d+:\d+):\d+(:bytes=[0-9a-f]+)?\n$/s, "$1:<ctime>$2\n"));
      hashed = undefined;
      return { kind: value.slice(0, 3), length: value.length, lines };
    }
    case "spec":
      return manager.playerRunSpec(campaign, args[0] === undefined || args[0] === null ? undefined : join(project, args[0]));
    case "oneRun":
      return manager.sessionsOneRunAsksFor(campaign);
    case "build": {
      const built = await manager.measureBuild(campaign);
      w.milestone().buildVerdict = built;
      return { stored: w.stored() };
    }
    case "playerRun": {
      const build = { ...args[0], ...(args[0].artifactPath === undefined ? {} : { artifactPath: join(project, args[0].artifactPath) }) };
      if (build.artifacts) build.artifacts = build.artifacts.map((a: any) => ({ ...a, artifactPath: join(project, a.artifactPath) }));
      const { unrunnableHere, missingRunner, ...verdict } = await manager.measurePlayerRun(w.milestone(), build, campaign);
      w.milestone().playerPlaythrough = verdict;
      return { unrunnableHere: unrunnableHere ?? null, missingRunner: missingRunner ?? null, stored: w.stored() };
    }
    case "playthrough":
      return manager.measurePlaythrough(w.milestone()).found;
    case "probes":
      return [
        /^[0-9a-f]{40}$/.test(await manager.projectRevisionAsync()),
        await manager.projectIsDirtyAsync(),
        await manager.projectRepoStateAsync(),
      ];
    case "commit": {
      const note: string = await manager.commitMilestoneWork(campaign, w.milestone());
      const inside = (() => {
        try {
          return git(project, "log", "--format=%s%n%b--", "--name-status").replace(/\n+/g, "\n");
        } catch {
          return null;
        }
      })();
      const status = (() => {
        try {
          return git(project, "status", "--porcelain");
        } catch {
          return null;
        }
      })();
      return { note: note.replace(/\b[0-9a-f]{7,40}\b/g, "<sha>"), commits: w.milestone().commits?.length ?? 0, log: inside, status };
    }
    case "repoChanged":
      return manager.repoChangedSince(w.milestone());
    case "git":
      git(project, ...(args as string[]));
      return null;
    case "ensureAcceptance": {
      const checks = await manager.ensureAcceptance(campaign, w.milestone());
      return { faults: [...checks.faults], unbound: [...checks.unbound], sources: w.sources(), stored: w.stored() };
    }
    case "scope": {
      const [compile, gates, output] = args;
      const checks = await manager.ensureAcceptance(campaign, w.milestone());
      const measured = await manager.measureScope(campaign, w.milestone(), {
        gates, compile, tamper: [], checks, output,
      });
      const applied = manager.scopeGateMode === "on" ? await manager.applyScopeVerdict(campaign, campaign.milestones[campaign.currentMilestone], measured, { isLast: campaign.currentMilestone >= campaign.milestones.length - 1, output }) : "continue";
      const proofs = manager.scopeDeliveryProofsOf(campaign, measured);
      return { green: measured.judgement.green, revision: measured.revision, applied, proofs, sources: w.sources(), judgements: w.judgements(), stored: w.stored() };
    }
    case "split": {
      const split = manager.splitTimeBox(campaign, w.milestone(), args[0]);
      return split === undefined ? null : { kept: split.kept.map((r: any) => r.rid), moved: split.moved.map((r: any) => r.rid), into: split.into, stayed: split.stayed.map((r: any) => r.rid), stored: w.stored() };
    }
    case "review": {
      const gate = await manager.reviewAsGate(campaign, w.milestone());
      return { ...gate, stored: w.stored() };
    }
    default:
      throw new Error(`unknown step ${op}`);
  }
}

const gates = { visualEvidence: "pass", noWork: "pass", art: "pass", prosOnly: "pass" };
const ran = { ran: true, ok: true };

// ---- the tree fingerprint ----
await scenario("fingerprint: a tree with skipped folders, links and names out of code-point order", {
  files: [
    ["Assets/b.cs", "b"], ["Assets/B2.cs", "B"], ["Assets/\u{1D400}.txt", "surrogate"], ["Assets/\uFF21.txt", "wide"],
    ["Assets/node_modules/x.js", "no"], ["Assets/Library/kept.txt", "kept below the root"], ["Library/no.txt", "no"], ["Temp/no", "no"],
    ["Recordings/no.txt", "no"], ["docs/GDD.md", "# G"], ["z", ""],
  ],
}, [["fingerprint"], ["link", "Assets/zLink", "../docs"], ["link", "Assets/aLoop", ".."], ["fingerprint"], ["link", "Assets/dead", "nowhere"], ["fingerprint"], ["remove", "Assets/dead"], ["fingerprint"]]);

// ---- the run spec ----
const documents: [string, string][] = [
  ["no text", ""],
  ["rounds, levels and a boot budget", "# Game\nThe game has 13 levels. Each round must last at least 90 seconds. The player wins by clearing the board and loses when time runs out. It must boot in under 40 seconds."],
  ["an action budget", "Each level allows 200 moves per level. There are 3 levels. A session lasts 2 minutes."],
  ["a round too long to fit one run", "There are 30 levels. Each round lasts 25 minutes. The player wins or loses."],
  ["an endless game", "An endless sandbox. Keep building for as long as you like."],
  ["a labelled duration", "Session length\n4 minutes\nLevels\n8 levels"],
];
for (const [name, gdd] of documents) {
  await scenario(`spec: ${name}`, { gdd }, [["spec"], ["oneRun"]]);
}
await scenario("spec: the catalogue and coverage of the artifact built", {
  gdd: documents[1]![1],
  files: [["Builds/game.bin", "artifact"]],
  campaign: { verifiedSessions: { artifact: "stale", indices: [1, 2] } },
  milestone: { playthroughVerdict: { found: true, sessionCount: 13 } },
}, [["spec", "Builds/game.bin"], ["spec"], ["oneRun"]]);

// ---- the player build ----
const built = (target: string, path: string, more: object = {}) => ({ ran: true, ok: true, target, artifactPath: path, ...more });
await scenario("build: no builder, two platforms asked", { gdd: "Release on Windows and Linux." }, [["build"]]);
await scenario("build: no platform named", { gdd: "A puzzle.", builder: true }, [["script", { builds: { any: built("StandaloneOSX", "/out/a.app") } }], ["build"]]);
await scenario("build: two platforms, one artifact path", { gdd: "Release on Windows and Linux.", builder: true }, [
  ["script", { builds: { windows: built("StandaloneWindows64", "/out/game.exe"), linux: built("StandaloneLinux64", "/out/game.exe") } }], ["build"],
]);
await scenario("build: the wrong platform answers, and a thrown builder", { gdd: "Release on Windows and Linux.", builder: true }, [
  ["script", { builds: { windows: built("StandaloneOSX", "/out/a.app", { reasons: ["r"] }), linux: { throws: "editor crashed" } } }], ["build"],
]);
await scenario("build: a failed build keeps its reasons", { gdd: "A Windows game.", builder: true }, [
  ["script", { builds: { windows: { ran: true, ok: false, reasons: ["CS0103"], target: "StandaloneWindows64" } } }], ["build"],
]);

// ---- the player runs ----
const verdict = (over: Record<string, unknown> = {}, record: Record<string, unknown> = {}) => ({
  ok: true, reasons: [], measuredAt: new Date(T0).toISOString(),
  record: { outcome: "Won", reachedOutcome: true, actions: 30, session: 1, sessionCount: 13, sessions: [{ index: 1, outcome: "Won", reachedOutcome: true, identityVerified: true, seconds: 90, actions: 30 }], ...record },
  frames: { count: 5, flat: 0, maxMotionShare: 0.3 }, perf: { medium: "player", playSeconds: 90, playFrames: 5400, avgFps: 60, worstFrameMs: 33, bootSeconds: 4 }, ...over,
});
const levels = documents[1]![1];
const artifact = { ran: true, ok: true, target: "StandaloneLinux64", artifactPath: "Builds/game.x86_64" };
const playing = { gdd: levels, player: true, files: [["Builds/game.x86_64", "elf"], ["Builds/other.exe", "mz"]] as [string, string][] };
await scenario("play: no runner", { gdd: levels }, [["playerRun", artifact]]);
await scenario("play: nothing built", playing, [["playerRun", { ran: false }]]);
await scenario("play: batches until a run fails, the worst timing kept", playing, [
  ["script", { runs: [
    { verdict: verdict({ perf: { medium: "player", playSeconds: 90, playFrames: 900, avgFps: 10, worstFrameMs: 400, bootSeconds: 9 } }) },
    { verdict: verdict({}, { session: 2, sessions: [{ index: 2, outcome: "Won", reachedOutcome: true, identityVerified: true, seconds: 90, actions: 30 }] }) },
    { verdict: verdict({ ok: false, reasons: ["crashed at level 3"] }, { sessions: [] }) },
  ] }],
  ["playerRun", artifact],
  ["spec", "Builds/game.x86_64"],
]);
await scenario("play: a second target, its own rounds", playing, [
  ["script", { runs: [{ verdict: verdict({}, { sessionCount: 1 }) }, { throws: "Builds/other.exe is not a player this machine can run — nothing was played" }] }],
  ["playerRun", { ...artifact, artifacts: [{ target: "linux", artifactPath: "Builds/game.x86_64" }, { target: "windows", artifactPath: "Builds/other.exe" }] }],
]);
await scenario("play: a green verdict after a reported failure", playing, [
  ["script", { runs: [{ verdict: verdict(), throws: "adapter timeout" }] }], ["playerRun", artifact],
  ["script", { runs: [{ verdict: "not json" }] }], ["playerRun", artifact],
  ["script", { runs: [{ throws: "boom" }] }], ["playerRun", artifact],
]);
await scenario("play: a verdict that cannot be cleared", playing, [["file", "Recordings/player-playthrough/playthrough-verdict.json/inside", "x"], ["playerRun", artifact]]);
await scenario("play: the editor verdict of this sprint", { gdd: levels }, [["playthrough"], ["file", "Recordings/playthrough/playthrough-verdict.json", JSON.stringify(verdict())], ["playthrough"]]);

// ---- git probes and the milestone commit ----
await scenario("git: no repository", { files: [["a.txt", "a"]] }, [["probes"], ["commit"], ["repoChanged"]]);
await scenario("git: a clean tree, then dirty, then committed", { git: true, files: [["Assets/a.cs", "a"], [".gitignore", "Library/\n"]], milestone: { taskId: "t1" } }, [
  ["probes"], ["commit"], ["script", { tasks: { t1: { id: "t1", createdAt: 1 } } }], ["repoChanged"],
  ["file", "Assets/a.cs", "changed"], ["file", "Assets/new file.cs", "new"], ["file", "Library/skip.bin", "x"], ["file", "Recordings/frame.png", "png"],
  ["probes"], ["commit"], ["probes"], ["script", { tasks: { t1: { id: "t1", createdAt: 9_999_999_999_999 } } }], ["repoChanged"],
]);

// ---- the scope gate ----
const gdd = "# Lighthouse\n\n## 3. Loop\n\n- G-01: The keeper must light the lamp within 10 seconds of nightfall.\n- G-02: The lamp must burn for exactly 90 seconds per flask.\n- G-03: Three wrecks must end the run.\n";
const gated: Setup = {
  gdd, git: true, ledger: true, runner: true, author: true,
  files: [["Assets/Game/Game.cs", "class Game {}"], ["Packages/manifest.json", "{\"dependencies\":{\"com.strada.core\":\"1.0.0\"}}"], ["Assets/Game/Game.asmdef", "{\"name\":\"Game\",\"references\":[\"Strada.Core\"]}"]],
  milestone: { coveredSections: ["3. Loop"], taskId: "t1", taskIds: ["t1"], attemptStartedAtMs: T0 },
  ladder: undefined,
};
const next = { id: "m2", title: "Sprint 2", prompt: "Polish.", status: "pending", attempts: 0 };
const two = (milestone: object = {}): Setup => ({ ...gated, ladder: [{ id: "m1", title: "Sprint 1 — loop", prompt: "Build the loop.", status: "running", attempts: 1, ...gated.milestone, ...milestone }, next] });
const fails = { outcomes: { R001: "fail" } };
const scope = (compile: object = ran, g: object = gates, output = "done") => ["scope", compile, g, output];

await scenario("scope: every row passes", two(), [scope()]);
await scenario("scope: a red row bounces free, then charged, then parks", two(), [
  ["script", { suite: fails }], scope(), scope(), scope(), scope(), scope(),
]);
await scenario("scope: the last milestone parks and goes on", { ...gated, milestone: { ...gated.milestone, scopeBounces: 5 } }, [["script", { suite: fails }], scope()]);
await scenario("scope: the compile did not run", two(), [scope({ ran: false, ok: false, detail: "no editor" }), scope({ ran: false, ok: false, detail: "no editor" }), scope({ ran: false, ok: false, detail: "no editor" })]);
await scenario("scope: the compile failed", two(), [scope({ ran: true, ok: false, errors: 2, detail: "CS0103" })]);
await scenario("scope: a refused compile receipt", two(), [scope({ ran: true, ok: true, refused: "the compile receipt was refused" })]);
await scenario("scope: a failed gate over green rows", two(), [scope(ran, { ...gates, art: "fail", visualEvidence: "not-armed" })]);
await scenario("scope: a run the record does not name", two(), [["script", { suite: { foreign: true } }], scope()]);
await scenario("scope: a run that wrote no record, and a runner that throws", two(), [["script", { suite: { noRecord: true } }], scope(), ["script", { suite: { throws: "bridge down" } }], scope()]);
await scenario("scope: a flaky row and a skipped row", two(), [["script", { suite: { outcomes: { R002: "flaky", R003: "skip" } } }], scope()]);
await scenario("scope: a check bound to nothing the game registers", two(), [["script", { suite: { outcomes: { R001: "fail" }, message: "StradaHarness: no service of type Lamp is registered" } }], scope()]);
await scenario("scope: the worker disputes a check", two(), [["script", { suite: fails }], scope(ran, gates, "DISPUTE G-01: the lamp is lit by the dusk event")]);
await scenario("scope: shadow mode measures and decides nothing", { ...two(), gate: "shadow" }, [["script", { suite: fails }], scope()]);
await scenario("scope: no runner is wired", { ...two(), runner: false }, [scope()]);
await scenario("scope: no writer is wired", { ...two(), author: false }, [scope()]);
await scenario("scope: the time box splits the open rows", two(), [["split", 1], ["split", 2]]);
await scenario("scope: the last milestone keeps what would move", gated, [["split", 1]]);
await scenario("scope: a review reopens and adds", two(), [
  ["review"],
  ["script", { review: { reopened: ["req-nobody"], added: ["req-more"], disclosed: [], changed: 2 } }],
  ["review"],
]);

record.write();

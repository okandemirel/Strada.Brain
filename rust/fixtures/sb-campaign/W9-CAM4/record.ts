// Records parts of CampaignManager (campaign-manager.ts) over invented projects: the run spec, the
// player build, the player runs, the tree fingerprint, the git probes and the milestone commit,
// and the scope gate. The verification, git-less collaborators and other parts are stand-ins; the
// clock is pinned.
//   node rust/crates/sb-replay/node/record.mjs <this file> <fixture.json>
import { createRequire, syncBuiltinESMExports } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync, existsSync, readdirSync, chmodSync } from "node:fs";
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
const { artifactDigest } = await import("../../../../src/campaign/evidence-ledger.js");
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

const listed = (dir: string): string[] =>
  existsSync(dir) ? readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1)).flatMap((e) => (e.isDirectory() ? listed(join(dir, e.name)) : [join(dir, e.name)])) : [];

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
  // A git first on PATH that writes down what it was asked, and answers `status` with scripted text.
  const fake = join(root, "fake");
  const path = process.env.PATH!;
  if (setup.fakeGit !== undefined) {
    const real = execFileSync("sh", ["-c", "command -v git"], { encoding: "utf8" }).trim();
    write(fake, "git", `#!/bin/sh\ndir=$(dirname "$0")\nline=""\nfor a in "$@"; do line="$line[$(printf '%s' "$a" | tr '\\n' '~')]"; done\nprintf '%s\\n' "$line" >> "$dir/argv"\ncase " $* " in *" status "*) if [ -f "$dir/status" ]; then cat "$dir/status"; exit 0; fi ;; esac\nexec "${real}" "$@"\n`);
    chmodSync(join(fake, "git"), 0o755);
    if (setup.fakeGit !== "") write(fake, "status", setup.fakeGit);
    process.env.PATH = `${fake}:${path}`;
  }
  const argv = (op: string): unknown[] => {
    const file = join(fake, "argv");
    if (!existsSync(file)) return [];
    const lines = readFileSync(file, "utf8").split("\n").filter(Boolean).map((l) => l.replaceAll(project, "<project>").replace(/\b[0-9a-f]{40}\b/g, "<sha>"));
    rmSync(file);
    // The probes run side by side; a commit's commands run one after another.
    if (op === "probes") lines.sort();
    return [["argv", lines]];
  };
  const log: unknown[] = [];
  const script: any = { completions: [], decisions: [], verdicts: [], builds: {}, runs: [], suite: {}, tasks: {}, prose: false, review: { reopened: [], added: [], disclosed: [], changed: 0 }, compile: {}, submitThrows: false };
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
    storage, taskManager, projectRoot: project,
    planner: setup.planner === undefined ? {} : {
      complete: async (_system: string, user: string) => {
        log.push(["complete", createHash("sha256").update(user).digest("hex").slice(0, 12)]);
        const answer = script.completions.shift() ?? setup.planner;
        if (answer === "throw") throw new Error("model down");
        return answer;
      },
    },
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
  manager.underTicket = async (campaign: unknown, _m: unknown, binding: any, run: any, onDecision?: (d: unknown) => void) => {
    if (!campaign) return (await run("")).value;
    log.push(["ticket", binding.kind, binding.medium, binding.target ?? null, binding.artifactPath?.replaceAll(project, "<project>") ?? null, binding.requestedSessions ?? null]);
    const done = await run(`run-${++tickets}`);
    const decision = script.decisions.shift();
    if (decision) onDecision?.(decision.receipt === undefined ? { admitted: false, ...decision } : { admitted: true, record: JSON.parse(decision.receipt) });
    return done.value;
  };
  const own = JSON.parse(JSON.stringify(setup.milestone ?? {}).replaceAll("<project>", project));
  const milestone = { id: "m1", title: "Sprint 1 — loop", prompt: "Build the loop.", status: "running", attempts: 1, ...own };
  const campaign: any = {
    id: "c1", chatId: "chat", channelType: "cli", userId: "u", projectRoot: project, draftAttempts: 0, state: "executing", currentMilestone: 0,
    createdAt: T0, updatedAt: T0, milestones: setup.ladder ?? [milestone], ...(setup.gdd === undefined ? {} : { gddText: setup.gdd }),
    ...JSON.parse(JSON.stringify(setup.campaign ?? {}).replaceAll("<digest of Builds/a.app>", artifactDigest(join(project, "Builds/a.app")) ?? "")),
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
    row: () => mask(row()),
    argv,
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
    process.env.PATH = path;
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
      w.argv(op);
      let out: unknown = null;
      let error: string | null = null;
      try {
        out = await step(w, op, args);
      } catch (err) {
        error = (err as Error).message;
      }
      const asked = op === "file" || op === "git" ? [] : w.argv(op);
      results.push({ out: w.mask(out), error, log: w.mask([...w.log, ...asked]) });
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
    case "ledger": {
      const method = args[0] as string;
      const c = w.campaign;
      const answer = method === "completeLedgerPassAfterSubmit" ? await manager[method](c.id) : await manager[method](c);
      // The pass after a submit works on the stored row, not on the campaign in hand.
      return { answer: answer ?? null, stored: method === "completeLedgerPassAfterSubmit" ? w.row() : w.stored() };
    }
    case "set": {
      Object.assign(args[0] === "campaign" ? w.campaign : w.milestone(), args[1]);
      return w.stored();
    }
    case "written":
      return {
        files: listed(join(project, "Assets/StradaAcceptance")).map((f) => [f.replaceAll(project, "<project>"), readFileSync(f, "utf8")]),
        log: git(project, "log", "--name-status", "--format=%s"),
      };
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
const harness = (code: string) => `[strada-acceptance:${code}] the game registers no Lighthouse.Lamp`;
const settled = (...keys: string[]) => ({ t1: { id: "t1", status: "completed", result: "done", verification: { runIntegrity: { terminalKeys: keys, worst: keys[0], source: "spine", workerModels: ["worker-1"] } } } });
await scenario("scope: a flaky row", two(), [["script", { suite: { outcomes: { R002: "flaky" } } }], scope(), scope()]);
await scenario("scope: a skipped row", two(), [["script", { suite: { outcomes: { R003: "skip" } } }], scope()]);
await scenario("scope: a check bound to nothing the game registers", two(), [["script", { suite: { outcomes: { R001: "fail" }, message: harness("no-service") } }], scope(), scope(), scope()]);
await scenario("scope: no input can be injected", two(), [["script", { suite: { outcomes: { R001: "fail" }, message: harness("no-input-route") } }], scope()]);
const broken = { content: "Assets/StradaAcceptance/Acceptance_M1.cs(3,4): error CS0103: The name 'Lamp' does not exist" };
await scenario("scope: an acceptance file that does not compile", two(), [["script", { suite: broken }], scope(), scope(), scope()]);
await scenario("scope: a check that compiled before and no longer does is rebound", two(), [["script", { suite: {} }], scope(), ["script", { suite: broken }], scope(), scope()]);
await scenario("scope: the worker disputes a check", two(), [["script", { suite: fails }], scope(ran, gates, "ACCEPTANCE DISPUTE G-01: the lamp is lit by the dusk event"), scope(ran, gates, "- ACCEPTANCE DISPUTE G-01: still the dusk event"), scope(ran, gates, "ACCEPTANCE DISPUTE G-01: and again")]);
await scenario("scope: the provider was out, the run cannot be judged", two(), [["script", { tasks: settled("provider_quota"), suite: { throws: "bridge down" } }], scope()]);
await scenario("scope: the run ended on a stuck worker", two(), [["script", { tasks: settled("task_stuck") }], scope()]);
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

// ---- the original's own tests of this part, their worlds recorded ----
const range = (first: number, last: number) => Array.from({ length: last - first + 1 }, (_u, i) => first + i);
const rounds = (indices: number[], fps = 60, over: object = {}, catalogue = 13) => ({
  verdict: {
    ok: true, reasons: [], measuredAt: new Date(T0).toISOString(),
    record: {
      medium: "player", scene: "Entry", session: indices[0], autoStarted: false, actions: 12, outcome: "Won", reachedOutcome: true, sessionCount: catalogue,
      sessions: indices.map((index) => ({ index, requestedIndex: index, identityVerified: true, identitySource: "start-acceptance", outcome: "Won", reachedOutcome: true, actions: 12, seconds: 9 })),
    },
    frames: { count: 5, flat: 0, maxMotionShare: 0.3 },
    perf: { medium: "player", bootSeconds: 1.1, playSeconds: 10, playFrames: 600, avgFps: fps, worstFrameMs: fps === 10 ? 200 : 40 },
    ...over,
  },
});
const thirteen: Setup = { gdd: "# GDD\n\nThe game ships 13 levels. You win a level by clearing it.", player: true, files: [["Builds/a.app", "artifact A"], ["Builds/b.app", "artifact B"]] };
const one = { ran: true, ok: true, target: "StandaloneOSX", artifactPath: "Builds/a.app" };
const both = { ...one, artifacts: [{ target: "StandaloneOSX", artifactPath: "Builds/a.app" }, { target: "StandaloneLinux64", artifactPath: "Builds/b.app" }] };

await scenario("test: a 13-level game asks for session 13 itself, then measures again (campaign-manager.test.ts:4675)", thirteen, [
  ["script", { runs: [rounds([1]), rounds(range(2, 13)), rounds(range(1, 12))] }], ["playerRun", one], ["playerRun", one],
]);
await scenario("test: a red round feeds no coverage, the worst timing is kept (campaign-manager.test.ts:4713)", thirteen, [
  ["script", { runs: [rounds([1], 10, { ok: false }), rounds([1], 10), rounds(range(2, 13)), rounds(range(1, 12))] }],
  ["playerRun", one], ["playerRun", one], ["playerRun", one],
]);
await scenario("test: a secondary target walks its own catalogue (campaign-manager.test.ts:4763)", thirteen, [
  ["script", { runs: [rounds([1]), rounds(range(2, 13)), rounds([1]), rounds(range(2, 13))] }], ["playerRun", both],
]);
await scenario("test: two targets keep their own coverage (campaign-manager.test.ts:4799)", thirteen, [
  ["script", { runs: [rounds([1]), rounds(range(2, 13)), rounds([1, 2, 3]), rounds([1, 2, 3])] }], ["playerRun", both],
]);
await scenario("test: a red verdict after a failure is not remembered, a foreign artifact is this host's limit (campaign-manager.test.ts:6508)", { gdd: "# GDD", player: true, files: [["Builds/Game2.x86_64", "binary2"], ["Builds/Game.apk", "apk-bytes"]] }, [
  ["script", { runs: [{ ...rounds([1], 60, { ok: false }, 1), throws: "the player adapter timed out after 30000ms" }] }],
  ["playerRun", { ran: true, ok: true, target: "StandaloneLinux64", artifactPath: "Builds/Game2.x86_64" }],
  ["script", { runs: [{ ...rounds([1], 60, {}, 1), throws: "Game.apk is not a player this machine can run — nothing was played" }] }],
  ["playerRun", { ran: true, ok: true, target: "Android", artifactPath: "Builds/Game.apk" }],
]);
await scenario("test: a secondary target that wrote green and then failed is not ok (campaign-manager.test.ts:6551)", thirteen, [
  ["script", { runs: [rounds(range(1, 1), 60, {}, 1), { ...rounds([1], 60, {}, 1), throws: "transport closed before the run acknowledged" }] }], ["playerRun", both],
]);

await scenario("test: the player run is allowed what the document asks for (campaign-manager.test.ts:6071)", { gdd: "# GDD\n\nThe game ships 3 levels. A round lasts 60-90 seconds. It loads in under 4 seconds. Up to 40 taps per session." }, [["spec"]]);
for (const [name, gdd, catalogue] of [
  ["a win condition", "# GDD\n\nWin condition: harvest every tree. A round lasts 60-90 seconds.", undefined],
  ["long rounds, unknown catalogue", "# G\nThe game ships 517 levels. Each round lasts 260 seconds.", undefined],
  ["long rounds, four levels", "# G\nThe game ships 4 levels. Each round lasts 260 seconds.", 4],
  ["a catalogue of three", "# GDD\n\nThe game ships 3 levels.", 3],
  ["a catalogue of 517", "# GDD\n\nThe game ships 3 levels.", 517],
  ["a catalogue of none", "# GDD\n\nThe game ships 3 levels.", 0],
] as const) {
  await scenario(`test: run spec, ${name} (campaign-manager.test.ts:6071)`, { gdd, ...(catalogue === undefined ? {} : { milestone: { playthroughVerdict: { found: true, ok: true, sessionCount: catalogue } } }) }, [["spec"]]);
}
for (const [name, indices] of [["none", undefined], ["the first twelve", range(1, 12)], ["one and three", [1, 3]]] as const) {
  await scenario(`test: the next unplayed sessions, ${name} played (campaign-manager.test.ts:6071)`, {
    gdd: "# GDD\n\nThe game ships 3 levels.", files: [["Builds/a.app", "artifact A"]],
    milestone: { playerPlaythrough: { found: true, ok: true, sessionCount: 13 }, buildVerdict: { ran: true, ok: true, artifactPath: "<project>/Builds/a.app" } },
    ...(indices === undefined ? {} : { campaign: { verifiedSessions: { artifact: "<digest of Builds/a.app>", indices } } }),
  }, [["spec"], ["spec", "Builds/a.app"]]);
}

const ships = "Ships on Steam for Windows and later on iOS.";
await scenario("test: a throwing builder keeps the platforms asked (campaign-manager.test.ts:7030)", { gdd: ships, builder: true }, [["script", { builds: { windows: { throws: "SDK missing" }, ios: { throws: "SDK missing" } } }], ["build"]]);
await scenario("test: no builder names the platforms asked (campaign-manager.test.ts:7030)", { gdd: ships }, [["build"]]);
await scenario("test: a builder that honours the ask, two platforms and three (campaign-manager.test.ts:7030)", { gdd: ships, builder: true }, [
  ["script", { builds: { windows: built("windows", "/p/Game.windows"), ios: built("ios", "/p/Game.ios"), android: built("android", "/p/Game.android") } }], ["build"],
]);
await scenario("test: three platforms are three builds (campaign-manager.test.ts:7030)", { gdd: "Ships on Windows, on Android, and on iOS.", builder: true }, [
  ["script", { builds: { windows: built("windows", "/p/Game.windows"), ios: built("ios", "/p/Game.ios"), android: built("android", "/p/Game.android") } }], ["build"],
]);

const layouts: [string, { ignore: string; infoExclude?: string; strada: boolean; recordings: boolean; trackedBefore?: boolean }][] = [
  [".strada/ ignored, no Recordings/", { ignore: ".strada/\n", strada: true, recordings: false }],
  [".strada/ ignored, Recordings/ not", { ignore: ".strada/\n", strada: true, recordings: true }],
  ["both ignored", { ignore: ".strada/\nRecordings/\n", strada: true, recordings: true }],
  ["only Recordings/ ignored", { ignore: "Recordings/\n", strada: true, recordings: true }],
  ["a bracketed, anchored pattern", { ignore: "/[Rr]ecordings/\n", strada: true, recordings: true }],
  ["anchored patterns without a slash", { ignore: "/.strada\n/Recordings\n", strada: true, recordings: true }],
  ["ignored through .git/info/exclude", { ignore: "", infoExclude: ".strada/\n", strada: true, recordings: true }],
  ["their contents ignored", { ignore: ".strada/*\nRecordings/**\n", strada: true, recordings: true }],
  ["nothing ignored", { ignore: "", strada: true, recordings: true }],
  ["both ignored, neither written", { ignore: ".strada/\nRecordings/\n", strada: false, recordings: false }],
  ["both ignored after an earlier commit tracked them", { ignore: ".strada/\nRecordings/\n", strada: true, recordings: true, trackedBefore: true }],
];
for (const [name, layout] of layouts) {
  await scenario(`git: test: the envelope commit, ${name} (campaign-manager.test.ts:3349)`, { git: true }, [
    ...(layout.infoExclude === undefined ? [] : [["file", ".git/info/exclude", layout.infoExclude]]),
    ...(layout.trackedBefore ? [["file", ".strada/ledger.json", "{\"v\":1}"], ["file", "Recordings/old-run/frame_0.png", "x"], ["git", "add", "-A"], ["git", "commit", "-q", "-m", "swept in"]] : []),
    ["file", ".gitignore", layout.ignore], ["git", "add", "-A"], ["git", "commit", "-q", "--allow-empty", "-m", "seed"],
    ["file", "SprintWork.cs", "class SprintWork {}"],
    ...(layout.strada ? [["file", ".strada/ledger.json", "{\"v\":2}"]] : []),
    ...(layout.recordings ? [["file", "Recordings/this-run/frame_0.png", "y"]] : []),
    ["commit"],
    ["git", "ls-files", "--error-unmatch", "SprintWork.cs"],
  ]);
}
await scenario("git: test: an unborn repository (prose-only.test.ts:204)", {}, [["git", "init", "-q"], ["probes"], ["file", "a.txt", "a"], ["probes"]]);
await scenario("git: test: probes once the project is a repository (campaign-repository-probes.test.ts:101)", { files: [["a.txt", "a"]] }, [
  ["probes"], ["git", "init", "-q"], ["git", "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "first", "--allow-empty"], ["probes"],
]);

// ---- what a refused or unbound receipt does to a run and a build ----
const receipted: Setup = { gdd: "# GDD", player: true, receipts: true, files: [["Builds/a.app", "artifact A"]] };
const receipt = (payload?: object) => JSON.stringify({
  schemaVersion: 1, runId: "run-1", kind: "playthrough", medium: "player", revision: "rev1", execution: { completed: true, exitCode: 0, timedOut: false },
  ...(payload === undefined ? {} : { payload }),
});
const green = rounds([1], 60, {}, 1);
const bytes = createHash("sha256").update(JSON.stringify(green.verdict)).digest("hex");
const at = "Recordings/player-playthrough/playthrough-verdict.json";
for (const [name, decision, receipts] of [
  ["no receipt where one is emitted", { refusal: "EVIDENCE_MISSING", detail: "no receipt" }, true],
  ["no receipt where none is", { refusal: "EVIDENCE_MISSING", detail: "no receipt" }, false],
  ["a refused receipt", { refusal: "KIND_MISMATCH", detail: "a compile receipt" }, false],
  ["admitted, no digest", { receipt: receipt() }, true],
  ["admitted, another file", { receipt: receipt({ verdictPath: "Recordings/decoy.json", verdictSha256: bytes }) }, true],
  ["admitted, other bytes", { receipt: receipt({ verdictPath: at, verdictSha256: "0".repeat(64) }) }, true],
  ["admitted, these bytes", { receipt: receipt({ verdictPath: `./${at}`, verdictSha256: bytes }) }, true],
] as const) {
  await scenario(`receipt: ${name}`, { ...receipted, receipts }, [["script", { runs: [green], decisions: [decision] }], ["playerRun", one]]);
}
await scenario("receipt: a refused build receipt ships no artifact", { gdd: "A Windows game.", builder: true }, [
  ["script", { builds: { windows: built("StandaloneWindows64", "/p/Game.exe") }, decisions: [{ refusal: "KIND_MISMATCH", detail: "a compile receipt" }] }], ["build"],
]);

// ---- the ledger ----
const ledgerGdd = `${gdd}\n## 4. Night\n\n- N-01: Fog must roll in every third night.\n\n## 5. Harbour\n\nThe harbour bell rings twice whenever a ship comes close to the rocks.\n`;
const reading: Setup = {
  gdd: ledgerGdd,
  ladder: [
    { id: "m0", title: "Sprint 0", prompt: "Set up.", status: "green", attempts: 1, coveredSections: ["3. Loop"] },
    { id: "m1", title: "Sprint 1", prompt: "Build the loop.", status: "running", attempts: 1, coveredSections: ["4. Night"] },
  ],
  campaign: { currentMilestone: 1 },
};
const ledger = (method: string) => ["ledger", method];
const bell = "The harbour bell rings twice whenever a ship comes close to the rocks.";
const quoted = JSON.stringify({ rows: [{ requirement: bell, quote: bell }] });
await scenario("ledger: read from the approved text, then nothing to do", reading, [ledger("ensureLedgerRead"), ledger("awaitingPromptNote"), ledger("ensureLedgerRead"), ledger("readLedger")]);
await scenario("ledger: a planner that cannot be asked leaves the pass alone", reading, [ledger("ensureLedger"), ledger("completeLedgerPassAfterSubmit")]);
await scenario("ledger: the model pass runs once", { ...reading, planner: quoted }, [ledger("ensureLedger"), ledger("ensureLedger"), ledger("completeLedgerPassAfterSubmit")]);
await scenario("ledger: every call of the pass fails, and it stays owed", { ...reading, planner: "throw" }, [ledger("ensureLedger"), ledger("completeLedgerPassAfterSubmit")]);
await scenario("ledger: the pass after a submit tells what it added", { ...reading, planner: quoted }, [ledger("ensureLedgerRead"), ledger("completeLedgerPassAfterSubmit"), ledger("completeLedgerPassAfterSubmit")]);
await scenario("ledger: shadow mode builds and does not start the gate", { ...reading, gate: "shadow" }, [ledger("ensureLedger")]);
await scenario("ledger: off reads nothing", { ...reading, gate: "off" }, [ledger("ensureLedger"), ledger("ensureLedgerRead"), ledger("completeLedgerPassAfterSubmit"), ledger("readLedger")]);
await scenario("ledger: no approved text, no rows", { ladder: reading.ladder }, [ledger("ensureLedger"), ledger("readLedger")]);
await scenario("ledger: an unreadable ledger is not built over", reading, [["set", "campaign", { requirementsUnreadable: true }], ledger("ensureLedger"), ledger("readLedger")]);
await scenario("ledger: an amended document is read again", reading, [
  ledger("ensureLedgerRead"),
  ["set", "campaign", { gddText: ledgerGdd.replace("90 seconds", "60 seconds").replace("- N-01", "- N-02: The bell must ring at dawn.\n- N-01"), gddSha256: "amended", gddRevision: 2 }],
  ledger("ensureLedger"), ledger("awaitingPromptNote"),
]);
await scenario("files: the written checks are committed", two(), [["ensureAcceptance"], ["written"], ["ensureAcceptance"], ["written"]]);

// ---- the argument lists git is asked with, and what it answers in CRLF and Windows spelling ----
const tracked: Setup = { git: true, fakeGit: "", files: [["Assets/a.cs", "a"], [".gitignore", "Library/\n"]], milestone: { taskId: "t1" } };
await scenario("argv: probes, a commit and what changed since", tracked, [["probes"], ["file", "Assets/b.cs", "b"], ["probes"], ["commit"], ["repoChanged"]]);
await scenario("argv: a status in CRLF with Windows spelling", { ...tracked, fakeGit: " M Assets/a.cs\r\n?? notes and more.txt\r\n?? Library\\cache.bin\r\nR  old.cs -> Assets\\new.cs\r\n" }, [["probes"], ["file", "Assets/b.cs", "b"], ["commit"]]);

record.write();

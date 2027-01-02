// What record.ts and record-held-out.ts share: an invented project, a CampaignManager over it and
// the steps a case takes. Git, the store and the ledger are real; the verification collaborators
// and the other parts are stand-ins; the clock is pinned.
import { createRequire, syncBuiltinESMExports } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync, existsSync, readdirSync, chmodSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { inJson } from "../../sb-app/W10-SET1/windows.js";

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
const { createLogger } = await import("../../../../src/utils/logger.js");
const { ProviderHealthRegistry } = await import("../../../../src/agents/providers/provider-health.js");

export const T0 = 1_800_000_000_000;
let now = T0;
Date.now = () => now;
export const record = recorder("sb-campaign/W9-CAM4");

export interface Setup {
  /** Keep what is logged. */
  logs?: boolean;
  fakeGit?: string;
  planner?: string;
  attach?: string;
  installer?: boolean;
  maxRows?: number;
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

export const git = (cwd: string, ...args: string[]): string =>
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

/** The lines logged since the last look, once a case asks for them. */
const logged: unknown[] = [];
function keepLogs(): void {
  const logger: any = createLogger("info", "held-out.log");
  for (const level of ["debug", "info", "warn", "error"]) {
    logger[level] = (message: string, meta?: unknown) => {
      // A commit's hash is the machine's: its clock is in it.
      const shown = (meta as any)?.hash === undefined ? meta : { ...(meta as object), hash: "<sha>" };
      if (level !== "debug") logged.push([level, message, shown ?? null]);
    };
  }
}

async function world(setup: Setup, body: (w: any) => Promise<unknown>): Promise<unknown> {
  Math.random = random(7);
  now = T0;
  if (setup.logs) keepLogs();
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
    const lines = readFileSync(file, "utf8").split("\n").filter(Boolean).map((l) => l.replaceAll(inJson(project), "<project>").replaceAll(project, "<project>").replace(/\b[0-9a-f]{40}\b/g, "<sha>"));
    rmSync(file);
    // The probes run side by side; a commit's commands run one after another.
    if (op === "probes") lines.sort();
    return [["argv", lines]];
  };
  const log: unknown[] = [];
  const script: any = { completions: [], decisions: [], author: [], builds: {}, runs: [], suite: {}, tasks: {}, prose: false, review: { reopened: [], added: [], disclosed: [], changed: 0 }, compile: {}, submitThrows: false };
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
        if (script.during) side.exec(script.during);
        const answer = script.completions.shift() ?? setup.planner;
        if (answer === "throw") throw new Error("model down");
        return answer;
      },
    },
    messenger: async (_chat: string, markdown: string) => void log.push(["tell", markdown]),
    scopeGateMode: setup.gate ?? "on",
    receiptsExpected: setup.receipts,
    ...(setup.maxRows === undefined ? {} : { maxRequirementRows: setup.maxRows }),
  };
  if (setup.attach) {
    options.attach = async (chat: string, file: unknown) => {
      log.push(["attach", chat, file]);
      if (setup.attach !== "ok") throw new Error(setup.attach);
    };
  }
  if (setup.installer) {
    options.deviceInstaller = { namesADevice: false, install: async () => ({ ran: false }) };
  }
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
      const said = (n: string): string => answer.messages?.[n.slice(n.lastIndexOf(".") + 1, n.lastIndexOf(".") + 5)] ?? answer.message ?? "Expected: 10\n    But was: 12";
      const content = answer.content ?? (failed.length ? `Failed:\n${failed.map((n) => `  ${n}\n    ${said(n)}`).join("\n")}\n` : "All tests passed");
      return answer.detail === undefined ? { content } : { detail: answer.detail };
    };
  }
  if (setup.author) {
    const body = (row: any) => ({ rid: row.rid, observe: `Probe.Value("${row.label}")`, body: `Assert.IsTrue(Probe.Flag("${row.label}"));` });
    const answer = (rows: any[]) => {
      const plan = script.author.shift() ?? {};
      if (plan.throws !== undefined) throw new Error(plan.throws);
      const left = rows.filter((r) => ![plan.unbound, plan.faulted, plan.dropped].some((m) => m && r.label in m));
      return {
        checks: left.map((r) => {
          // The writer's own key order.
          const { rid, setup, act, observe, body: whole } = { ...body(r), ...plan.check };
          return { rid, ...(setup === undefined ? {} : { setup }), ...(act === undefined ? {} : { act }), observe, body: whole };
        }),
        unbound: rows.filter((r) => plan.unbound && r.label in plan.unbound).map((r) => ({ rid: r.rid, missingObservable: plan.unbound[r.label] })),
        faulted: rows.filter((r) => plan.faulted && r.label in plan.faulted).map((r) => ({ rid: r.rid, cause: plan.faulted[r.label][0], problems: plan.faulted[r.label][1] })),
        ...(plan.nobody ? {} : { writer: { provider: "p", model: plan.model ?? "writer-1", independence: "different-model" } }),
        ...(plan.disclosure === undefined ? {} : { disclosure: plan.disclosure }),
      };
    };
    // The models, the surface and the harness a call was given.
    const given = (ctx: any): void => {
      if (setup.logs) log.push(["context", ctx.milestoneId, ctx.workerModels, ctx.surfaceDigest, ctx.harnessDoc.length, ctx.rows?.length ?? null]);
    };
    options.acceptanceAuthor = {
      describe: () => "writer-1",
      write: async (rows: any[], ctx: any) => (given(ctx), log.push(["author", "write", rows.map((r) => r.label)]), answer(rows)),
      regenerate: async (row: any, problems: string[], ctx: any) => (given(ctx), log.push(["author", "regenerate", row.label, problems]), answer([row])),
      repairCompile: async (file: any, errors: any[], ctx: any) => (given(ctx), log.push(["author", "repairCompile", file.path, errors.length]), answer(ctx.rows)),
      rebind: async (row: any, body: string, _surface: string, ctx: any) => (given(ctx), log.push(["author", "rebind", row.label, ...(setup.logs ? [body] : [])]), answer([row])),
      revise: async (row: any, body: string, reason: string, failure: string, ctx: any) => (given(ctx), log.push(["author", "revise", row.label, reason, ...(setup.logs ? [body, failure] : [])]), answer([row])),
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
    // As the real one, it decides on a run that threw too.
    try {
      return (await run(`run-${++tickets}`)).value;
    } finally {
      const decision = script.decisions.shift();
      if (decision) onDecision?.(decision.receipt === undefined ? { admitted: false, ...decision } : { admitted: true, record: JSON.parse(decision.receipt) });
    }
  };
  const own = JSON.parse(JSON.stringify(setup.milestone ?? {}).replaceAll("<project>", inJson(project)));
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
    const stored = side.prepare("SELECT * FROM campaigns").get() as Record<string, unknown> | undefined;
    if (stored === undefined) return null;
    // Written by the original and read by nothing: the port leaves them out (W6-22).
    const ladder = JSON.parse(stored.milestones_json as string);
    for (const m of ladder) {
      delete m.acceptanceFile;
      delete m.timeBoxSplitFrom;
    }
    return { ...stored, milestones_json: JSON.stringify(ladder) };
  };
  const stored = row();
  // A JSON text held in a string has its folder escaped twice.
  const mask = (value: unknown): unknown =>
    JSON.parse(JSON.stringify(value ?? null).replaceAll(inJson(inJson(project)), "<project>").replaceAll(inJson(project), "<project>"));
  const held = storage.get("c1")!;
  const w: any = {
    side,
    /** The stored campaign taken in hand again. */
    reload: () => void (w.campaign = storage.get("c1")!),
    row: () => mask(row()),
    argv,
    manager, project, script, log, mask, write: (rel: string, content: string) => write(project, rel, content),
    campaign: held,
    milestone: () => w.campaign.milestones[0]!,
    /** The stored row, after the campaign in hand is saved over it. */
    stored: () => {
      manager.persist(w.campaign);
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
export async function scenario(name: string, setup: Setup, steps: unknown[][]): Promise<void> {
  const answer: any = await world(setup, async (w) => {
    const results: unknown[] = [];
    for (const [op, ...args] of steps as [string, ...any[]][]) {
      w.log.length = 0;
      logged.length = 0;
      w.argv(op);
      let out: unknown = null;
      let error: string | null = null;
      try {
        out = await step(w, op, args);
      } catch (err) {
        error = (err as Error).message;
      }
      const lines = w.mask([...logged]);
      const asked = op === "file" || op === "git" || op === "gitAt" ? [] : w.argv(op);
      results.push({ out: w.mask(out), error, log: w.mask([...w.log, ...asked]), ...(setup.logs ? { logged: lines } : {}) });
    }
    return results;
  });
  record.case(name, "scenario", { setup, steps, row: answer.row }, () => answer.out);
}

async function step(w: any, op: string, args: any[]): Promise<unknown> {
  const { manager, campaign, project, script } = w;
  // The milestone in hand: the first, unless the step names another.
  const named = (id: unknown): any => (typeof id === "string" ? campaign.milestones.find((m: any) => m.id === id) : w.milestone());
  switch (op) {
    case "clock":
      now = T0 + args[0];
      return null;
    case "stamp": {
      // A file's stamp, that far from the clock.
      const at = (now + args[1]) / 1000;
      utimesSync(join(project, args[0]), at, at);
      return null;
    }
    case "hook":
      w.write(args[0], args[1]);
      chmodSync(join(project, args[0]), 0o755);
      return null;
    case "gitAt":
      git(join(project, args[0]), ...(args.slice(1) as string[]));
      return null;
    case "sql":
      w.stored();
      w.side.exec(args[0]);
      w.reload();
      return null;
    case "edit": {
      // Fields put on a stored row of the ledger, or on a stored milestone; null takes one off.
      w.stored();
      const [column, at, patch] = args;
      const held = JSON.parse(w.side.prepare(`SELECT ${column} AS text FROM campaigns`).get().text);
      const row = (column === "requirements_json" ? held.rows : held)[at];
      for (const [key, value] of Object.entries(patch)) {
        if (key === "weak") {
          const check = row.checks.findLast((c: any) => c.kind === "test");
          check.supersededAtMs = T0;
          check.weak = value;
        } else if (value === null) delete row[key];
        else row[key] = value;
      }
      w.side.prepare(`UPDATE campaigns SET ${column} = ?`).run(JSON.stringify(held));
      w.reload();
      return null;
    }
    case "attach":
      await manager.attachDeliveryEvidence(w.campaign, w.milestone());
      return null;
    case "past": {
      const since = args[0] === "" ? "" : git(project, "rev-parse", args[0]).trim();
      const past: string = manager.pastAcceptanceCommits(since);
      return past === since ? "since" : past === git(project, "rev-parse", "HEAD").trim() ? "now" : past;
    }
    case "gates":
      return manager.completionGateOutcomes(w.milestone(), args[0], args[1] ?? undefined);
    case "machinery":
      return [manager.endedOnMachinery(w.milestone(), args[0]), manager.milestoneWorkerModels(w.milestone()), manager.tipIntegrity(w.milestone()) ?? null];
    case "sprintStart":
      return manager.sprintStartMs(w.milestone());
    case "proofs":
      return manager.scopeDeliveryProofsOf(w.campaign, undefined);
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
      // "<rid 3>" is the id of the fourth row.
      script.review = JSON.parse(JSON.stringify(script.review).replace(/<rid (\d+)>/g, (_m, at) => campaign.requirements.rows[Number(at)].rid));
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
      // The message is cut after 120 characters, the project's own path among them.
      const failed = (logged.at(-1) as any)?.[2]?.error;
      const said = typeof failed === "string" && note.includes(`(${failed.slice(0, 120)})`) ? note.replace(failed.slice(0, 120), "<error>") : note;
      return { note: said.replace(/\b[0-9a-f]{7,40}\b/g, "<sha>"), commits: w.milestone().commits?.length ?? 0, log: inside, status };
    }
    case "repoChanged":
      return manager.repoChangedSince(w.milestone());
    case "git":
      git(project, ...(args as string[]));
      return null;
    case "ensureAcceptance": {
      const checks = await manager.ensureAcceptance(campaign, w.milestone());
      return { faults: [...checks.faults].sort(([a], [b]) => (a < b ? -1 : 1)), unbound: [...checks.unbound], sources: w.sources(), stored: w.stored() };
    }
    case "scope": {
      const [compile, gates, said, id] = args;
      // "<rid 1>" and "<test 2>" stand for the id of the second row and the check of the third.
      const rows = campaign.requirements?.rows ?? [];
      const output = said.replace(/<rid (\d+)>/g, (_m: string, at: string) => rows[Number(at)].rid)
        .replace(/<test (\d+)>/g, (_m: string, at: string) => rows[Number(at)].checks[0]?.testName ?? "none");
      const judged = named(id);
      const checks = await manager.ensureAcceptance(campaign, judged);
      const measured = await manager.measureScope(campaign, judged, {
        gates, compile, tamper: script.tamper ?? [], checks, output,
      });
      const applied = manager.scopeGateMode === "on" ? await manager.applyScopeVerdict(campaign, id === undefined ? campaign.milestones[campaign.currentMilestone] : judged, measured, { isLast: campaign.currentMilestone >= campaign.milestones.length - 1, output }) : "continue";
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


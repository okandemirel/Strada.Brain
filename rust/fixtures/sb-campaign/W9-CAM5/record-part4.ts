// Records part 4 of CampaignManager (campaign-manager.ts) over invented finished campaigns: a
// real campaign store, package store and evidence ledger, a real project tree and git history,
// the methods of part 3 replaced. After each step: what was answered and called, and the rows.
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { CampaignManager } from "../../../../src/campaign/campaign-manager.js";
import { CampaignStorage } from "../../../../src/campaign/campaign-storage.js";
import { ProducerFailure } from "../../../../src/campaign/producer-failure.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { readFixtureText } from "../../../crates/sb-replay/node/pack.mjs";

const T0 = 1_800_000_000_000;
let now = T0;
Date.now = () => now;
let runs = 0;
(crypto as any).randomUUID = () => `run-${++runs}`;
syncBuiltinESMExports();
process.env.GIT_CONFIG_GLOBAL = "/dev/null";
process.env.GIT_CONFIG_NOSYSTEM = "1";

const scenarios = JSON.parse(readFixtureText(join(dirname(fileURLToPath(import.meta.url)), "scenarios.json")));
const record = recorder("sb-campaign/W9-CAM5");

const timed = (v: any): any =>
  typeof v === "string" ? (/^@-?\d+$/.test(v) ? T0 + Number(v.slice(1)) : v)
  : Array.isArray(v) ? v.map(timed)
  : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, timed(x)]))
  : v;

function put(project: string, path: string, spec: any) {
  const file = join(project, path);
  mkdirSync(dirname(file), { recursive: true });
  const s = typeof spec === "string" ? { text: spec } : spec;
  writeFileSync(file, s.b64 !== undefined ? Buffer.from(s.b64, "base64") : (s.text ?? (s.fill ?? "a").repeat(s.size ?? 0)));
  const at = (T0 + (s.at ?? -100_000)) / 1000;
  utimesSync(file, at, at);
}

function commit(project: string, spec: any) {
  for (const [path, content] of Object.entries<any>(spec.files)) put(project, path, content);
  const date = `${Math.floor((T0 + spec.at) / 1000)} +0000`;
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], {
      cwd: project,
      env: { ...process.env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
      encoding: "utf8",
    });
  if (!existsSync(join(project, ".git"))) git("init", "-q");
  git("add", ...Object.keys(spec.files));
  git("commit", "-q", "-m", spec.message);
}

async function play(scenario: any, input: any): Promise<unknown[]> {
  now = T0;
  runs = 0;
  const root = mkdtempSync(join(tmpdir(), "cam5-"));
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  for (const [path, spec] of Object.entries(scenario.files ?? {})) put(project, path, spec);
  for (const c of scenario.git ?? []) commit(project, c);
  const big = "# Big\n" + "rule line\n".repeat(45_000);
  const fill = (s: string) => (s === "<big>" ? big : s.split("<root>").join(project));
  const filled = (v: any): any =>
    typeof v === "string" ? fill(v)
    : Array.isArray(v) ? v.map(filled)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, filled(x)]))
    : v;
  const storage = new CampaignStorage(join(root, "campaigns.db"));
  const side = new Database(join(root, "campaigns.db"));
  const campaign = filled(timed(scenario.campaign));
  storage.save(campaign);
  for (const a of scenario.assumptions ?? []) storage.recordAssumption(timed({ ...a, campaignId: campaign.id }));
  for (const a of scenario.acceptance ?? []) storage.putAcceptance(campaign.id, a, T0);
  input.row = side.prepare("SELECT * FROM campaigns").get();
  input.assumptionRows = side.prepare("SELECT * FROM campaign_assumptions ORDER BY rowid").all();
  input.acceptanceRows = side.prepare("SELECT * FROM campaign_acceptance ORDER BY rowid").all();

  let log: unknown[] = [];
  const queues: Record<string, any[]> = structuredClone(scenario.answers ?? {});
  const answer = (name: string, fallback: any) => {
    const next = queues[name]?.shift();
    if (next?.throw !== undefined) throw new Error(next.throw);
    return next ?? fallback;
  };
  const tasks = new Map<string, any>(Object.entries(scenario.tasks ?? {}).map(([id, t]: [string, any]) => [id, { id, ...timed(t) }]));
  const planner: any = {
    async resolveCoverageGaps(gdd: string, names: string[], milestones: any[], options: any) {
      log.push(["resolve", gdd, names, milestones.map((m) => [m.title, m.status]), options?.revision ?? null]);
      return structuredClone(answer("resolve", { closed: [], open: names }));
    },
    async auditCoverage(gdd: string, milestones: any[], identity: any) {
      // `identity: true` is what the only caller passes, so the port's options have no such flag.
      const { identity: _always, ...rest } = identity;
      log.push(["audit", gdd, milestones.map((m) => [m.title, m.status]), rest]);
      return structuredClone(answer("audit", []));
    },
  };
  const options = scenario.options ?? {};
  const manager: any = new CampaignManager({
    storage,
    planner,
    taskManager: { on() {}, off() {}, getStatus: (id: string) => tasks.get(id) ?? null, listTasks: () => [] } as any,
    messenger: async (chat: string, markdown: string) => void log.push(["tell", chat, markdown]),
    projectRoot: project,
    ...(options.scopeGate ? { scopeGateMode: options.scopeGate } : {}),
    ...(options.reviewer
      ? {
          independentReviewer: async (p: { projectRoot: string; prompt: string }) => {
            log.push(["review", p.projectRoot, p.prompt]);
            for (const sql of options.duringReview ?? []) side.exec(sql);
            return structuredClone(answer("review", { ok: true, model: "m-1", text: "fine", ms: 12 }));
          },
        }
      : {}),
    ...(options.compile
      ? {
          verifyCompile: async (at: string, runId?: string) => {
            log.push(["compile", at, runId ?? null]);
            return structuredClone(answer("compile", { ok: true, ran: true }));
          },
        }
      : {}),
    ...(options.suite
      ? {
          runPlaymodeSuite: async (at: string, runId: string) => {
            log.push(["suite", at, runId]);
            const said = answer("suite", {});
            if (said.record !== undefined) {
              const r = typeof said.record === "string" ? said.record : JSON.stringify({ runId, measuredAt: new Date(now + (said.after ?? 1000)).toISOString(), ...said.record });
              put(at, "Recordings/tests/playmode-last.json", { text: r, at: said.after ?? 1000 });
            }
            now += 2000;
            return { ...(said.receipt ? { receipt: said.receipt } : {}), ...(said.detail ? { detail: said.detail } : {}) };
          },
        }
      : {}),
    ...(options.installer ? { deviceInstaller: {} as any } : {}),
  });
  const parts = options.parts ?? {};
  const part = (name: string, fallback: any) => parts[name] ?? fallback;
  // `realParts`: part 3 answers for itself, over the scenario's own repository.
  if (!options.realParts) {
    manager.projectIsDirty = () => part("dirty", false);
    manager.projectRepoState = () => part("repo", "revision");
    manager.projectFingerprint = () => part("fingerprint", "fp");
    manager.projectRevision = () => answer("revision", part("revisionText", "abc123"));
    manager.projectRevisionAsync = async () => answer("revision", part("revisionText", "abc123"));
    manager.projectIsDirtyAsync = async () => part("dirty", false);
    manager.projectRepoStateAsync = async () => part("repo", "revision");
    manager.digestArtifact = async (path?: string) => (path === undefined ? undefined : "d1");
    manager.sprintStartMs = (m: any) => m.startedAtMs ?? 0;
    manager.verifiedSessionsFor = () => part("verified", []);
    manager.sessionsOneRunAsksFor = () => part("asks", 3);
    manager.refusedProof = (d: any, what: string) => (d?.admitted === false && parts.refuses ? `the ${what} proof was refused: ${d.refusal}` : undefined);
    manager.awaitingPromptNote = () => part("note", undefined);
    manager.readLedger = () => ({});
  }
  if (options.history) manager.setProjectHistoryRecorder((i: any) => log.push(["history", i.kind, i.summary, i.owner?.userId ?? null, i.version ?? null, i.payload ?? null, i.dedupeKey ?? null]));
  if (options.spend) manager.setCampaignSpendReader(() => options.spend);

  let held = storage.get(campaign.id) as any;
  const rows = (file: string, sql: string) => {
    if (!existsSync(file)) return null;
    let db: any;
    try {
      db = new Database(file, { readonly: true });
      return db.prepare(sql).all();
    } catch {
      return null;
    } finally {
      db?.close();
    }
  };
  const text = (path: string) => {
    try {
      return readFileSync(join(project, path), "utf8");
    } catch {
      return null;
    }
  };
  const steps: unknown[] = [];
  for (const step of scenario.steps) {
    log = [];
    const [op, a, b, c] = step;
    const m = () => held.milestones[a ?? held.milestones.length - 1];
    let result: unknown = null;
    try {
      if (op === "report") result = manager.buildDeliveryReport(held, { negativeControls: a === true });
      else if (op === "howTo") result = [manager.writeHowToRun(held), text("HOW_TO_RUN.md")];
      else if (op === "entry") result = manager.describeEntryPoint();
      else if (op === "packages") result = manager.describeDeliveryPackages(a ?? undefined, b ?? undefined);
      else if (op === "readPackage") result = manager.readDeliveryPackage(held.id, a ?? undefined) ?? null;
      else if (op === "receipts") result = manager.describeReceipts(held);
      else if (op === "review") result = await manager.gatherIndependentReview(held);
      else if (op === "compileStore") {
        // What the settle does with a verdict: assign it to the sprint and persist.
        m().compileVerdict = await manager.measureCompile(held, m());
        result = manager.persist(held);
      } else if (op === "ticket") {
        // The player run throws what `makeRunPlayer` throws, with or without a receipt.
        let decision: any;
        try {
          await manager.underTicket(
            held, held.milestones[held.milestones.length - 1], { kind: "playthrough", medium: "player", requestedSessions: [1] },
            async () => { throw new ProducerFailure("unity_run_player failed", a ?? undefined); },
            (d: any) => { decision = d; },
          );
        } catch (e: any) {
          result = { thrown: e.message, admitted: decision?.admitted ?? null, refusal: decision?.refusal ?? null };
        }
      }
      else if (op === "structure") result = manager.measureDeliveryStructure(held);
      else if (op === "attach") {
        manager.attachStructureMeasurement(held, m());
        result = m().prompt;
      } else if (op === "suite") result = await manager.measureDeliverySuite(held, m());
      else if (op === "compile") result = await manager.measureCompile(held, m());
      else if (op === "compileAlone") result = await manager.measureCompile();
      else if (op === "placeholder") result = manager.measurePlaceholderArt(held) ?? null;
      else if (op === "artGate") result = manager.placeholderArtGate(held, m()) ?? null;
      else if (op === "capture") result = manager.freshCaptureEvidence(m()).found;
      else if (op === "count") result = manager.countCaptureFiles();
      else if (op === "prose") result = manager.changedOnlyProse(m());
      else if (op === "claims") result = manager.measureGddClaims(held, m()?.playthroughVerdict, m()?.playerPlaythrough, m()?.buildVerdict);
      else if (op === "gap") result = manager.gapSprint(held, a, b, c);
      else if (op === "next") result = manager.nextOutstandingMilestone(held, m());
      else if (op === "open") result = await manager.openRequirements(held);
      else if (op === "remediate") {
        const sprints = await manager.buildCoverageRemediation(held);
        if (sprints) manager.scheduleBeforeFinal(held, sprints);
        result = sprints?.map((x: any) => [x.id, x.title, x.prompt, x.coverageGap ?? null, x.requirementIds ?? null, x.status, x.attempts, x.fromAudit ?? null]) ?? null;
      } else if (op === "persist") result = manager.persist(held);
      else if (op === "designDoc") result = manager.designDocOf(a ?? held.id) ?? null;
      else if (op === "drift") result = manager.gddDriftOf(held) ?? null;
      else if (op === "amend") {
        result = manager.amendApprovedGdd(held.id) ?? null;
        held = storage.get(campaign.id);
      } else if (op === "newest") result = manager.findNewestGddPath(a === null ? undefined : timed(a)) ?? null;
      else if (op === "named") result = manager.readNamedGdd(fill(a));
      else if (op === "supplied") result = manager.persistSuppliedGdd(a, b, c ?? undefined) ?? null;
      else if (op === "drafted") result = manager.draftedGddPath({ ...held, draftTaskId: a ?? undefined }, b) ?? null;
      else if (op === "history") manager.recordCampaignHistory(held);
      else if (op === "file") put(project, a, b);
      else if (op === "remove") rmSync(join(project, a), { force: true, recursive: true });
      else if (op === "sql") side.exec(a);
      else if (op === "advance") now += a;
      else throw new Error(`unknown step ${op}`);
    } catch (err) {
      result = { thrown: (err as Error).message };
    }
    steps.push({
      result: result === undefined ? null : result,
      log,
      row: side.prepare("SELECT * FROM campaigns").get(),
      packages: rows(join(project, ".strada", "delivery-packages.db"), "SELECT * FROM delivery_packages ORDER BY rowid"),
      ledger: rows(join(project, ".strada", "campaign-evidence.db"), "SELECT * FROM campaign_evidence_runs ORDER BY rowid"),
      assumed: rows(join(root, "campaigns.db"), "SELECT * FROM campaign_assumptions ORDER BY rowid"),
    });
  }
  const shas = existsSync(join(project, ".git"))
    ? execFileSync("git", ["log", "--format=%H"], { cwd: project, encoding: "utf8" }).split("\n").filter(Boolean).reverse()
    : [];
  side.close();
  const hashes = new Map<string, string>();
  shas.forEach((sha, i) => {
    hashes.set(sha, `<sha${i}>`);
    hashes.set(sha.slice(0, 12), `<sha${i}:12>`);
    hashes.set(sha.slice(0, 10), `<sha${i}:10>`);
    hashes.set(sha.slice(0, 8), `<sha${i}:8>`);
    hashes.set(sha.slice(0, 7), `<sha${i}:7>`);
  });
  const whole = JSON.stringify(steps);
  for (const row of whole.matchAll(/document_sha256\\?":\\?"([0-9a-f]{64})/g)) hashes.set(row[1]!, "<document>");
  const near = (n: number) => Math.abs(n - T0) < 1e9;
  const masked = (v: any): any => {
    if (typeof v === "number") return near(v) ? `@${v - T0}` : v;
    if (typeof v === "string") {
      let s = v.split(big).join("<big>").split(JSON.stringify(project).slice(1, -1)).join("<root>").split(project).join("<root>");
      for (const [hash, name] of hashes) s = s.split(hash).join(name);
      return s
        .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (iso) => (near(Date.parse(iso)) ? `<iso@${Date.parse(iso) - T0}>` : iso))
        .replace(/(?<!\d)1(79|80)\d{10}(?!\d)/g, (n) => (near(Number(n)) ? `@${Number(n) - T0}` : n));
    }
    if (Array.isArray(v)) return v.map(masked);
    if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, masked(x)]));
    return v;
  };
  let out = masked(JSON.parse(JSON.stringify(steps), ordered));
  // Real git runs on the real clock on the other side, so no time offset is compared there.
  if (options.realParts) out = JSON.parse(JSON.stringify(out).replace(/@-?\d+(\.\d+)?/g, "@").replace(/fp:[0-9a-f]{64}/g, "fp:<tree>"));
  // Times in the stored rows as "@N@", which the replay turns back into its own times.
  const stored = (row: any) =>
    Object.fromEntries(
      Object.entries<any>(row).map(([k, v]) => [
        k,
        Buffer.isBuffer(v) ? { blob: v.toString("utf8") }
        : typeof v === "number" ? (near(v) ? `@${v - T0}@` : v)
        : typeof v === "string" ? v.split(big).join("<big>").split(JSON.stringify(project).slice(1, -1)).join("<root>").split(project).join("<root>").replace(/(?<!\d)1(79|80)\d{10}(?!\d)/g, (n) => (near(Number(n)) ? `@${Number(n) - T0}@` : n))
        : v,
      ]),
    );
  input.row = stored(input.row);
  input.assumptionRows = input.assumptionRows.map(stored);
  input.acceptanceRows = input.acceptanceRows.map(stored);
  // Windows removes no folder a store still holds open; the recorder's own folder goes with it.
  try { rmSync(root, { recursive: true, force: true }); } catch { /* left behind */ }
  return out;
}

// A compile verdict is a struct in the port and is built in two key orders here: put into one.
function ordered(_key: string, value: any): any {
  if (value && typeof value === "object" && !Array.isArray(value) && typeof value.ok === "boolean" && "ran" in value) {
    const { ok, ran, errors, detail, receipt, refused } = value;
    return Object.fromEntries(Object.entries({ ok, receipt, ran, errors, detail, refused }).filter(([, v]) => v !== undefined));
  }
  return value;
}

for (const scenario of scenarios) {
  const { campaign: _template, ...rest } = scenario;
  const input: any = { ...rest, row: null };
  await record.caseAsync(scenario.name, "scenario", input, () => play(scenario, input));
}
record.write();

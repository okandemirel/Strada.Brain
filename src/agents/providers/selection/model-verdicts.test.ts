import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { ExecutionPhase, ExecutionTraceSource, PhaseOutcomeStatus } from "../../../agent-core/routing/routing-types.js";
import { createLogger } from "../../../utils/logger.js";
import { buildExecutionTraceRecord, buildPhaseOutcomeRecord, buildPhaseOutcomeTelemetry } from "../../orchestrator-phase-telemetry.js";
import { DAY_MS, ModelRoster } from "./model-roster.js";
import { judgedSuccess, ModelVerdicts, recordOf } from "./model-verdicts.js";
import { runEvidence } from "./run-evidence.js";

const dir = mkdtempSync(join(tmpdir(), "model-verdicts-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));

interface Turn {
  run?: string;
  status?: PhaseOutcomeStatus;
  source?: ExecutionTraceSource;
  phase?: ExecutionPhase;
  role?: "executor" | "reviewer" | "synthesizer";
  seat?: string;
  model?: string;
  /** The object the assignment holds: a bare seat unless it is a chain. */
  holder?: string;
  servedBy?: { provider: string; model?: string };
  outputTokens?: number;
}

function setup() {
  const clock = { now: 100 * DAY_MS };
  const roster = new ModelRoster(":memory:");
  const verdicts = new ModelVerdicts(roster, (seat) => ["alpha", "beta", "claude"].includes(seat), () => clock.now);
  const params = (turn: Turn) => ({
    identityKey: "owner",
    assignment: {
      providerName: turn.seat ?? "alpha",
      modelId: turn.model ?? "large-1",
      role: turn.role ?? "executor",
      reason: "r",
      provider: { name: turn.holder ?? "Alpha (display label)" },
      servedBy: turn.servedBy,
    },
    phase: turn.phase ?? "executing",
    source: turn.source,
    task: { type: "code-generation" as const, complexity: "moderate" as const, criticality: "medium" as const },
    timestampMs: clock.now,
    taskRunId: turn.run ?? "run-1",
  });
  const outcome = (turn: Turn = {}) => verdicts.noteOutcome(buildPhaseOutcomeRecord({
    ...params(turn),
    status: turn.status ?? "approved",
    telemetry: buildPhaseOutcomeTelemetry(
      turn.outputTokens ? { usage: { inputTokens: 1, outputTokens: turn.outputTokens, totalTokens: 1 + turn.outputTokens } } : {},
    ),
  }));
  const trace = (turn: Turn = {}) => verdicts.noteTrace(buildExecutionTraceRecord(params(turn)));
  const counts = () => verdicts.records().map((record) => ({
    model: `${record.seat}:${record.model}`,
    implementation: record.kinds.implementation && [record.kinds.implementation.successes, record.kinds.implementation.n],
    pooled: [record.pooled.successes, record.pooled.n],
  }));
  return { clock, verdicts, outcome, trace, counts };
}

const one = (successes: number, n: number, model = "alpha:large-1") =>
  [{ model, implementation: [successes, n], pooled: [successes, n] }];

describe("what counts as a verdict", () => {
  it.each(["shell-review", "visibility-review", "clarification-review", "completion-review", "consensus-review"] as const)(
    "a %s changes no count, the pooled one included",
    (source) => {
      const { outcome, counts } = setup();
      outcome({ run: "seed" });

      for (const status of ["approved", "blocked", "replanned", "failed"] as const) {
        outcome({ run: `r-${status}`, source, phase: source, role: "reviewer", status, outputTokens: 5 });
      }

      expect(counts()).toEqual(one(1, 1));
    },
  );

  it("a reviewer's status on a work source, or a review phase with no source, is still not work", () => {
    const { outcome, counts } = setup();

    outcome({ role: "reviewer", status: "blocked" });
    outcome({ phase: "completion-review", status: "blocked" });

    expect(counts()).toEqual([]);
  });

  it("counts a run with several replans once, by its last verdict", () => {
    const { outcome, counts } = setup();

    outcome({ status: "replanned" });
    outcome({ status: "replanned" });
    outcome({ status: "continued" });
    expect(counts()).toEqual(one(0, 1));

    outcome({ status: "approved" });
    outcome({ status: "continued" });
    expect(counts()).toEqual(one(1, 1));
  });

  it("records nothing when the synthesis call itself failed, and a failure when the model answered nothing usable", () => {
    const { outcome, counts } = setup();

    outcome({ run: "outage", source: "synthesis", phase: "synthesis", role: "synthesizer", status: "failed" });
    expect(counts()).toEqual([]);

    outcome({ run: "empty", source: "synthesis", phase: "synthesis", role: "synthesizer", status: "failed", outputTokens: 5 });
    expect(counts()).toEqual(one(0, 1));
  });

  it("records a failure when a worker's own answer says the work did not succeed, whatever usage its path carried", () => {
    const { outcome, counts } = setup();

    outcome({ run: "gave-up", status: "failed" });

    expect(counts()).toEqual(one(0, 1));
  });

  it("names the member that served; a chain that named none records nothing", () => {
    const { outcome, counts } = setup();

    outcome({ run: "a", holder: "chain(alpha)" });
    outcome({ run: "b", holder: "chain(alpha→beta)", servedBy: { provider: "beta" } });
    expect(counts()).toEqual([]);

    outcome({ run: "c", holder: "chain(alpha→beta)", servedBy: { provider: "beta", model: "small-1" } });
    expect(counts()).toEqual(one(1, 1, "beta:small-1"));
  });

  it("files a member named anthropic under the claude seat", () => {
    const { outcome, counts } = setup();

    outcome({ servedBy: { provider: "anthropic", model: "small-1" } });

    expect(counts()).toEqual(one(1, 1, "claude:small-1"));
  });

  it("records nothing for a name that is no configured seat", () => {
    const { outcome, counts } = setup();

    outcome({ seat: "Alpha (display label)" });
    outcome({ seat: "chain(alpha)" });

    expect(counts()).toEqual([]);
  });
});

describe("labels", () => {
  const verdicts = (successes: number, failures: number) => [
    ...Array.from({ length: successes }, () => ({ success: true })),
    ...Array.from({ length: failures }, () => ({ success: false })),
  ];

  it("leaves anything under five verdicts unproven", () => {
    for (const [s, f] of [[1, 0], [0, 1], [4, 0], [0, 4]] as const) {
      expect(recordOf(verdicts(s, f)).label).toBe("unproven");
    }
  });

  it("grades from the score with its prior", () => {
    expect(recordOf(verdicts(5, 0))).toMatchObject({ n: 5, score: 7 / 9, label: "strong" });
    expect(recordOf(verdicts(4, 1)).label).toBe("good");
    expect(recordOf(verdicts(3, 2)).label).toBe("mixed");
    expect(recordOf(verdicts(1, 4)).label).toBe("weak");
  });

  it("counts at most the newest thirty", () => {
    expect(recordOf([...verdicts(30, 0), ...verdicts(0, 30)])).toMatchObject({ n: 30, successes: 30 });
  });

  it("drops verdicts older than thirty days", () => {
    const { clock, outcome, counts } = setup();
    outcome({ run: "old", status: "blocked" });
    clock.now += 29 * DAY_MS;
    outcome({ run: "new" });
    expect(counts()).toEqual(one(1, 2));

    clock.now += 2 * DAY_MS;
    expect(counts()).toEqual(one(1, 1));
  });
});

describe("a verification of a run's work", () => {
  it("replaces the worker's own verdict, for the model that served its last call", () => {
    const { verdicts, outcome, trace, counts } = setup();
    trace();
    outcome();
    trace({ source: "synthesis", phase: "synthesis", role: "synthesizer", model: "writer-1" });
    trace({ source: "shell-review", phase: "shell-review", role: "reviewer", model: "judge-1" });

    verdicts.noteVerification("run-1", false);

    expect(counts()).toEqual(one(0, 1));
  });

  it("files a run whose worker said nothing that counts", () => {
    const { verdicts, trace, counts } = setup();
    trace();

    verdicts.noteVerification("run-1", true);

    expect(counts()).toEqual(one(1, 1));
  });

  it("records nothing when who did the work is not known", () => {
    const { verdicts, trace, counts } = setup();
    trace();
    trace({ holder: "chain(alpha)" });

    verdicts.noteVerification("run-1", true);
    verdicts.noteVerification("run-unseen", true);

    expect(counts()).toEqual([]);
  });
});

describe("a run that was chosen for", () => {
  it("files its verdicts under the kind it was chosen for, not the one its prompt reads as", () => {
    const { verdicts, outcome, trace } = setup();
    verdicts.noteRunKind("run-1", "analysis");

    trace();
    outcome();
    verdicts.noteVerification("run-1", false);

    const [record] = verdicts.records();
    expect(Object.keys(record!.kinds)).toEqual(["analysis"]);
    expect(record!.kinds.analysis).toMatchObject({ successes: 0, n: 1 });
  });
});

describe("a reported success is held against what the run showed", () => {
  const read = (report: string, tools: string[] = [], files: string[] = []) =>
    runEvidence(report, tools.map((toolName) => ({ toolName, success: true })), files);
  const judged = (report: string, tools: string[] = [], files: string[] = []) =>
    judgedSuccess("implementation", read(report, tools, files));

  it.each([
    "I was unable to complete the task. No files were created.",
    "I could not finish this; I am still blocked. Nothing was written.",
    "Unable to implement the counter.",
    "Sayacı tamamlayamadım.",
  ])("an answer that admits it is a failure, whatever kind of work: %s", (report) => {
    expect(judged(report)).toBe(false);
    expect(judgedSuccess("planning", read(report))).toBe(false);
  });

  it("an admission beside a change and other work reported done is not one", () => {
    expect(judged("Added the counter. I could not complete the optional chart.", [], ["counter.ts"])).toBe(true);
  });

  it("an explanation that says what cannot be done admits nothing", () => {
    expect(read("We cannot call this from a worker thread, so the value is cached.").admits).toBe(false);
  });

  it.each(["I created the lamp counter.", "Implemented the counter.", "- Added the counter.", "Done.", "Sayacı ekledim."])(
    "work claimed as its own with nothing changed is a failure: %s",
    (report) => expect(judged(report, ["file_read"])).toBe(false),
  );

  it.each([
    "It works by summing the lamp hours of each bed.",
    "It crashes because someone deleted the handler.",
    "You can use a dictionary; this was removed in version 2.",
  ])("an answer about the project claims nothing: %s", (report) => {
    expect(judged(report, ["file_read"])).toBeUndefined();
    expect(judgedSuccess("debugging", read(report))).toBeUndefined();
  });

  it("what stands undone fails work that should change something, not a finding that says so", () => {
    const report = "The save bug is still not fixed upstream.";
    expect(judged(report)).toBe(false);
    expect(judgedSuccess("analysis", read(report))).toBe(true);
  });

  it("no success is counted on a say-so alone, and code in the answer is not nothing", () => {
    expect(judged("The lamp counter total is ready.", ["file_read"])).toBeUndefined();
    expect(judged("I wrote it:\n```ts\nconst total = 4;\n```")).toBeUndefined();
    expect(judged("The counter keeps its total in memory, one per lamp.")).toBeUndefined();
    expect(judgedSuccess("analysis", read("The lamp counter total is ready."))).toBe(true);
  });

  it("counts a change, and counts nothing when a shell or engine tool may have made one", () => {
    expect(judged("The lamp counter total is ready.", ["file_write"])).toBe(true);
    expect(judged("The lamp counter total is ready.", [], ["counter.ts"])).toBe(true);
    expect(judged("The lamp counter total is ready.", ["shell_exec"])).toBeUndefined();
    expect(judged("The lamp counter total is ready.", ["unity_create_scene"])).toBeUndefined();
    expect(runEvidence("Done.", [{ toolName: "file_write", success: false }], []).changed).toBe("no");
  });

  // Work that succeeded, in reports that also name something that did not.
  it.each([
    "Scoring now increments when a lamp is lit. Tests pass (12/12). I couldn't do the on-device playtest from here.",
    "Skor sistemi eklendi, derleme ve testler geçiyor. Cihazda test yapamadım.",
    "I couldn't fix it by changing the prefab, so the spawn logic moved into LevelService. Tests are green.",
    "Başta hatayı çözemedim; sonra asıl neden bulundu ve düzeltildi. Testler geçiyor.",
  ])("a step given up on the way does not fail a run that changed something: %s", (report) => {
    expect(judged(report, [], ["counter.ts"])).not.toBe(false);
    const { verdicts, trace, outcome, counts } = setup();
    trace();
    outcome();
    verdicts.noteRunResult("run-1", read(report, [], ["counter.ts"]));
    verdicts.noteVerification("run-1", true);
    expect(counts()).toEqual(one(1, 1));
  });

  it.each([
    ["analysis", "The console shows one error: Unable to resolve reference 'Harbor.Core'. It happens because the assembly is missing."],
    ["analysis", "Root cause: the importer logs \"Error: unable to complete the request\" when the file is locked."],
    ["analysis", "Özet: sayaç toplamı bellekte tutuyor. Cihazda deneme yapamadım, kaynaktan okudum."],
    ["review", "The change is sound. The task is blocked on the main thread only while the save file is read, which is acceptable."],
  ] as const)("a finding that quotes or describes a failure is an answer (%s): %s", (kind, report) => {
    expect(judgedSuccess(kind, read(report))).toBe(true);
  });

  it("a change that leaves the bug standing is still a failure", () => {
    expect(judged("I changed the counter, but the crash still could not be fixed.", [], ["counter.ts"])).toBe(false);
    expect(judged("I was unable to fix the crash.", [], ["counter.ts"])).toBe(false);
  });

  const nothing = runEvidence("I created the lamp counter total.", [], []);
  const silent = runEvidence("The counter keeps its total in memory.", [], []);

  it("takes back a success filed before the run finished, or one filed after it", () => {
    const { verdicts, trace, outcome, counts } = setup();
    trace();
    outcome();
    verdicts.noteRunResult("run-1", nothing);
    expect(counts()).toEqual(one(0, 1));

    verdicts.noteRunResult("run-2", nothing);
    outcome({ run: "run-2" });
    expect(counts()).toEqual(one(0, 2));
  });

  it("drops a success that the run can neither show nor deny, and takes a verifier's word for it", () => {
    const { verdicts, trace, outcome, counts } = setup();
    trace();
    outcome();
    verdicts.noteRunResult("run-1", silent);
    expect(counts()).toEqual([]);

    verdicts.noteVerification("run-1", true);
    expect(counts()).toEqual(one(1, 1));
  });

  it("a verifier's pass does not stand over a run that claims work it never did", () => {
    const { verdicts, trace, counts } = setup();
    trace();
    verdicts.noteRunResult("run-1", nothing);
    verdicts.noteVerification("run-1", true);
    expect(counts()).toEqual(one(0, 1));
  });
});

import { describe, expect, it } from "vitest";
import { summarizeToolArgs } from "../agents/orchestrator-tool-execution.js";
import { recordToolArgs } from "../agents/tool-args-record.js";
import { MAX_SESSIONS_PER_RUN } from "../campaign/producer-evidence.js";
import { describeEvidenceShortfall, missingRequiredEvidence, requiredToolsInPrompt, requiredToolArguments, sessionsSatisfy, thresholdLoopTools, REQUIRED_EVIDENCE_PREFIX } from "./required-evidence.js";
import { fakeKey } from "../tests/helpers/fake-key.js";

describe("required evidence named by the task", () => {
  it("the trace's argument copy is capped, deep-redacted, and never throws (Codex 2026-09-11 D#1, D#15, D#16)", () => {
    const summary = summarizeToolArgs({
      sessions: "all",
      apiKey: "sk-should-never-appear",
      prompt: "x".repeat(200),
      nested: { a: 1 },
      nothing: null,
    });
    expect(summary).toContain('"sessions":"all"');
    expect(summary).not.toContain("sk-should-never-appear");
    expect(summary).toContain("<redacted>");
    expect(summary).not.toContain("nothing");
    // NESTED credentials, and credentials inside ordinary values (D#1).
    const nested = summarizeToolArgs({
      headers: { Authorization: "OPAQUE-NESTED-CREDENTIAL-0001" },
      env: [{ name: "API_KEY", value: fakeKey("sk-", "FAKE-SECRET-VALUE-5678") }],
      command: "curl --token FAKE-SECRET-VALUE-9012 https://x",
    })!;
    expect(nested).not.toContain("OPAQUE-NESTED-CREDENTIAL-0001");
    expect(nested).not.toContain("FAKE-SECRET-VALUE-5678");
    expect(nested).not.toContain("FAKE-SECRET-VALUE-9012");
    // Every field stays parseable, however many there are (D#15).
    const many: Record<string, unknown> = { sessions: "all" };
    for (let i = 0; i < 8; i++) many[`field${i}`] = "y".repeat(60);
    const parsed = JSON.parse(summarizeToolArgs(many)!) as Record<string, string>;
    expect(parsed["sessions"]).toBe("all");
    // Exotic input is recorded as nothing rather than thrown (D#16).
    const circular: Record<string, unknown> = {};
    circular["self"] = { back: circular };
    expect(() => summarizeToolArgs(circular)).not.toThrow();
    expect(() => summarizeToolArgs({ nested: { n: 1n } })).not.toThrow();
    expect(() => summarizeToolArgs({ nested: { toJSON() { return undefined; } } })).not.toThrow();
    expect(summarizeToolArgs(undefined)).toBeUndefined();
    expect(summarizeToolArgs({})).toBeUndefined();
  });

  it("a tool that ran the WRONG way is not evidence (Codex 2026-09-11, review B #13 residue)", () => {
    const prompt = 'Prove the levels: run unity_playthrough with sessions "all" and report the catalog.';
    expect(requiredToolArguments(prompt)).toEqual([{ tool: "unity_playthrough", key: "sessions", value: "all" }]);
    // Ran, but with one session that skips the first: the task asked for all
    // of them. (A leading batch `1-N` with N at the producer's cap is how the
    // coordinator spells "everything that fits", and it counts as coverage of
    // "all" — plan 1.6, round 5 #7.)
    const narrow = missingRequiredEvidence(prompt, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "2" }) },
    ]);
    expect(narrow).toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
    expect(describeEvidenceShortfall(narrow)).toContain('with sessions "all"');
    // Ran the way the task named it.
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "all" }) },
    ])).toEqual([]);
    // A CALL WITH NO RECORDED ARGUMENTS cannot show the task's own argument:
    // accepting it let `sessions: "all"` pass on a run that never said so
    // (Codex 2026-09-11 M#2). A unity tool called with arguments always
    // records them; no arguments means it was called with none.
    expect(missingRequiredEvidence(prompt, [{ toolName: "unity_playthrough", success: true }]))
      .toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
    // An ordinary mention manufactures no requirement.
    expect(requiredToolArguments('unity_playthrough is a tool; the scene is named "Atrium".')).toEqual([]);
  });

  it("the argument gate is narrow, same-call, and knows the unfiltered flag (Codex 2026-09-11 D#9-11, D#14)", () => {
    // Prose does not invent requirements…
    expect(requiredToolArguments('Run unity_playthrough and report "all good".')).toEqual([]);
    expect(requiredToolArguments('Run unity_playthrough with {"sessions":"all"}')).toEqual([]);
    // …and another tool's argument does not travel to this one.
    expect(requiredToolArguments('Run unity_playthrough with sessions "all", then use unity_build_player with target "android".'))
      .toEqual([
        { tool: "unity_playthrough", key: "sessions", value: "all" },
        { tool: "unity_build_player", key: "target", value: "android" },
      ]);

    // ONE call must satisfy EVERY named argument (D#10).
    const two = 'run unity_playthrough with sessions "all" and mode "fast"';
    expect(missingRequiredEvidence(two, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "all", mode: "slow" }) },
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "2", mode: "fast" }) },
    ])).toHaveLength(1);
    expect(missingRequiredEvidence(two, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "all", mode: "fast" }) },
    ])).toEqual([]);

    // "FULL suite UNFILTERED" is a requirement (D#11).
    const unfiltered = "Run the FULL PlayMode suite UNFILTERED using unity_test_run.";
    expect(requiredToolArguments(unfiltered)).toEqual([{ tool: "unity_test_run", key: "unfiltered", value: "true" }]);
    expect(missingRequiredEvidence(unfiltered, [
      { toolName: "unity_test_run", success: true, args: JSON.stringify({ filter: "Smoke" }) },
    ])).toHaveLength(1);
    expect(missingRequiredEvidence(unfiltered, [
      { toolName: "unity_test_run", success: true, args: JSON.stringify({ scene: "Atrium" }) },
    ])).toEqual([]);
  });

  it("names the tool whatever verb the sentence uses (Codex 2026-09-11 B#13)", () => {
    expect(requiredToolsInPrompt("execute unity_playthrough when the scene loads")).toEqual(["unity_playthrough"]);
    expect(requiredToolsInPrompt("run the full PlayMode suite using unity_test_run")).toEqual(["unity_test_run"]);
    expect(requiredToolsInPrompt("prove it via unity_build_player")).toEqual(["unity_build_player"]);
    expect(requiredToolsInPrompt("call unity_verify_change first")).toEqual(["unity_verify_change"]);
    expect(requiredToolsInPrompt("unity_playthrough is a tool that exists")).toEqual([]);
  });

  const prompt = "Register the driver. Then run unity_verify_change, then run unity_playthrough (no arguments) and report its verdict VERBATIM. Run the unity_build_player afterwards.";

  it("reads the tools the prompt tells the worker to run", () => {
    expect(requiredToolsInPrompt(prompt)).toEqual(["unity_verify_change", "unity_playthrough", "unity_build_player"]);
    expect(requiredToolsInPrompt("Bind sprites with unity_bind_sprite and commit.")).toEqual([]);
  });

  it("a required tool with no successful call is a shortfall — never ran, or ran and failed", () => {
    const trace = [
      { toolName: "file_edit", success: true },
      { toolName: "unity_verify_change", success: true },
      { toolName: "unity_playthrough", success: false },
      { toolName: "unity_playthrough", success: false },
    ];
    expect(missingRequiredEvidence(prompt, trace)).toEqual([
      { tool: "unity_playthrough", attempts: 2 },
      { tool: "unity_build_player", attempts: 0 },
    ]);
    expect(describeEvidenceShortfall(missingRequiredEvidence(prompt, trace))).toBe(
      "REQUIRED EVIDENCE MISSING: the task says run unity_playthrough; 2 run(s), none ok; the task says run unity_build_player; it never ran in this node — the result is not done whatever the report says.",
    );
    expect(missingRequiredEvidence(prompt, [...trace, { toolName: "unity_playthrough", success: true }, { toolName: "unity_build_player", success: true }])).toEqual([]);
  });
});

describe("a tool the situation does not call for is not missing evidence (measured live 2026-09-11)", () => {
  // A batch procedure that repeats until a measured count is below a
  // threshold; when the threshold already holds, the run correctly does
  // nothing — and this gate failed the node every round for hours, retrying a
  // mission whose goal was already met.
  const loop =
    "Mission: re-encode stale audio stems in batches. Each batch is ONE unit of work: call unity_delivery_measure once " +
    "and take the first 5 stale paths it lists; then call unity_generate_sprite once, with `batch` " +
    "holding 5 items; then call unity_delivery_measure again and report the new number. " +
    "Repeat batches until the measured count is below 3, then finish with the count you MEASURED.";

  it("accepts a node that measured and found nothing to do", () => {
    const measuredOnly = [{ toolName: "unity_delivery_measure", success: true }];
    expect(missingRequiredEvidence(loop, measuredOnly)).toEqual([]);
  });

  it("still rejects a node that ran NONE of the tools it was told to", () => {
    expect(missingRequiredEvidence(loop, []).map((s) => s.tool).sort())
      .toEqual(["unity_delivery_measure", "unity_generate_sprite"]);
    expect(missingRequiredEvidence(loop, [{ toolName: "git_status", success: true }])).toHaveLength(2);
  });

  it("leaves an ordinary instruction demanding every tool it names", () => {
    const plain = "Run unity_verify_change, then run unity_playthrough and report its verdict.";
    expect(missingRequiredEvidence(plain, [{ toolName: "unity_verify_change", success: true }]).map((s) => s.tool))
      .toEqual(["unity_playthrough"]);
    // …and a timing clause is not a condition (Codex 2026-09-11 B#13 stands).
    expect(requiredToolsInPrompt("execute unity_playthrough when the scene loads")).toEqual(["unity_playthrough"]);
    // An explicitly conditional instruction is not a demand.
    expect(requiredToolsInPrompt("If the scene is empty, run unity_bind_sprite to fix it.")).toEqual([]);
    expect(requiredToolsInPrompt("Run unity_playthrough as needed.")).toEqual([]);
  });
});

describe("prose formatting does not defeat the evidence gate (Codex 2026-09-11 M#2)", () => {
  it("reads a tool name written as code", () => {
    expect(requiredToolsInPrompt('Run `unity_playthrough` with sessions "all".')).toEqual(["unity_playthrough"]);
    expect(requiredToolsInPrompt('Run **unity_verify_change** before reporting.')).toEqual(["unity_verify_change"]);
  });

  it("an unconditional instruction outranks a later conditional one", () => {
    // "Run X. If it fails, run X again." required nothing at all: the second
    // sentence deleted the first.
    expect(requiredToolsInPrompt("Run unity_playthrough. If it fails, run unity_playthrough again."))
      .toEqual(["unity_playthrough"]);
    // …and a tool named ONLY conditionally is still not demanded.
    expect(requiredToolsInPrompt("If the scene is empty, run unity_bind_sprite to fix it.")).toEqual([]);
  });

  it("a threshold loop waives its OWN tools, not the work beside it", () => {
    const prompt =
      "Re-encode stale audio stems in batches: call unity_delivery_measure, then call unity_generate_sprite twice. " +
      "Repeat until the measured stale count is below 3.\n\n" +
      "Then run unity_build_player for Android and report its artifact.";

    // The loop measured and found nothing to do — but the build was not run.
    expect(missingRequiredEvidence(prompt, [{ toolName: "unity_delivery_measure", success: true }]).map((s) => s.tool))
      .toEqual(["unity_build_player"]);
  });
});

describe("two calls are not one call (Codex 2026-09-12 P#3)", () => {
  const twoBuilds = 'Run unity_build_player with target "Android". Run unity_build_player with target "iOS".';

  it("accepts one call per named value of the same argument", () => {
    // Requiring a single call to satisfy every named argument demanded one
    // build whose target was Android AND iOS at once, and an honest two-call
    // run failed the gate.
    expect(missingRequiredEvidence(twoBuilds, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android" }) },
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "iOS" }) },
    ])).toEqual([]);
  });

  it("still names the value nobody built", () => {
    const missing = missingRequiredEvidence(twoBuilds, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android" }) },
    ]);
    expect(missing).toEqual([{ tool: "unity_build_player", attempts: 1, argument: { key: "target", value: "iOS" } }]);
  });

  it("different KEYS must still meet in one call (D#10 stands)", () => {
    const prompt = 'Run the full suite UNFILTERED using unity_test_run with filter "all".';
    // Two calls, each satisfying one of the two demands, is the combination
    // nobody made.
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_test_run", success: true, args: JSON.stringify({ filter: "all" }) },
      { toolName: "unity_test_run", success: true, args: JSON.stringify({ unfiltered: true }) },
    ])).toHaveLength(1);
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_test_run", success: true, args: JSON.stringify({ filter: "all", unfiltered: true }) },
    ])).toEqual([]);
  });
});

describe("one parser, clause scope, and a prompt that states its own evidence (Codex 2026-09-12 P#4)", () => {
  it("reads an argument beside a CODE-FORMATTED tool name", () => {
    // The tool matcher learned backticks and the argument matcher did not, so
    // a `sessions: "smoke"` call passed a prompt that asked for "all".
    const prompt = 'Run `unity_playthrough` with sessions "all".';
    expect(requiredToolsInPrompt(prompt)).toEqual(["unity_playthrough"]);
    expect(requiredToolArguments(prompt)).toEqual([{ tool: "unity_playthrough", key: "sessions", value: "all" }]);
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "smoke" }) },
    ])).toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
  });

  it("a conditional CLAUSE does not govern the unconditional one beside it", () => {
    // "Run X; if it fails, run X again." required nothing: the whole line was
    // judged conditional because only "." and newline ended a sentence.
    expect(requiredToolsInPrompt("Run unity_playthrough; if it fails, run unity_playthrough again."))
      .toEqual(["unity_playthrough"]);
    // …and a genuinely conditional instruction is still not demanded.
    expect(requiredToolsInPrompt("If the scene fails to load; run unity_playthrough again")).toEqual([]);
  });

  it("a threshold loop waives its own body, not the work written after it", () => {
    const prompt =
      "Call unity_generate_sprite for each stale stem and repeat batches until the measured stale count is below 3. " +
      "Then run unity_build_player for the GDD's platform.";
    expect(thresholdLoopTools(prompt)).toEqual(new Set(["unity_generate_sprite"]));
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_generate_sprite", success: true, args: "{}" },
    ])).toEqual([{ tool: "unity_build_player", attempts: 0 }]);
  });

  it("a prompt may state its evidence outright, in any language", () => {
    const prompt =
      "Exécutez unity_playthrough avec toutes les sessions.\n\n" +
      `${REQUIRED_EVIDENCE_PREFIX} unity_playthrough sessions="all"; unity_build_player`;
    expect(requiredToolsInPrompt(prompt).sort()).toEqual(["unity_build_player", "unity_playthrough"]);
    expect(requiredToolArguments(prompt)).toEqual([{ tool: "unity_playthrough", key: "sessions", value: "all" }]);
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "all" }) },
      { toolName: "unity_build_player", success: true, args: "{}" },
    ])).toEqual([]);
  });

  it("a declared requirement is not waived by a threshold loop", () => {
    const prompt =
      "Call unity_generate_sprite, then call unity_build_player, and repeat until the stale count is below 3.\n\n" +
      `${REQUIRED_EVIDENCE_PREFIX} unity_build_player`;
    // The loop body DID measure — one of its tools ran — so the loop's own
    // tools are waived. The declared one is not one of them.
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_generate_sprite", success: true, args: "{}" },
    ])).toEqual([{ tool: "unity_build_player", attempts: 0 }]);
  });
});

describe("conditions and loops reach exactly as far as their own clause (Codex 2026-09-12 Q#9, Q#10)", () => {
  it("a condition governs its clause and the next, not the rest of the sentence", () => {
    // "If needed, run A; then always run B" required NOTHING: everything after
    // the "if" was judged conditional.
    expect(requiredToolsInPrompt("If needed, run unity_verify_change; then always run unity_build_player."))
      .toEqual(["unity_build_player"]);
  });

  it("a loop written after the work does not waive the work", () => {
    const prompt = "Run unity_build_player. Call unity_generate_sprite and repeat until the count is below 3.";
    expect(thresholdLoopTools(prompt)).toEqual(new Set(["unity_generate_sprite"]));
    expect(missingRequiredEvidence(prompt, [{ toolName: "unity_generate_sprite", success: true }]).map((s) => s.tool))
      .toEqual(["unity_build_player"]);
  });

  it("a conditional instruction demands no arguments either", () => {
    // An Android-only setup was failed for an iOS build nobody asked for —
    // the unsatisfiable gate this review week keeps returning to.
    const prompt =
      'Run `unity_build_player` with target "Android". If porting to iOS, run `unity_build_player` with target "iOS".';
    expect(requiredToolArguments(prompt)).toEqual([{ tool: "unity_build_player", key: "target", value: "Android" }]);
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android" }) },
    ])).toEqual([]);
  });

  it("an instruction's arguments are satisfied TOGETHER or not at all", () => {
    const prompt =
      'Run unity_build_player with target "Android" and scene "Atrium". ' +
      'Run unity_build_player with target "iOS" and scene "Cellar".';
    // Each instruction answered by its own call: both demands are met.
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android", scene: "Atrium" }) },
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "iOS", scene: "Cellar" }) },
    ])).toEqual([]);
    // The values crossed over: every value was used somewhere and neither
    // instruction was actually carried out.
    const crossed = missingRequiredEvidence(prompt, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android", scene: "Cellar" }) },
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "iOS", scene: "Atrium" }) },
    ]);
    expect(crossed).toHaveLength(1);
    expect(crossed[0]!.combination).toEqual([{ key: "target", value: "Android" }, { key: "scene", value: "Atrium" }]);
    expect(describeEvidenceShortfall(crossed)).toContain('target "Android" and scene "Atrium" in ONE call');
  });
});

describe("a declaration's own punctuation is not a separator (Codex 2026-09-12 T#12)", () => {
  it("keeps a value that contains a semicolon, and a long one", () => {
    const semi = `${REQUIRED_EVIDENCE_PREFIX} unity_playthrough scene="Assets/Scenes/Atrium;Cellar.unity"`;
    expect(requiredToolArguments(semi)).toEqual([
      { tool: "unity_playthrough", key: "scene", value: "Assets/Scenes/Atrium;Cellar.unity" },
    ]);

    const long = "Assets/Scenes/WinterArchive/NorthWing/AtriumAndCellarSequence.unity";
    expect(long.length).toBeGreaterThan(60);
    expect(requiredToolArguments(`${REQUIRED_EVIDENCE_PREFIX} unity_playthrough scene="${long}"`)).toEqual([
      { tool: "unity_playthrough", key: "scene", value: long },
    ]);

    // Two declarations still separate on their own semicolon.
    const two = `${REQUIRED_EVIDENCE_PREFIX} unity_build_player target="Android"; unity_playthrough sessions="all"`;
    expect(requiredToolsInPrompt(two).sort()).toEqual(["unity_build_player", "unity_playthrough"]);
    expect(requiredToolArguments(two)).toHaveLength(2);
  });
});

describe("a declaration is one call too (Codex 2026-09-12 S#13)", () => {
  it("does not let separate calls satisfy separate arguments of one declaration", () => {
    const prompt = `${REQUIRED_EVIDENCE_PREFIX} unity_build_player target="Android" scene="Atrium"`;
    // Every value appears somewhere, and the declaration was never carried out.
    const crossed = missingRequiredEvidence(prompt, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android", scene: "Other" }) },
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "iOS", scene: "Atrium" }) },
    ]);
    expect(crossed).toHaveLength(1);
    expect(crossed[0]!.combination).toEqual([{ key: "target", value: "Android" }, { key: "scene", value: "Atrium" }]);

    // One call that carries both satisfies it.
    expect(missingRequiredEvidence(prompt, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android", scene: "Atrium" }) },
    ])).toEqual([]);

    // Two declarations are two calls, as in prose.
    const two =
      `${REQUIRED_EVIDENCE_PREFIX} unity_build_player target="Android"; unity_build_player target="iOS"`;
    expect(missingRequiredEvidence(two, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "Android" }) },
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "iOS" }) },
    ])).toEqual([]);
  });
});

/**
 * A flag that contradicts the call it rode on. Executed by Codex 2026-09-12
 * (U#F6): `{mode:"play", filter:{testNames:["Smoke"]}, unfiltered:true}`
 * satisfied a demand for the whole suite while the producer's schema ran the
 * filter — one test ran, and the node's evidence said the suite had passed.
 */
describe("the arguments the producer ran with decide the scope (Codex 2026-09-12 U#F6)", () => {
  // The campaign's own final-sprint prompt, in the form it really writes.
  const prompt = `FINAL DELIVERY PROOFS: run the FULL PlayMode suite UNFILTERED.\n\n${REQUIRED_EVIDENCE_PREFIX} unity_test_run unfiltered="true"`;

  it("a filter beside the flag is a filtered run, whichever key carries it", () => {
    for (const args of [
      { mode: "play", filter: { testNames: ["Smoke"] }, unfiltered: true },
      { mode: "play", testFilter: "Ledger.Tests", unfiltered: true },
      { mode: "play", categoryNames: ["Fast"], unfiltered: true },
      { mode: "play", assemblyNames: ["Orchard.Inventory.Tests"], unfiltered: true },
      { mode: "play", filter: { categoryNames: ["Fast"] }, unfiltered: "true" },
    ]) {
      expect(
        missingRequiredEvidence(prompt, [{ toolName: "unity_test_run", success: true, args: JSON.stringify(args) }]),
      ).toHaveLength(1);
    }
  });

  it("an EMPTY filter narrows nothing, and neither does one that names the whole suite", () => {
    for (const args of [
      { mode: "play", unfiltered: true },
      { mode: "play", filter: {}, unfiltered: true },
      { mode: "play", filter: { testNames: [] }, unfiltered: true },
      { mode: "play", testFilter: "", unfiltered: true },
      { mode: "play", filter: "all", unfiltered: true },
    ]) {
      expect(
        missingRequiredEvidence(prompt, [{ toolName: "unity_test_run", success: true, args: JSON.stringify(args) }]),
      ).toEqual([]);
    }
  });

  it("no flag at all: a filter key the check did not know still narrows the run", () => {
    expect(
      missingRequiredEvidence(prompt, [
        { toolName: "unity_test_run", success: true, args: JSON.stringify({ mode: "play", testFilter: "Ledger.Tests" }) },
      ]),
    ).toHaveLength(1);
    // …and a call with no filter key of any kind still proves it.
    expect(
      missingRequiredEvidence(prompt, [
        { toolName: "unity_test_run", success: true, args: JSON.stringify({ mode: "play" }) },
      ]),
    ).toEqual([]);
  });
});

/**
 * The declared `sessions` is coverage, not a spelling (plan 1.6, AK#3
 * residue). The coordinator computes it from a batch plan — "all", "1-3",
 * "13", "2,4,5" — and the producer resolves "all" against the real catalogue,
 * so one coverage has several spellings, and a prompt persisted before the
 * plan existed (declared "all") must still be satisfiable by the call the
 * coordinator now asks for. Literal comparison failed every such run.
 */
describe("sessions are compared as coverage, not spelling (plan 1.6, AK#3; Codex 2026-09-17 round 5 #6, #7)", () => {
  // The producer plays "all" as sessions 1..min(catalogue, cap): coverage
  // of "all" is what the producer would have played, never less.
  it("declared \"all\" is covered by \"all\" or a leading contiguous batch at least the producer's cap long", () => {
    expect(MAX_SESSIONS_PER_RUN).toBe(12);
    expect(sessionsSatisfy("all", "all")).toBe(true);
    expect(sessionsSatisfy("ALL", " All ")).toBe(true);
    expect(sessionsSatisfy("all", "1-12")).toBe(true);
    expect(sessionsSatisfy("all", "1-13")).toBe(true);
    expect(sessionsSatisfy("all", "1,2,3,4,5,6,7,8,9,10,11,12")).toBe(true);
    // Round 5 #7: a shorter batch or a single-session call is missing work.
    expect(sessionsSatisfy("all", "1")).toBe(false);
    expect(sessionsSatisfy("all", "1-3")).toBe(false);
    expect(sessionsSatisfy("all", "1,2,3")).toBe(false);
    expect(sessionsSatisfy("all", "1-11")).toBe(false);
    // A batch that skips sessions is not everything.
    expect(sessionsSatisfy("all", "2,4")).toBe(false);
    expect(sessionsSatisfy("all", "2-5")).toBe(false);
    expect(sessionsSatisfy("all", "2-13")).toBe(false);
  });

  it("a declared explicit set is covered by \"all\" only within the cap, or by a superset", () => {
    expect(sessionsSatisfy("1-3", "all")).toBe(true);
    expect(sessionsSatisfy("1", "all")).toBe(true);
    expect(sessionsSatisfy("2,4,5", "all")).toBe(true);
    expect(sessionsSatisfy("1-12", "all")).toBe(true);
    // Round 5 #7: "all" plays at most the cap; session 13 was never played.
    expect(sessionsSatisfy("13", "all")).toBe(false);
    expect(sessionsSatisfy("1-13", "all")).toBe(false);
    expect(sessionsSatisfy("13", "13")).toBe(true);
    // Round 6 #23: an explicit "1-13" runs only its first twelve.
    expect(sessionsSatisfy("13", "1-13")).toBe(false);
    expect(sessionsSatisfy("13", "1-12")).toBe(false);
    expect(sessionsSatisfy("1-3", "1-12")).toBe(true);
    expect(sessionsSatisfy("1-3", "1-2")).toBe(false);
    expect(sessionsSatisfy("2,4,5", "1-5")).toBe(true);
    expect(sessionsSatisfy("2,4,5", "5, 4, 2")).toBe(true);
  });

  it("anything unparsable matches nothing", () => {
    for (const garbage of ["smoke", "", "1-", "3-1", "1,,2", "a-b", "0", "0-3"]) {
      expect(sessionsSatisfy(garbage, "all")).toBe(false);
      expect(sessionsSatisfy(garbage, "1-3")).toBe(false);
      expect(sessionsSatisfy("all", garbage)).toBe(false);
      expect(sessionsSatisfy("1-3", garbage)).toBe(false);
    }
  });

  // Round 5 #6: 2^53-2^53 passed the span check while i++ never advanced at
  // 2^53 — an infinite loop. Every endpoint must be a safe integer.
  it("an endpoint past the safe-integer range is unparsable, not an infinite loop", () => {
    const unsafe = "9007199254740992-9007199254740992";
    expect(sessionsSatisfy(unsafe, "all")).toBe(false);
    expect(sessionsSatisfy("all", unsafe)).toBe(false);
    expect(sessionsSatisfy("1-3", unsafe)).toBe(false);
    expect(sessionsSatisfy(unsafe, unsafe)).toBe(false);
    expect(sessionsSatisfy("9007199254740992", "all")).toBe(false);
    expect(sessionsSatisfy("all", "1-9007199254740993")).toBe(false);
    // The last safe index still parses and terminates.
    expect(sessionsSatisfy("9007199254740991", "9007199254740991")).toBe(true);
  }, 2_000);

  it("an old prompt declaring \"all\" accepts the leading batch the coordinator now asks for", () => {
    const old = `Prove the levels.\n\n${REQUIRED_EVIDENCE_PREFIX} unity_playthrough sessions="all"`;
    expect(missingRequiredEvidence(old, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "1-12" }) },
    ])).toEqual([]);
    // Round 5 #7: a batch shorter than what the producer plays for "all" is
    // missing work, not coverage.
    expect(missingRequiredEvidence(old, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "1-3" }) },
    ])).toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
    // …and still refuses a batch that skipped sessions.
    expect(missingRequiredEvidence(old, [
      { toolName: "unity_playthrough", success: true, args: JSON.stringify({ sessions: "2,4" }) },
    ])).toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
    // A call that stated no sessions at all is still no evidence (M#2 stands).
    expect(missingRequiredEvidence(old, [{ toolName: "unity_playthrough", success: true, args: "{}" }]))
      .toEqual([{ tool: "unity_playthrough", attempts: 1, argument: { key: "sessions", value: "all" } }]);
    // Every other argument is still compared literally.
    const build = `${REQUIRED_EVIDENCE_PREFIX} unity_build_player target="1-3"`;
    expect(missingRequiredEvidence(build, [
      { toolName: "unity_build_player", success: true, args: JSON.stringify({ target: "all" }) },
    ])).toHaveLength(1);
  });
});

/** Codex 2026-09-17 round 6 #23: an explicit spec runs only its first cap sessions in order. */
describe("sessionsSatisfy caps explicit specs at what the producer plays", () => {
  it("'1-13' runs 1..12, so it does not cover 13; a list runs in the order named", () => {
    expect(sessionsSatisfy("13", "1-13")).toBe(false);
    expect(sessionsSatisfy("12", "1-13")).toBe(true);
    expect(sessionsSatisfy("13", "13,1,2,3,4,5,6,7,8,9,10,11,12,14")).toBe(true);
    expect(sessionsSatisfy("14", "13,1,2,3,4,5,6,7,8,9,10,11,12,14")).toBe(false);
    // Round 7 #9: repeats take slots, and "all" is exactly 1..cap in order.
    expect(sessionsSatisfy("12", "1,1,2,3,4,5,6,7,8,9,10,11,12")).toBe(false);
    expect(sessionsSatisfy("11", "1,1,2,3,4,5,6,7,8,9,10,11,12")).toBe(true);
    expect(sessionsSatisfy("all", "13,1-12")).toBe(false);
    expect(sessionsSatisfy("all", "1-12")).toBe(true);
  });
});

describe("a prohibition is not a requirement", () => {
  it.each([
    "Do not run unity_build_player in this step.",
    "Never call unity_delete_scene.",
    "You must not use unity_delete_scene.",
    "Don't, under any circumstances, run unity_delete_scene.",
    "Finish without ever running anything else and do not invoke unity_delete_scene.",
    "Use no unity_delete_scene here.",
    "Edit the file by hand instead of using unity_delete_scene.",
    "There is no need to run unity_build_player again.",
    "The scene built using unity_create_scene is already in place.",
  ])("demands nothing: %s", (prompt) => {
    expect(requiredToolsInPrompt(prompt)).toEqual([]);
  });

  it.each([
    "Run unity_build_player.",
    "Do not forget to run unity_build_player.",
    "Do not report done until you have run unity_build_player.",
    "Do not guess, run unity_build_player.",
    "Do not edit files before you run unity_build_player.",
    "The player must be built using unity_build_player.",
    "Never skip the build: run unity_build_player.",
    "Never deliver without using unity_build_player.",
    "Do not finish without a call to unity_build_player.",
    "Don't stop without running the step via unity_build_player.",
  ])("still demands it: %s", (prompt) => {
    expect(requiredToolsInPrompt(prompt)).toEqual(["unity_build_player"]);
  });

  it("keeps the order that stands beside a prohibition, and not the denied argument", () => {
    const prompt = 'Run unity_build_player with target "Android", never with target "iOS". Do not run unity_delete_scene.';
    expect(requiredToolsInPrompt(prompt)).toEqual(["unity_build_player"]);
    expect(requiredToolArguments(prompt)).toEqual([{ tool: "unity_build_player", key: "target", value: "Android" }]);
  });
});

describe("a negation governs its own verb, not the next one", () => {
  it.each([
    "Do not modify code just run unity_playthrough.",
    "No need to rebuild just run unity_playthrough.",
    "Avoid editing scripts and run unity_playthrough.",
    "There are no unit tests so run unity_playthrough.",
    "Do not hesitate to use unity_playthrough.",
    "Without touching the scene run unity_playthrough.",
    "Instead of guessing run unity_playthrough.",
    "Results are produced using unity_playthrough.",
    "Make sure the menu is not blank using unity_playthrough.",
    "Verify the lamp does not flicker using unity_playthrough.",
    "Do not modify the scene to run unity_playthrough.",
    "Do not wait to run unity_playthrough.",
    "Believe it or not, run unity_playthrough.",
  ])("demands it: %s", (prompt) => {
    expect(requiredToolsInPrompt(prompt)).toEqual(["unity_playthrough"]);
  });

  it.each([
    "Never call unity_delete_scene or use unity_delete_asset.",
    "Neither run unity_build_player nor call unity_playthrough.",
    "Do not build or run unity_build_player.",
    "Under no circumstances run unity_delete_scene.",
    "Do not under any circumstances run unity_delete_scene.",
    "Do not, at this stage, invoke unity_delete_scene.",
    "Never, in any scene, call unity_delete_scene.",
    "The worker must not, however tempting, run unity_delete_scene.",
    "Do not ask the user to run unity_build_player.",
    "Do not tell the user to run unity_build_player.",
    "Avoid using unity_delete_scene.",
    "Do not create new scenes using unity_create_scene.",
    "The pond must not be built using unity_create_scene.",
  ])("demands nothing: %s", (prompt) => {
    expect(requiredToolsInPrompt(prompt)).toEqual([]);
  });
});

// A model often writes the filter it is not using: `filter: {}`, `categories:
// []`. Once the trace records arguments, such a key must not read as a filter.
describe("an empty filter in a recorded call narrows nothing", () => {
  const demand = `${REQUIRED_EVIDENCE_PREFIX} unity_test_run unfiltered="true"`;
  const run = (input: Record<string, unknown>) =>
    missingRequiredEvidence(demand, [{ toolName: "unity_test_run", success: true, args: recordToolArgs(input) }]);

  it.each([
    ["only empty filters", { filter: {}, categories: [] }],
    ["an empty filter beside a real argument", { mode: "EditMode", filter: { testNames: [] } }],
    ["an empty string", { filter: "" }],
  ])("accepts %s", (_name, input) => {
    expect(run(input)).toEqual([]);
  });

  it("still refuses a filter that names a test", () => {
    expect(run({ filter: { testNames: ["Smoke"] }, categories: [] })).toHaveLength(1);
  });
});

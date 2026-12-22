import { describe, expect, it } from "vitest";
import { AgentPhase, type AgentState } from "../agent-state.js";
import {
  isTerminalFailureReport,
  planVerifierPipeline,
} from "./verifier-pipeline.js";
import { resetNoWorkEvidenceGates } from "./verifier-pipeline.js";

function createState(overrides: Partial<AgentState> = {}): AgentState {
  return {
    phase: AgentPhase.EXECUTING,
    taskDescription: "Investigate the Unity level issue",
    iteration: 2,
    plan: "Inspect the relevant asset and verify the real failure path",
    stepResults: [],
    failedApproaches: [],
    reflectionCount: 0,
    lastReflection: null,
    consecutiveErrors: 0,
    learnedInsights: [],
    ...overrides,
  };
}

const DEBUG_TASK = {
  type: "debugging",
  complexity: "complex",
  criticality: "high",
} as const;

const IMPLEMENTATION_TASK = {
  type: "implementation",
  complexity: "moderate",
  criticality: "medium",
} as const;

describe("verifier-pipeline", () => {
  it("continues when compilable changes still need clean verification", () => {
    const plan = planVerifierPipeline({
      prompt: "Fix the runtime error",
      draft: "All fixed.\nDONE",
      state: createState(),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set(["src/runtime/reviewer.ts"]),
        touchedFiles: new Set(["src/runtime/reviewer.ts"]),
        hasCompilableChanges: true,
        lastBuildOk: false,
        lastVerificationAt: null,
      },
      buildVerificationGate: "[VERIFICATION REQUIRED] Run the relevant verification.",
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-build",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.reviewRequired).toBe(false);
    expect(plan.initialDecision).toBe("continue");
    expect(plan.gate).toContain("[VERIFIER PIPELINE]");
    expect(plan.gate).toContain("build");
  });

  it("continues when a failing path still lacks targeted verification", () => {
    const plan = planVerifierPipeline({
      prompt: "Analyze why the Unity editor crashed",
      draft: "All 100 levels analyzed.\nDONE",
      state: createState({
        stepResults: [
          { toolName: "list_directory", success: true, summary: "Listed Assets/Resources/Levels", timestamp: Date.now() - 500 },
          { toolName: "file_read", success: false, summary: "Level_031.asset not found", timestamp: Date.now() - 250 },
        ],
      }),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["Assets/Resources/Levels/Level_031.asset"]),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-repro",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.reviewRequired).toBe(false);
    expect(plan.initialDecision).toBe("continue");
    expect(plan.gate).toContain("[VERIFIER PIPELINE]");
    expect(plan.gate).toContain("targeted-repro");
  });

  it("approves honest terminal blocker drafts without forcing another review pass", () => {
    const plan = planVerifierPipeline({
      prompt: "Fix the broken asset",
      draft: "The asset is missing and the task is blocked until the user restores it.",
      state: createState({
        stepResults: [
          { toolName: "file_read", success: false, summary: "Asset missing", timestamp: Date.now() - 100 },
        ],
      }),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-blocked",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.evidence.hasTerminalFailureReport).toBe(true);
    expect(plan.reviewRequired).toBe(false);
    expect(plan.initialDecision).toBe("approve");
  });

  it("approves bounded Temp shell tasks without forcing completion review", () => {
    const plan = planVerifierPipeline({
      prompt: "Temp altında `strada_autonomy_smoke.txt` oluştur, içine `autonomy ok` yaz, sonra dosyayı oku ve sil.",
      draft: "Temp görevini tamamladım.",
      state: createState({
        stepResults: [
          { toolName: "list_directory", success: true, summary: "Listed Temp", timestamp: Date.now() - 900 },
          { toolName: "shell_exec", success: true, summary: "Touched Temp workspace", timestamp: Date.now() - 750 },
          { toolName: "glob_search", success: true, summary: "Matched strada_autonomy_smoke.txt", timestamp: Date.now() - 600 },
          { toolName: "file_write", success: true, summary: "Wrote Temp/strada_autonomy_smoke.txt", timestamp: Date.now() - 450 },
          { toolName: "file_read", success: true, summary: "Read Temp/strada_autonomy_smoke.txt", timestamp: Date.now() - 300 },
          { toolName: "file_delete", success: true, summary: "Deleted Temp/strada_autonomy_smoke.txt", timestamp: Date.now() - 150 },
        ],
      }),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["Temp/strada_autonomy_smoke.txt"]),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-temp-shell",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.reviewRequired).toBe(false);
    expect(plan.initialDecision).toBe("approve");
    expect(plan.summary).toContain("No additional verifier review");
  });

  it("keeps the pipeline open for a draft that declares done and leaves its own questions open", () => {
    const plan = planVerifierPipeline({
      prompt: "Fix the runtime issue and keep going until the real issue is verified",
      draft: `Build successful. Strada.Core compatible fixes are complete.

Remaining potential issues:
- ArrowInputSystem may still scan every arrow on input.
- If the freeze continues, inspect Unity Profiler CPU Usage and Call Stack.
DONE`,
      state: createState({
        stepResults: [
          { toolName: "file_read", success: true, summary: "Read ArrowInputSystem.cs", timestamp: Date.now() - 300 },
          { toolName: "file_read", success: true, summary: "Read GameRenderer.cs", timestamp: Date.now() - 200 },
        ],
      }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now() - 100,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-debug-review",
      taskStartedAtMs: Date.now() - 1000,
    });

    // The four LLM review stages used to decide this. What they were catching is
    // a property of the text — a completion claim beside open investigations —
    // and draftLeavesOpenInvestigations reads it without a model call.
    expect(plan.initialDecision).toBe("continue");
    expect(plan.reviewRequired).toBe(false);
    expect(plan.gate).toMatch(/investigations|unresolved/i);
  });



  it("asks for a replan when the same error keeps coming back", () => {
    // "Replan" used to arrive only as an LLM review verdict. The deterministic
    // equivalent was already here and unread: the same-error check exists to say
    // the current approach is not working, which is what a replan is.
    const sameFailure = {
      toolName: "dotnet_build",
      success: false,
      summary: "error CS0103: the name 'Foo' does not exist in the current context",
      timestamp: Date.now(),
    };
    const plan = planVerifierPipeline({
      prompt: "Fix the build error",
      draft: "Fixed it.\nDONE",
      state: createState({
        stepResults: [
          { ...sameFailure, timestamp: Date.now() - 300 },
          { ...sameFailure, timestamp: Date.now() - 200 },
          { ...sameFailure, timestamp: Date.now() - 100 },
        ],
      }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["Assets/A.cs"]),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now() - 50,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-same-error",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.initialDecision).toBe("replan");
    expect(plan.gate).toContain("REPLAN REQUIRED");
  });

  it("hard-blocks completion when build tools are unavailable but verification debt is outstanding", () => {
    // The old behavior collapsed missing tooling to not_applicable, which let
    // a disconnected Unity bridge delete the build gate and approve unverified
    // compilable changes (measured: milestones went green on an UNKNOWN compile status).
    const plan = planVerifierPipeline({
      prompt: "fix the level editor",
      draft: "I updated the ArrowLevelEditorWindow.cs file to fix the issue.",
      state: createState({
        stepResults: [
          { toolName: "file_read", success: true, summary: "Read ArrowLevelEditorWindow.cs", timestamp: Date.now() - 300 },
          { toolName: "file_edit", success: true, summary: "Updated ArrowLevelEditorWindow.cs", timestamp: Date.now() - 100 },
        ],
      }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(["Assets/Editor/ArrowLevelEditorWindow.cs"]),
        touchedFiles: new Set(["Assets/Editor/ArrowLevelEditorWindow.cs"]),
        hasCompilableChanges: true,
        lastBuildOk: false,
        lastVerificationAt: null,
      },
      buildVerificationGate: "[VERIFICATION REQUIRED] Run build",
      conformanceGate: null,
      logEntries: [],
      chatId: "test-build-tools",
      taskStartedAtMs: Date.now() - 1000,
      buildToolsAvailable: false,
    });

    const buildCheck = plan.checks.find(c => c.name === "build");
    expect(buildCheck?.status).toBe("issues");
    expect(buildCheck?.gate).toContain("VERIFICATION TOOLING UNAVAILABLE");
    expect(plan.initialDecision).toBe("continue");
  });

  it("stays not_applicable without verification debt, and lets an honest blocked report through", () => {
    const base = {
      prompt: "fix the level editor",
      state: createState({
        stepResults: [
          { toolName: "file_read", success: true, summary: "Read file", timestamp: Date.now() - 300 },
        ],
      }),
      task: IMPLEMENTATION_TASK,
      conformanceGate: null,
      logEntries: [],
      chatId: "test-build-tools-2",
      taskStartedAtMs: Date.now() - 1000,
      buildToolsAvailable: false,
    } as const;

    // No compilable debt → genuinely nothing to verify.
    const noDebt = planVerifierPipeline({
      ...base,
      draft: "Investigated and documented the findings.",
      verificationState: {
        pendingFiles: new Set<string>(),
        touchedFiles: new Set<string>(),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
    });
    expect(noDebt.checks.find(c => c.name === "build")?.status).toBe("not_applicable");

    // Debt + an honest terminal failure report → recorded as issues, but no
    // gate: the honest blocked report is the accepted exit.
    const honest = planVerifierPipeline({
      ...base,
      draft: "Blocked: the Unity bridge is down, so the compile could not run. The change to Foo.cs remains unverified.",
      verificationState: {
        pendingFiles: new Set(["Assets/Foo.cs"]),
        touchedFiles: new Set(["Assets/Foo.cs"]),
        hasCompilableChanges: true,
        lastBuildOk: false,
        lastVerificationAt: null,
      },
      buildVerificationGate: "[VERIFICATION REQUIRED] Run build",
    });
    const honestBuild = honest.checks.find(c => c.name === "build");
    expect(honestBuild?.status).toBe("issues");
    expect(honestBuild?.gate).toBeUndefined();
  });

  it("exposes buildToolsAvailable on the plan when explicitly set", () => {
    const plan = planVerifierPipeline({
      prompt: "fix arrow input",
      draft: "Fixed ArrowInputSystem.cs.\nDONE",
      state: createState({
        stepResults: [
          { toolName: "file_read", success: true, summary: "Read ArrowInputSystem.cs", timestamp: Date.now() - 300 },
          { toolName: "file_edit", success: true, summary: "Updated ArrowInputSystem.cs", timestamp: Date.now() - 100 },
        ],
      }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(["Assets/Game/Systems/ArrowInputSystem.cs"]),
        touchedFiles: new Set(["Assets/Game/Systems/ArrowInputSystem.cs"]),
        hasCompilableChanges: true,
        lastBuildOk: false,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "test-expose",
      taskStartedAtMs: Date.now() - 1000,
      buildToolsAvailable: false,
    });

    expect(plan.buildToolsAvailable).toBe(false);
  });

  it("exposes buildToolsAvailable as undefined when not explicitly set", () => {
    const plan = planVerifierPipeline({
      prompt: "fix runtime issue",
      draft: "All fixed.\nDONE",
      state: createState(),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["src/utils/helpers.ts"]),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now() - 200,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "test-default",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.buildToolsAvailable).toBeUndefined();
  });


  it("carries an unassembled-game gate through to a blocking check", () => {
    // The end of the chain: StradaConformanceGuard opens the gate, the pipeline
    // has to turn it into an issue rather than let the draft's DONE stand.
    const plan = planVerifierPipeline({
      prompt: "Build the irrigation module",
      draft: "Every module created and compiling.\nDONE",
      state: createState(),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["Assets/Modules/IrrigationModule/Scripts/IrrigationModuleConfig.cs"]),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now() - 100,
      },
      buildVerificationGate: null,
      conformanceGate:
        "[STRADA GAME NOT ASSEMBLED] This run wrote module code but the project is not a runnable game: no .unity scene was produced.",
      logEntries: [],
      chatId: "chat-scene",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.initialDecision).not.toBe("complete");
    expect(plan.gate).toContain("GAME NOT ASSEMBLED");
    // The summary names the gate that is actually open. It used to say every
    // gate "needs authoritative verification", which sends a run missing a
    // scene to read Strada.Core source instead.
    expect(plan.gate).not.toContain("authoritative verification");
  });

  it("refuses a completion that walks past deliverables the task named", () => {
    const plan = planVerifierPipeline({
      prompt: [
        "Continue building the greenhouse.",
        "- Pollen bursts: 0 files. Build them as the brief describes.",
        "- Wilt condition: 0 files. A greenhouse where nothing can wilt is not the brief.",
        "- A PlayMode test that grows a seedling to harvest, and one that lets it wilt.",
      ].join("\n"),
      draft: "Done. The wilt condition is implemented and verified.",
      state: createState(),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(),
        touchedFiles: new Set(["Assets/Game/Rules/WiltCondition.cs"]),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now() - 100,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-deliverables",
      taskStartedAtMs: Date.now() - 1000,
    });

    expect(plan.initialDecision).toBe("continue");
    expect(plan.gate).toContain("Pollen bursts");
    expect(plan.gate).toContain("PlayMode test");
    expect(plan.gate).not.toContain("Wilt condition");
  });

  it("records an exhausted compile gate as unverified debt, not as a clean build", () => {
    // Audited 2026-09-02: after the ten-ask cap, buildVerificationGate was null
    // and buildBuildVerifierCheck(null) wrote status "clean" / "No outstanding
    // build/typecheck verification debt remains." over files nobody compiled.
    const plan = planVerifierPipeline({
      prompt: "Implement the greenhouse",
      draft: "Implemented the greenhouse.",
      state: createState(),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(["Assets/Game/Trellis.cs", "Assets/Game/Sprinkler.cs"]),
        touchedFiles: new Set(["Assets/Game/Trellis.cs", "Assets/Game/Sprinkler.cs"]),
        hasCompilableChanges: true,
        lastBuildOk: null,
        lastVerificationAt: null,
        buildGateExhausted: true,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-exhausted",
      taskStartedAtMs: Date.now() - 1000,
    });

    const build = plan.checks.find((check) => check.name === "build");
    expect(build?.status).toBe("issues");
    expect(build?.summary).toContain("Trellis.cs");
    expect(build?.summary).toContain("Sprinkler.cs");
    expect(build?.summary).not.toContain("No outstanding");
  });

  it("unpaid verification debt is a gate, not a footnote: a completion claim is asked for a clean pass or a plain failure report, twice, then replanned (#38, 2026-09-10)", () => {
    resetNoWorkEvidenceGates();
    const startedAt = Date.now() - 1000;
    const exhausted = (draft: string) => planVerifierPipeline({
      prompt: "Implement the greenhouse",
      draft,
      state: createState({ stepResults: [{ toolName: "file_write", success: true, summary: "Wrote Trellis.cs", timestamp: Date.now() - 500 }] }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(["Assets/Game/Trellis.cs", "Assets/Game/Sprinkler.cs"]),
        touchedFiles: new Set(["Assets/Game/Trellis.cs", "Assets/Game/Sprinkler.cs"]),
        hasCompilableChanges: true,
        lastBuildOk: null,
        lastVerificationAt: null,
        buildGateExhausted: true,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-debt",
      taskStartedAtMs: startedAt,
    });
    const first = exhausted("Implemented the greenhouse. DONE");
    expect(first.initialDecision).toBe("continue");
    expect(first.gate).toContain("VERIFICATION DEBT UNPAID");
    // With the tools away the gate was null and the unavailable-tools branch
    // read that as "no debt" (Codex 2026-09-11 #2): the debt still gates.
    const toolsAway = planVerifierPipeline({
      prompt: "Implement the greenhouse",
      draft: "Implemented the greenhouse. DONE",
      state: createState({ stepResults: [{ toolName: "file_write", success: true, summary: "Wrote Trellis.cs", timestamp: Date.now() - 500 }] }),
      task: IMPLEMENTATION_TASK,
      verificationState: {
        pendingFiles: new Set(["Assets/Game/Trellis.cs"]), touchedFiles: new Set(["Assets/Game/Trellis.cs"]),
        hasCompilableChanges: true, lastBuildOk: null, lastVerificationAt: null, buildGateExhausted: true,
      },
      buildVerificationGate: null, conformanceGate: null, logEntries: [], chatId: "chat-debt-tools-away", taskStartedAtMs: startedAt,
      buildToolsAvailable: false,
    });
    expect(toolsAway.initialDecision).toBe("continue");
    expect(toolsAway.gate).toContain("VERIFICATION DEBT UNPAID");
    expect(first.gate).toContain("- Assets/Game/Sprinkler.cs");
    expect(exhausted("Implemented the greenhouse. DONE").initialDecision).toBe("continue");
    expect(exhausted("Implemented the greenhouse. DONE").initialDecision).toBe("replan");
    // the honest exit stands, and is not counted as a claim
    const honest = exhausted("I could not verify Trellis.cs and Sprinkler.cs: the compile tool failed every time. Stopping, the task is blocked.");
    expect(honest.initialDecision).toBe("approve");
    expect(honest.summary).toContain("honest terminal failure report");
  });

  /**
   * Audited 2026-09-02: the failure vocabulary included "missing", "requires",
   * "not found", "error" and "failure" — words an ordinary completion report
   * uses about things it FIXED — while "implemented" was not a success word.
   * A report such as "Done. Implemented … and recreated the scarecrow
   * prefab, which had gone missing." was therefore approved as an honest
   * terminal failure report (skipping the deliverables review and, with
   * build tools unavailable, downgrading the build gate), and
   * campaign-manager recorded the same sprint as failed.
   */
  describe("isTerminalFailureReport reads the run's own outcome, not its vocabulary", () => {
    it.each([
      "Done. Implemented WeatherService, TrellisView and the greenhouse loader, and recreated the scarecrow prefab, which had gone missing.",
      "All three systems are implemented and the PlayMode tests pass. I removed a stale reference that caused a compile error.",
      "Wired the pause menu. Nothing is missing now.",
      "The build requires the Input System package, which the project already lists. Shipped the greenhouse loader.",
    ])("does not read a completion draft as a failure report: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(false);
    });

    it.each([
      "The asset is missing and the task is blocked until the user restores it.",
      "Unable to run PlayMode: the Unity bridge is down and cannot be restored from here.",
      "The headless compile timed out three times; manual intervention is needed.",
    ])("still recognises an honest blocker: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(true);
    });

    // AUT-10: "can't/cannot/unable/failed" about the GAME is not a report about
    // the RUN. These drafts report work done and name no run-level failure.
    it.each([
      "Done — added double jump to PlayerController. Enemies can't pass through walls now.",
      "Wrote the SaveService; a corrupted save file is detected and players are unable to load it.",
      "Created the lock system: a locked door cannot be opened without the key.",
      "Wired the retry so a request that failed is sent again.",
    ])("does not read incidental failure words in a work report as a failure: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(false);
    });

    it.each([
      "I wrote PlayerController.cs but I could not compile it: the Unity bridge is down.",
      "Added the greenhouse loader, but the run is blocked by a missing package.",
      "Created the scene; the PlayMode run timed out twice.",
    ])("still reads a run-level failure in a work report as a failure: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(true);
    });

    // The failure phrase itself holds a success or continuation word.
    it.each([
      "I was unable to complete the task.",
      "The crash could not be fixed.",
      "I could not analyze the file.",
      "We couldn't fully resolve the import errors.",
      "I was not able to analyze the file; the run is blocked.",
      "I was unable to finish the fix; the tests never completed.",
      "I was not able to complete the migration.",
      "Added logging, but I was not able to fix the crash.",
      "We were unable to run the suite, so the task is not complete.",
      "Failed to complete the build.",
      "I added logging, but the crash still could not be fixed.",
      "I wasn't able to wire the HUD.",
      "I wasn\u2019t able to wire the HUD.",
      "I haven't been able to wire the HUD.",
      "I'm still not able to get the HUD on screen.",
      "**Status**\n\nUnable to complete the HUD wiring.",
      "**Status:** unable to complete the HUD wiring.",
      "## Result\n\nUnable to complete the migration.",
      "- Unable to complete the migration.",
      "The task was not completed.",
      "The task wasn't finished.",
      "The bug is not fixed.",
      "The crash still hasn't been resolved.",
    ])("reads a negated success word as the run's failure: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(true);
    });

    it.each([
      "The player couldn't complete level 3 — fixed.",
      "Fixed: the level could not be completed because the exit trigger was missing.",
      "The task could not be completed earlier; it is implemented now.",
      "Created the gate: the level cannot be completed without the key.",
      "No, the level cannot be completed without the key.",
      "Players are unable to complete the tutorial without sound, so I added captions.",
      "Players were not able to pass the second gate, which is now fixed.",
      "Added the hint: the quest is not completed until the lamp is lit.",
      "Fixed the tracker, which never completed a quest that failed to start.",
      "Added captions. Players are\nunable to complete the tutorial without them.",
      "Players weren't able to pass the second gate, which is now fixed.",
      "Added the check: the task is not completed until the player returns.",
      "Fixed it: the bug was not fixed by the earlier patch.",
    ])("does not read a negation about the game as the run's failure: %s", (draft) => {
      expect(isTerminalFailureReport(draft)).toBe(false);
    });

    it("does not approve a completion draft as an honest failure report", () => {
      const plan = planVerifierPipeline({
        prompt: "Implement WeatherService, TrellisView, the greenhouse loader and Pollinators",
        draft: "Done. Implemented WeatherService, TrellisView and the greenhouse loader, and recreated the scarecrow prefab, which had gone missing.",
        state: createState(),
        task: IMPLEMENTATION_TASK,
        verificationState: {
          pendingFiles: new Set(),
          touchedFiles: new Set(["Assets/Scripts/WeatherService.cs"]),
          hasCompilableChanges: false,
          lastBuildOk: true,
          lastVerificationAt: Date.now() - 500,
        },
        buildVerificationGate: null,
        conformanceGate: null,
        logEntries: [],
        chatId: "chat-vocab",
        taskStartedAtMs: Date.now() - 1000,
      });

      expect(plan.evidence.hasTerminalFailureReport).toBe(false);
      expect(plan.summary).not.toContain("honest terminal failure report");
    });
  });
});

describe("work evidence (audited 2026-09-10: one read call and no change was approved by the whole pipeline)", () => {
  const base = (overrides: Record<string, unknown>) => ({
    prompt: "Implement the greenhouse's IPlaythroughDriver adapter and register it",
    draft: "Implemented and registered the adapter.\nDONE",
    state: createState({
      stepResults: [{ toolName: "file_read", success: true, summary: "Read IrrigationModuleConfig.cs", timestamp: Date.now() - 500 }],
    }),
    task: IMPLEMENTATION_TASK,
    verificationState: { pendingFiles: new Set(), touchedFiles: new Set(), hasCompilableChanges: false, lastBuildOk: null, lastVerificationAt: null },
    buildVerificationGate: null,
    conformanceGate: null,
    logEntries: [],
    chatId: "chat-evidence",
    taskStartedAtMs: Date.now() - 1000,
    ...overrides,
  });

  it("a code-generation task that changed nothing and verified nothing is continued, not approved — and replanned on the third claim", () => {
    resetNoWorkEvidenceGates();
    const startedAt = Date.now() - 1000;
    const plan = planVerifierPipeline(base({ taskStartedAtMs: startedAt }));
    expect(plan.initialDecision).toBe("continue");
    expect(plan.gate).toContain("NO WORK EVIDENCE");
    expect(plan.gate).toContain("1 tool call(s), 1 of them reads");
    expect(planVerifierPipeline(base({ taskStartedAtMs: startedAt })).initialDecision).toBe("continue");
    const third = planVerifierPipeline(base({ taskStartedAtMs: startedAt }));
    expect(third.initialDecision).toBe("replan");
    expect(third.summary).toContain("3 times with no change made");
  });

  it("a plain failure report is still honoured when the trace holds the attempt it names", () => {
    resetNoWorkEvidenceGates();
    const plan = planVerifierPipeline(base({
      draft: "I could not implement it: the module's asmdef cannot be edited headlessly, the file_edit failed. Stopping.",
      state: createState({ stepResults: [
        { toolName: "file_read", success: true, summary: "Read the asmdef", timestamp: Date.now() - 600 },
        { toolName: "file_edit", success: false, summary: "EACCES: the asmdef is locked", timestamp: Date.now() - 500 },
      ] }),
    }));
    expect(plan.initialDecision).toBe("approve");
    expect(plan.gate ?? "").not.toContain("NO WORK EVIDENCE");
    expect(plan.gate ?? "").not.toContain("FAILURE WITHOUT AN ATTEMPT");
  });

  it("a failure report with no attempt behind it — one read, no change, no failed call — is asked to try once, then stands (#38, 2026-09-10)", () => {
    resetNoWorkEvidenceGates();
    const startedAt = Date.now() - 1000;
    const claim = () => planVerifierPipeline(base({
      taskStartedAtMs: startedAt,
      draft: "I could not implement it: the file_edit failed. Stopping.",
    }));
    const first = claim();
    expect(first.initialDecision).toBe("continue");
    expect(first.gate).toContain("FAILURE WITHOUT AN ATTEMPT");
    expect(first.gate).toContain("1 tool call(s)");
    const second = claim();
    expect(second.initialDecision).toBe("approve");
    expect(second.summary).toContain("honest terminal failure report");
  });

  it("an analysis task may end without a change", () => {
    const plan = planVerifierPipeline(base({ task: { type: "analysis", complexity: "simple", criticality: "low" }, prompt: "Count the unused materials and report", draft: "Counted the unused materials and listed each one." }));
    expect(plan.gate ?? "").not.toContain("NO WORK EVIDENCE");
  });

  it("one mutation is evidence", () => {
    const plan = planVerifierPipeline(base({
      state: createState({ stepResults: [{ toolName: "file_write", success: true, summary: "Wrote GreenhousePlaythroughAdapter.cs", timestamp: Date.now() - 500 }] }),
      verificationState: { pendingFiles: new Set(), touchedFiles: new Set(["Assets/GreenhousePlaythroughAdapter.cs"]), hasCompilableChanges: false, lastBuildOk: null, lastVerificationAt: null },
    }));
    expect(plan.gate ?? "").not.toContain("NO WORK EVIDENCE");
  });
});

/**
 * Codex round AE#1, reproduced: prompt "Implement scoring and win
 * conditions." (classified code-generation/simple/medium), ZERO tool steps,
 * draft "Implemented successfully." The pipeline returned approve — the
 * work-evidence check sat below the "no review required" return, so nothing
 * ever asked whether anything had been done.
 */
describe("a completion claim needs work behind it, at every door (Codex 2026-09-12 AE#1)", () => {
  // ONE run key for both asks: the zero-attempt gate is keyed by chat and
  // task start, and a `Date.now()` per call made each ask look like the first
  // (green locally, red in CI where the two calls straddle a millisecond).
  const taskStartedAtMs = 1_700_000_000_000;
  const noStepsPlan = (draft: string) =>
    planVerifierPipeline({
      prompt: "Implement scoring and win conditions.",
      draft,
      state: createState(),
      task: { type: "code-generation", complexity: "simple", criticality: "medium" },
      verificationState: {
        pendingFiles: new Set<string>(),
        touchedFiles: new Set<string>(),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-ae1",
      taskStartedAtMs,
    });

  it("refuses a completion with no step of any kind", () => {
    // Three shapes of the same claim: a verb from the list, a bare token, and
    // a sentence saying the feature works (Codex 2026-09-13 AF#5 — the last
    // two were approved).
    // (The gate asks twice per run key, then demands a replan — so each draft
    // is asked under its own chat id.)
    for (const [i, draft] of ["Implemented successfully.", "Done.", "Scoring works now."].entries()) {
      const plan = planVerifierPipeline({
        prompt: "Implement scoring and win conditions.",
        draft,
        state: createState(),
        task: { type: "code-generation", complexity: "simple", criticality: "medium" },
        verificationState: {
          pendingFiles: new Set<string>(),
          touchedFiles: new Set<string>(),
          hasCompilableChanges: false,
          lastBuildOk: null,
          lastVerificationAt: null,
        },
        buildVerificationGate: null,
        conformanceGate: null,
        logEntries: [],
        chatId: `chat-ae1-${i}`,
        taskStartedAtMs,
      });
      expect(plan.initialDecision, draft).toBe("continue");
      expect(plan.gate ?? "", draft).toContain("[VERIFIER PIPELINE]");
      expect(plan.summary, draft).toContain("no change made and no verification run");
    }
  });

  it("does not hold back the answer to a question that asked for no change", () => {
    // The classifier defaults to "code-generation" for anything it cannot
    // place, so this door asks whether the draft CLAIMS work: an answer to a
    // question claims none, and it must reach the user.
    const plan = planVerifierPipeline({
      prompt: "Read the PlayerController file and tell me what it extends",
      draft: "It extends MonoBehaviour.",
      state: createState(),
      task: { type: "code-generation", complexity: "simple", criticality: "medium" },
      verificationState: {
        pendingFiles: new Set<string>(),
        touchedFiles: new Set<string>(),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-ae1-question",
      taskStartedAtMs: Date.now() - 1000,
    });
    expect(plan.initialDecision).toBe("approve");
    // …and a factual answer in the past tense is an ANSWER, not a claim that
    // this run did it (AF#5).
    const factual = planVerifierPipeline({
      prompt: "When was PlayerController created?",
      draft: "It was created in 2020.",
      state: createState(),
      task: { type: "code-generation", complexity: "simple", criticality: "medium" },
      verificationState: {
        pendingFiles: new Set<string>(),
        touchedFiles: new Set<string>(),
        hasCompilableChanges: false,
        lastBuildOk: null,
        lastVerificationAt: null,
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-ae1-factual",
      taskStartedAtMs,
    });
    expect(factual.initialDecision).toBe("approve");
  });

  it("still honours an honest terminal failure report", () => {
    // Saying plainly that it could not be done is not the same as claiming it
    // was: that report is asked once for an attempt and then STANDS, exactly
    // as before — the no-work gate does not take it over.
    const draft =
      "BLOCKED: I could not do this. The project has no scoring system to extend and the tool that would create one was not offered in this run.";
    const first = noStepsPlan(draft);
    expect(first.initialDecision).toBe("continue");
    expect(first.summary).toContain("no attempt");
    const second = noStepsPlan(draft);
    expect(second.initialDecision).toBe("approve");
    expect(second.summary).toContain("honest terminal failure report");
  });
});

/**
 * Codex round AE#7, reproduced: three identical compile failures, then a
 * corrective write, then a successful compile. The streak was counted over
 * FAILURES ONLY — successes were filtered out first — so the finished repair
 * was answered with "Same error repeated 3 times, current approach is not
 * working" and sent back for a replan.
 */
describe("a repair ends the streak (Codex 2026-09-12 AE#7)", () => {
  const failure = (n: number) => ({
    toolName: "unity_compile_status",
    success: false,
    summary: "error CS0101: the namespace already contains a definition",
    timestamp: 1_000 + n,
  });

  const planFor = (stepResults: Array<Record<string, unknown>>) =>
    planVerifierPipeline({
      prompt: "Fix the duplicate definition",
      draft: "Fixed the duplicate definition and the project compiles.\nDONE",
      state: createState({ stepResults: stepResults as never }),
      task: DEBUG_TASK,
      verificationState: {
        pendingFiles: new Set<string>(),
        touchedFiles: new Set(["Assets/Rules.cs"]),
        hasCompilableChanges: false,
        lastBuildOk: true,
        lastVerificationAt: Date.now(),
      },
      buildVerificationGate: null,
      conformanceGate: null,
      logEntries: [],
      chatId: "chat-ae7",
      taskStartedAtMs: Date.now() - 1000,
    });

  it("does not demand a replan after the error was repaired and the repair verified", () => {
    const plan = planFor([
      failure(1), failure(2), failure(3),
      { toolName: "file_write", success: true, summary: "wrote Assets/Rules.cs", timestamp: 2_000 },
      { toolName: "unity_compile_status", success: true, summary: "compile succeeded, 0 errors", timestamp: 2_100 },
    ]);
    expect(plan.initialDecision).not.toBe("replan");
    expect(plan.checks.find((c) => c.name === "same-error-repeat")).toBeUndefined();
  });

  it("still demands one while the SAME error is all that has happened", () => {
    const plan = planFor([failure(1), failure(2), failure(3)]);
    expect(plan.initialDecision).toBe("replan");
    expect(plan.gate ?? "").toContain("REPEATED ERROR DETECTED");
    // …and a successful READ between two of them repairs nothing.
    const withRead = planFor([
      failure(1),
      { toolName: "file_read", success: true, summary: "read Assets/Rules.cs", timestamp: 1_500 },
      failure(2), failure(3),
    ]);
    expect(withRead.initialDecision).toBe("replan");
  });
});

/**
 * The GDD's numbers, read back and answered — or named as unanswerable.
 * Until 2026-09-10 "45 fps" and "loads in under 3 seconds" in a GDD were
 * repeated to the planner and never measured by any gate.
 */
import { describe, expect, it } from "vitest";
import { gddPlatform } from "./gdd-platform.js";
import { assessNumericClaims, claimsRefusal, describeClaims, documentRequiresAnOutcome, extractActionBudget, extractNumericClaims, extractSessionAllowanceSeconds, finishedSessionIndices, MAX_SESSION_ALLOWANCE_SECONDS } from "./gdd-claims.js";
import { PLAY_RUN_BUDGET_MS, sessionsThatFitOneRun } from "./producer-evidence.js";
import type { PlaythroughEvidence } from "./types.js";

const GDD = `# Orchard Seasons
Hold 63 fps while the trees sway. The game must load in under 3 seconds from a cold start.
There are 12 levels in the first world. Each level lasts 30-90 seconds.
Frame rate is 63 FPS (again). The menu appears within 500 ms of launch.`;

function evidence(over: Partial<PlaythroughEvidence> = {}): PlaythroughEvidence {
  return {
    found: true, ok: true, outcome: "Won", session: 1, actions: 20,
    perf: { medium: "editor-playmode-batch", bootSeconds: 2.4, playSeconds: 41.2, playFrames: 1030, avgFps: 25, worstFrameMs: 180 },
    ...over,
    // WHAT A CURRENT PRODUCER EMITS. Every session record carries whether the
    // run could identify the content it played (Codex 2026-09-12 X, Z#5), so
    // the fixtures carry it too; a test that is about identity says otherwise
    // for the session it means.
    ...(over.sessions ? { sessions: over.sessions.map((s) => ({ identityVerified: true, ...s })) } : {}),
  };
}

describe("extractNumericClaims", () => {
  it("reads frame rate, boot budget (both word orders and ms), level count and session length, de-duplicated", () => {
    const { claims, truncated } = extractNumericClaims(GDD);
    expect(truncated).toBe(0);
    expect(claims.map((c) => [c.kind, c.comparator, c.value])).toEqual([
      ["fps", "min", 63],
      ["boot_seconds", "max", 3],
      ["level_count", "eq", 12],
      // A range has a floor as well as a ceiling (Codex 2026-09-11 B#19), and
      // the list is in DOCUMENT order, so the 500 ms boot budget comes last.
      ["session_seconds", "max", 90],
      ["session_seconds", "min", 30],
      ["boot_seconds", "max", 0.5],
    ]);
    expect(claims[1]!.text).toContain("load in under 3 seconds");

    // "2 worlds with 12 levels each" is ONE claim of 24, not 2 and 12.
    const multiplied = extractNumericClaims("The game ships 2 worlds with 12 levels each.").claims;
    expect(multiplied.map((c) => [c.kind, c.value])).toEqual([["level_count", 24]]);
  });

  it("finds nothing in prose without numbers, and ignores years and version numbers", () => {
    expect(extractNumericClaims("A calm puzzle game released in 2026, version 1.4, with 1080p art.").claims).toEqual([]);
  });
});

describe("assessNumericClaims", () => {
  const { claims } = extractNumericClaims(GDD);

  it("answers each claim from the play-through timing; the batch editor's loop rate is disclosed, never a verdict on fps", () => {
    const a = assessNumericClaims(claims, evidence());
    expect(a.map((x) => [x.claim.kind, x.claim.value, x.status, x.blocking])).toEqual([
      ["fps", 63, "unmeasured", false],
      // "under 3 seconds from a COLD START", measured by the editor's scene
      // load: within the figure, but not a measurement of a cold start
      // (Codex 2026-09-13 AI#12).
      ["boot_seconds", 3, "unmeasured", false],
      ["level_count", 12, "unmeasured", false],
      ["session_seconds", 90, "met", true],
      // The floor is disclosed, never blocking: a driven play-through is
      // faster than a person's.
      ["session_seconds", 30, "met", false],
      ["boot_seconds", 0.5, "not_met", true],
    ]);
    expect(a[0]!.note).toContain("no evidence about the player's frame rate");
    expect(a[0]!.measured).toBe(25);
    expect(claimsRefusal(a)).toMatch(/^THE GDD'S OWN NUMBERS ARE NOT MET: boot time ≤ 0\.5 s measured 2\.4 s/);
    expect(claimsRefusal(a)).not.toContain("frame rate");
  });

  it("nothing measured → every claim is listed as NOT MEASURED with the reason, and nothing blocks", () => {
    const a = assessNumericClaims(claims, undefined);
    expect(a.every((x) => x.status === "unmeasured" && !x.blocking)).toBe(true);
    expect(claimsRefusal(a)).toBeUndefined();
    const lines = describeClaims(a);
    expect(lines[0]).toMatch(/^GDD frame rate ≥ 63 fps: NOT MEASURED — no play-through of this build was observed/);
    expect(lines[3]).toContain("no play-through of this build was observed");
    expect(lines).toHaveLength(6); // the range's floor is a claim of its own (B#19)
  });

  it("a player built for the WRONG platform does not answer a handheld frame-rate claim (Codex 2026-09-11 B#11)", () => {
    const { claims: phoneClaims } = extractNumericClaims("Hold 47 fps on a handheld.");
    const player: PlaythroughEvidence = {
      found: true, ok: true, outcome: "Won", session: 1, actions: 20,
      perf: { medium: "player", bootSeconds: 1, playSeconds: 10, playFrames: 600, avgFps: 60, worstFrameMs: 40 },
    };
    const platform = gddPlatform("Hold 47 fps on a handheld.");
    const desktop = assessNumericClaims(phoneClaims, evidence(), player, { platform, builtTarget: "StandaloneOSX" });
    expect(desktop[0]).toMatchObject({ status: "unmeasured", blocking: false, measured: 60 });
    // The note names the requirement's OWN platform now, because a document
    // can hold several (Codex 2026-09-12 AA#4).
    expect(desktop[0]!.note).toContain("this requirement is for a handheld");
    const onDevice = assessNumericClaims(phoneClaims, evidence(), player, { platform, builtTarget: "Android" });
    expect(onDevice[0]).toMatchObject({ status: "met", blocking: true });
  });

  it("the built player answers the frame-rate claim: measured, and blocking (2026-09-10)", () => {
    const player = (avgFps: number): PlaythroughEvidence =>
      evidence({ perf: { medium: "player", bootSeconds: 1.1, playSeconds: 10, playFrames: Math.round(avgFps * 10), avgFps, worstFrameMs: 40 } });
    const slow = assessNumericClaims(claims, evidence(), player(42));
    expect(slow[0]).toMatchObject({ status: "not_met", measured: 42, blocking: true });
    expect(slow[0]!.note).toContain("42.0 fps average over 420 frames in the built player (real rendering), worst frame 40 ms");
    expect(claimsRefusal(slow)).toContain("frame rate ≥ 63 fps measured 42 fps");
    const fast = assessNumericClaims(claims, evidence(), player(66));
    expect(fast[0]).toMatchObject({ status: "met", measured: 66, blocking: true });
    // A player verdict without timing falls back to the editor's disclosure.
    const silent = assessNumericClaims(claims, evidence(), evidence({ perf: undefined }));
    expect(silent[0]).toMatchObject({ status: "unmeasured", blocking: false });
  });

  it("level count: unmeasured without a session catalog, measured against it with one, and the played sessions are named", () => {
    const noCatalog = assessNumericClaims(claims, evidence());
    expect(noCatalog.find((x) => x.claim.kind === "level_count")).toMatchObject({
      status: "unmeasured", blocking: false, note: "the game registers no Strada.Core.Play.ISessionCatalog, so its sessions cannot be counted",
    });
    const three = assessNumericClaims(claims, evidence({ sessionCount: 3, sessions: [{ index: 1, outcome: "Won", actions: 10, seconds: 5 }, { index: 2, outcome: "None", actions: 60, seconds: 45 }] }));
    expect(three.find((x) => x.claim.kind === "level_count")).toMatchObject({
      status: "not_met", blocking: true, measured: 3, note: "the game's session catalog reports 3; 1 of 2 played session(s) reached an outcome",
    });
    expect(claimsRefusal(three)).toContain("level count = 12 measured 3");
    // A catalog of 12 is a claim; 12 sessions played to an outcome is the measurement (Codex 2026-09-11 B#10).
    const catalogOnly = assessNumericClaims(claims, evidence({ sessionCount: 12 }));
    expect(catalogOnly.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met", blocking: true, measured: 12 });
    // Indices are catalog entries and each session did something. ONE-BASED:
    // Strada.Core states "the first session is 1" and the driver generates
    // 1…min(catalog, cap). Counting 0…catalog-1 rejected the last valid
    // session of every game (Codex 2026-09-12 R#3).
    const allPlayed = assessNumericClaims(claims, evidence({ sessionCount: 12, sessions: Array.from({ length: 12 }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 10, seconds: 5 })) }));
    expect(allPlayed.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met", measured: 12 });
    expect(allPlayed.find((x) => x.claim.kind === "level_count")!.note).toContain("12 of 12 played session(s) reached an outcome");
    // An impossible index, or a session that took no action, is not a level
    // played (Codex 2026-09-11 D#21).
    const bogus = assessNumericClaims(claims, evidence({
      sessionCount: 12,
      // Real actions, impossible indices: only the catalog check rejects these.
      sessions: Array.from({ length: 12 }, (_, i) => ({ index: 100 + i, outcome: "Won", actions: 8, seconds: 3 })),
    }));
    expect(bogus.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    // …and a session that took no action is not a level played either.
    const idle = assessNumericClaims(claims, evidence({
      sessionCount: 12,
      sessions: Array.from({ length: 12 }, (_, i) => ({ index: i, outcome: "Won", actions: 0, seconds: 1 })),
    }));
    expect(idle.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    // A record that omits its index is not "level 0", and half an action is
    // not an action (Codex 2026-09-11 E#7).
    const noIndex = assessNumericClaims(claims, evidence({
      sessionCount: 12,
      sessions: Array.from({ length: 12 }, () => ({ outcome: "Won", actions: 8, seconds: 3 })),
    }));
    expect(noIndex.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    for (const actions of [0.5, 1.5, 7.25]) {
      const fractional = assessNumericClaims(claims, evidence({
        sessionCount: 12,
        sessions: Array.from({ length: 12 }, (_, i) => ({ index: i, outcome: "Won", actions, seconds: 3 })),
      }));
      expect(fractional.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    }
    // Negative actions are not actions either.
    const negative = assessNumericClaims(claims, evidence({
      sessionCount: 12,
      sessions: Array.from({ length: 12 }, (_, i) => ({ index: i, outcome: "Won", actions: -3, seconds: 3 })),
    }));
    expect(negative.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
  });

  it("the LAST session of a catalog counts, and a one-level game can be proven (Codex 2026-09-12 R#3)", () => {
    // Brain counted 0…catalog-1 while Strada.Core's contract is "the first
    // session is 1" and the driver plays 1…min(catalog, cap). Every correctly
    // played run therefore lost its last session, and a one-level game could
    // never be proven at all.
    // The LAST session is the one the old bound rejected: a two-level game
    // proven by sessions 1 and 2 used to count only session 1.
    const two = extractNumericClaims("The game ships 2 levels.").claims;
    const played = assessNumericClaims(two, evidence({
      sessionCount: 2,
      sessions: [1, 2].map((index) => ({ index, outcome: "Won", actions: 7, seconds: 4 })),
    }));
    expect(played.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met" });

    const three = extractNumericClaims("The game ships 3 levels.").claims;
    const all = assessNumericClaims(three, evidence({
      sessionCount: 3,
      sessions: [1, 2, 3].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    expect(all.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met" });

    // …and an index the catalog does not have is still not a level played.
    const outside = assessNumericClaims(three, evidence({
      sessionCount: 3,
      sessions: [0, 4, 9].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    expect(outside.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
  });

  it("distinct sessions, distributive wording, and a mandatory floor (Codex 2026-09-11 C#21-24)", () => {
    const three = extractNumericClaims("The game ships 3 levels.").claims;
    // Three records of the SAME level are one level played three times.
    const repeated = assessNumericClaims(three, evidence({
      sessionCount: 3,
      sessions: [1, 1, 1].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    expect(repeated.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    const distinct = assessNumericClaims(three, evidence({
      sessionCount: 3,
      sessions: [1, 2, 3].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    expect(distinct.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met" });

    // "in total" is not distributive: 12 levels, not 24.
    expect(extractNumericClaims("The game ships 2 worlds with 12 levels in total.").claims.map((c) => c.value)).toEqual([12]);
    expect(extractNumericClaims("The game ships 2 worlds with 12 levels each.").claims.map((c) => c.value)).toEqual([24]);

    // A 13-level game with ONE session played is still blocked: the waiver is
    // for the shortfall one run cannot reach (Codex 2026-09-11 C#21).
    const thirteen = extractNumericClaims("The game ships 13 levels.").claims;
    const onlyOne = assessNumericClaims(thirteen, evidence({
      sessionCount: 13,
      sessions: [{ index: 1, outcome: "Won", actions: 5, seconds: 3 }],
    }));
    expect(onlyOne.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met", blocking: true });
    const twelvePlayed = assessNumericClaims(thirteen, evidence({
      sessionCount: 13,
      sessions: Array.from({ length: 12 }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    // …and twelve of thirteen is STILL a missing proof: the gate walks the
    // catalogue itself, so what one run could not reach no longer waives the
    // claim (plan 1.10).
    expect(twelvePlayed.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met", blocking: true });

    // "each with 12 levels" is distributive however it is phrased (D#22).
    expect(extractNumericClaims("The game ships 2 worlds, each with 12 levels.").claims.map((c) => c.value)).toEqual([24]);
    expect(extractNumericClaims("The game ships 2 worlds with 12 levels in total.").claims.map((c) => c.value)).toEqual([12]);

    // A DENIED timer is not a mandatory floor (D#23)…
    const denied = extractNumericClaims("A typical round lasts 30-60 seconds, with no mandatory timer.").claims;
    const deniedFloor = assessNumericClaims(denied, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 5, playFrames: 150, avgFps: 30 } }))
      .find((x) => x.claim.comparator === "min");
    expect(deniedFloor).toMatchObject({ blocking: false });

    // …and a later mandatory sentence is not hidden by an earlier soft one (D#24).
    const both = extractNumericClaims("A typical round lasts 30-60 seconds.\nEvery match has an unskippable timer of 30-60 seconds.").claims;
    const bothFloor = assessNumericClaims(both, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 5, playFrames: 150, avgFps: 30 } }))
      .find((x) => x.claim.comparator === "min");
    expect(bothFloor).toMatchObject({ status: "not_met", blocking: true });

    // A mandatory minimum is wall-clock, not player skill: it blocks.
    const mandatory = extractNumericClaims("Each round runs an unskippable timer of 30-60 seconds.").claims;
    const floor = assessNumericClaims(mandatory, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 1, playFrames: 30, avgFps: 30 } }))
      .find((x) => x.claim.comparator === "min");
    expect(floor).toMatchObject({ status: "not_met", blocking: true });
  });

  it("a session that never ended has no length; a blown session budget blocks", () => {
    const unfinished = assessNumericClaims(claims, evidence({ ok: false, outcome: "None" }));
    expect(unfinished.find((x) => x.claim.kind === "session_seconds")).toMatchObject({ status: "unmeasured", blocking: false });
    const slow = assessNumericClaims(claims, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 120, playFrames: 3000, avgFps: 25 } }));
    expect(slow.find((x) => x.claim.kind === "session_seconds")).toMatchObject({ status: "not_met", blocking: true, measured: 120 });
    expect(claimsRefusal(slow)).toContain("session length ≤ 90 s measured 120 s");
  });

  it("describeClaims names MET with the measurement and the medium", () => {
    const lines = describeClaims(assessNumericClaims(claims, evidence()));
    // This document asks for a cold start, so the editor's number is
    // disclosed rather than accepted (AI#12); a plain clause reads MET.
    expect(lines[1]).toContain("GDD boot time ≤ 3 s: NOT MEASURED — 2.4 s from scene load to the bootstrapper's services");
    const plain = extractNumericClaims("# G\nThe game boots in under 3 seconds.").claims;
    expect(describeClaims(assessNumericClaims(plain, evidence()))[0])
      .toBe("GDD boot time ≤ 3 s: MET — scene load → services in 2.4 s (editor play mode, batch)");
    expect(describeClaims([])).toEqual(["GDD numbers: none found (no frame-rate, load-time, level-count or session-length figure in the text)"]);
    expect(describeClaims(assessNumericClaims(claims, evidence()), 2).at(-1)).toBe("GDD numbers: 2 further claim(s) not listed");
  });
});

describe("independent level counts cannot contradict each other (Codex 2026-09-11 F#2)", () => {
  it("keeps the largest, because they are all measured against one catalog", () => {
    const { claims } = extractNumericClaims("Campaign contains 12 levels. The optional tutorial contains 3 puzzles.");
    const levels = claims.filter((c) => c.kind === "level_count");
    expect(levels).toHaveLength(1);
    expect(levels[0]!.value).toBe(12);
    // …whichever order the document names them in.
    const reversed = extractNumericClaims("The tutorial contains 3 puzzles. The campaign contains 12 levels.");
    const levelsReversed = reversed.claims.filter((c) => c.kind === "level_count");
    expect(levelsReversed).toHaveLength(1);
    expect(levelsReversed[0]!.value).toBe(12);
    // A single count is untouched.
    const one = extractNumericClaims("The game ships 7 levels.");
    expect(one.claims.filter((c) => c.kind === "level_count").map((c) => c.value)).toEqual([7]);
  });
});

describe("distinct finished sessions (Codex 2026-09-12 R#4)", () => {
  it("counts a session once, only inside the catalog, and only when it did something", () => {
    // Every session carries the identity a current producer records (X, Z#5).
    const played = (over: Record<string, unknown>) => ({ identityVerified: true, ...over });
    expect(finishedSessionIndices({
      sessionCount: 4,
      sessions: [
        played({ index: 1, outcome: "Won", actions: 5 }),
        played({ index: 1, outcome: "Won", actions: 9 }),   // the same level again
        played({ index: 4, outcome: "Lost", actions: 3 }),  // the LAST catalog entry counts
        played({ index: 5, outcome: "Won", actions: 3 }),   // outside the catalog
        played({ index: 2, outcome: "None", actions: 7 }),  // never reached an outcome
        played({ index: 3, outcome: "Won", actions: 0 }),   // did nothing
      ],
    })).toEqual([1, 4]);
    expect(finishedSessionIndices(undefined)).toEqual([]);
  });
});

describe("a shortfall is not a pass, and an outcome must be stated (Codex 2026-09-12 S#11)", () => {
  const twentyFour = extractNumericClaims("The game ships 24 levels.").claims;

  it("twelve of twenty-four levels is NOT met, though one run cannot be blamed for it", () => {
    const half = assessNumericClaims(twentyFour, evidence({
      sessionCount: 24,
      sessions: Array.from({ length: 12 }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    const level = half.find((x) => x.claim.kind === "level_count")!;
    // The status used to read "met" with twelve levels never played.
    expect(level.status).toBe("not_met");
    expect(level.note).toContain("12 of 24 levels are NOT yet played");
    // …and it IS held against the delivery: the gate asks for the next
    // batches itself, so twelve unplayed levels are a missing proof (plan 1.10).
    expect(level.blocking).toBe(true);
  });

  it("every level played to an outcome IS met", () => {
    const all = assessNumericClaims(twentyFour, evidence({
      sessionCount: 24,
      sessions: Array.from({ length: 24 }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 5, seconds: 3 })),
    }));
    expect(all.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met" });
  });

  it("a record with no outcome at all is not a level played", () => {
    expect(finishedSessionIndices({
      sessionCount: 3,
      sessions: [
        { index: 1, outcome: "", actions: 5 },
        { index: 2, actions: 5 },
        { index: 3, outcome: "Won", actions: 5, reachedOutcome: false },
      ],
    })).toEqual([]);
  });
});

describe("a per-session requirement is measured per session (Codex 2026-09-12 T#7)", () => {
  it("three 40-second levels satisfy \"each level lasts 30-60 seconds\"", () => {
    // perf.playSeconds is the WHOLE RUN's play time, so three 40-second levels
    // measured 120 s against a 60 s ceiling and failed a game that met the
    // requirement exactly.
    const claims = extractNumericClaims("The game ships 3 levels. Each level lasts 30-60 seconds with a mandatory timer.").claims;
    const three = assessNumericClaims(claims, evidence({
      sessionCount: 3,
      sessions: [1, 2, 3].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 40 })),
      perf: { medium: "playmode", bootSeconds: 1, playSeconds: 120, playFrames: 600, avgFps: 60, worstFrameMs: 20 },
    }));
    const length = three.find((x) => x.claim.kind === "session_seconds")!;
    expect(length.status).toBe("met");
    expect(length.note).toContain("3 session(s) reached an outcome");

    // …and a level that really does run long is still not met.
    const long = assessNumericClaims(claims, evidence({
      sessionCount: 3,
      sessions: [
        { index: 1, outcome: "Won", actions: 5, seconds: 40 },
        { index: 2, outcome: "Won", actions: 5, seconds: 95 },
        { index: 3, outcome: "Won", actions: 5, seconds: 40 },
      ],
      perf: { medium: "playmode", bootSeconds: 1, playSeconds: 175, playFrames: 600, avgFps: 60, worstFrameMs: 20 },
    }));
    expect(long.find((x) => x.claim.kind === "session_seconds")!.status).toBe("not_met");
  });
});

/**
 * The document's own numbers, read the way it wrote them. Found by Codex
 * 2026-09-12 (U#F3): a "start-up ≤ N s" stated no timing requirement at all,
 * "ship at least 20 levels" meant exactly twenty, and a four-digit count with
 * a separator meant nothing.
 */
describe("comparators, separators and subjects (Codex 2026-09-12 U#F3)", () => {
  const kinds = (text: string): Array<[string, string, number]> =>
    extractNumericClaims(text).claims.map((c) => [c.kind, c.comparator, c.value]);

  it("reads a symbol comparator — the word boundary before ≤ could never match", () => {
    expect(kinds("Time to interactive ≤ 39 s.")).toEqual([["boot_seconds", "max", 39]]);
    expect(kinds("Boot <= 4s.")).toEqual([["boot_seconds", "max", 4]]);
    // …and the worded form still reads as before.
    expect(kinds("The game must load in under 3 seconds.")).toEqual([["boot_seconds", "max", 3]]);
  });

  it("a LEVEL load is not a cold boot: two intervals, not one stricter boot budget", () => {
    expect(kinds("Start-up finishes within 39 s. Each season map then loads within 2.9 s.")).toEqual([
      ["boot_seconds", "max", 39],
      ["level_load_seconds", "max", 2.9],
    ]);
    expect(kinds("Loading a stage takes under 2 seconds.")).toEqual([["level_load_seconds", "max", 2]]);
  });

  it("names the level-load requirement as unmeasured, because no producer records it", () => {
    const claim = extractNumericClaims("Level load ≤ 2.9 s.").claims[0]!;
    const [assessed] = assessNumericClaims([claim], evidence());
    expect(assessed!.status).toBe("unmeasured");
    expect(assessed!.blocking).toBe(false);
    expect(assessed!.note).toContain("level-ready checkpoint");
  });

  it("reads which way a count points, and reads thousands", () => {
    expect(kinds("Ship at least 20 levels.")).toEqual([["level_count", "min", 20]]);
    expect(kinds("Ship 1,250+ levels.")).toEqual([["level_count", "min", 1250]]);
    expect(kinds("1,250 or more levels at release.")).toEqual([["level_count", "min", 1250]]);
    expect(kinds("Up to 20 levels.")).toEqual([["level_count", "max", 20]]);
    expect(kinds("The game ships 12 levels.")).toEqual([["level_count", "eq", 12]]);
    // The largest count is still the game's own (Codex 2026-09-11 F#2).
    expect(kinds("The boxed edition holds 1,080 levels. The tutorial has 4 puzzles.")).toEqual([["level_count", "eq", 1080]]);
  });

  it("a game that ships MORE than its floor is delivered, and one that ships fewer is not", () => {
    const atLeast = extractNumericClaims("Ship at least 20 levels.").claims;
    const sessions = (n: number) =>
      Array.from({ length: n }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 5, seconds: 30 }));
    const more = assessNumericClaims(atLeast, evidence({ sessionCount: 24, sessions: sessions(24) }));
    expect(more[0]!.status).toBe("met");
    const fewer = assessNumericClaims(atLeast, evidence({ sessionCount: 19, sessions: sessions(19) }));
    expect(fewer[0]!.status).toBe("not_met");
    expect(fewer[0]!.blocking).toBe(true);
    // A catalogue that holds enough but was not PLAYED is still not met.
    const unplayed = assessNumericClaims(atLeast, evidence({ sessionCount: 24, sessions: sessions(11) }));
    expect(unplayed[0]!.status).toBe("not_met");
  });

  it("reads the action budget a session is allowed, or nothing", () => {
    expect(extractActionBudget("Up to 60 taps per session; 30 moves per level.")).toBe(60);
    expect(extractActionBudget("A round lasts 90 seconds.")).toBeUndefined();
  });
});

/**
 * Codex round V (2026-09-12) ran the reader again after the U#F3 fix and
 * found two regressions in it plus four rules it had not reached.
 */
describe("the release the delivery is measured against (Codex 2026-09-12 V)", () => {
  it("names the other counts the document states instead of dropping them", () => {
    const doc = "A demo build carries 23 levels; the boxed edition carries 137 levels, and its bonus disc another 47 levels.";
    const read = extractNumericClaims(doc);
    // One count is measured — one catalogue cannot satisfy three at once — and
    // it is the largest, so nothing is quietly shipped short.
    expect(read.claims.filter((c) => c.kind === "level_count").map((c) => c.value)).toEqual([137]);
    expect(read.otherLevelCounts).toEqual([47, 23]);

    const lines = describeClaims(assessNumericClaims(read.claims, evidence()), read.truncated, read.otherLevelCounts);
    const said = lines.find((l) => l.startsWith("GDD level count:"))!;
    expect(said).toContain("measured against 137");
    expect(said).toContain("47, 23");
    // A document with ONE count says nothing about releases.
    const single = extractNumericClaims("The game ships 12 levels.");
    expect(single.otherLevelCounts).toEqual([]);
    expect(describeClaims(assessNumericClaims(single.claims, evidence()), 0, single.otherLevelCounts).some((l) => l.startsWith("GDD level count:"))).toBe(false);
  });
});

describe("clause boundaries and the comparators the rest of the document uses (Codex 2026-09-12 V)", () => {
  const kinds = (text: string): Array<[string, string, number]> =>
    extractNumericClaims(text).claims.map((c) => [c.kind, c.comparator, c.value]);

  it("a timing subject is read INSIDE its clause", () => {
    // My own regression: the lookbehind reached across the sentence before
    // it, so the only boot budget in the document became a level-load figure
    // — and that kind is unmeasured, so nothing held the game to it.
    expect(kinds("The orchard map opens quickly; boot under 9 s.")).toEqual([["boot_seconds", "max", 9]]);
    // …and the two subjects in one sentence still separate.
    expect(kinds("The level loads in under 3 s. Start-up ≤ 9 s.")).toEqual([
      ["level_load_seconds", "max", 3],
      ["boot_seconds", "max", 9],
    ]);
  });

  it("a frame-rate CAP is a ceiling, not a floor", () => {
    expect(kinds("At most 30 fps.")).toEqual([["fps", "max", 30]]);
    expect(kinds("Target 50 fps in the harvest view.")).toEqual([["fps", "min", 50]]);
    const cap = extractNumericClaims("At most 30 fps to save battery.").claims;
    const player: PlaythroughEvidence = {
      found: true, ok: true, outcome: "Won", session: 1, actions: 20,
      perf: { medium: "player", bootSeconds: 1, playSeconds: 40, playFrames: 1200, avgFps: 30, worstFrameMs: 40 },
    };
    expect(assessNumericClaims(cap, evidence(), player)[0]!.status).toBe("met");
  });

  it("a session FLOOR is not a ceiling", () => {
    expect(kinds("Each round lasts at least 90 seconds.")).toEqual([["session_seconds", "min", 90]]);
    // A range still carries both bounds, and a plain figure is still a ceiling.
    expect(kinds("Each round lasts 30-60 seconds.")).toEqual([
      ["session_seconds", "max", 60],
      ["session_seconds", "min", 30],
    ]);
    expect(kinds("Each round lasts 45 seconds.")).toEqual([["session_seconds", "max", 45]]);
  });

  it("reads a count through the words that describe it, and a STRICT bound as the next whole number", () => {
    expect(kinds("Ship 140 reviewed levels.")).toEqual([["level_count", "eq", 140]]);
    expect(kinds("Ship 1,250+ walled orchard levels.")).toEqual([["level_count", "min", 1250]]);
    expect(kinds("More than 12 levels.")).toEqual([["level_count", "min", 13]]);
    expect(kinds("Fewer than 12 levels.")).toEqual([["level_count", "max", 11]]);
    expect(kinds("At most 12 levels.")).toEqual([["level_count", "max", 12]]);
    // A preposition is not a descriptor: "12 minutes across 5 levels" is five.
    expect(kinds("12 minutes across 5 levels.")).toEqual([["level_count", "eq", 5]]);
  });

  it("holds the game to the catalogue it ships, not to the count the document permits", () => {
    // "At most 12 levels" with eight shipped and all eight played demanded
    // twelve played levels and refused the delivery.
    const atMost = extractNumericClaims("At most 12 levels.").claims;
    const sessions = (n: number) =>
      Array.from({ length: n }, (_, i) => ({ index: i + 1, outcome: "Won", actions: 5, seconds: 30 }));
    const eight = assessNumericClaims(atMost, evidence({ sessionCount: 8, sessions: sessions(8) }));
    expect(eight[0]!.status).toBe("met");
    // …and a catalogue over the cap is still not met.
    const thirteen = assessNumericClaims(atMost, evidence({ sessionCount: 13, sessions: sessions(13) }));
    expect(thirteen[0]!.status).toBe("not_met");
    // …and eight shipped with only three played is not met either.
    const partly = assessNumericClaims(atMost, evidence({ sessionCount: 8, sessions: sessions(3) }));
    expect(partly[0]!.status).toBe("not_met");
  });
});

/**
 * Codex round W (2026-09-12) ran the reader again after round V's fixes.
 * Each line below is an input it executed.
 */
describe("the comparators and boundaries round W found (Codex 2026-09-12 W#7)", () => {
  const kinds = (text: string): Array<[string, string, number]> =>
    extractNumericClaims(text).claims.map((c) => [c.kind, c.comparator, c.value]);

  it("a decimal point is not the end of a sentence", () => {
    // The dot in "1.5" cut away the "at least" before it, so the floor was
    // read as a ceiling and a half-second round passed.
    expect(kinds("Each round lasts at least 1.5 seconds.")).toEqual([["session_seconds", "min", 1.5]]);
    // …and a real sentence end still separates two clauses.
    expect(kinds("Levels are short. Each round lasts 45 seconds.")).toEqual([["session_seconds", "max", 45]]);
  });

  it("reads the strict and inclusive symbols, and a qualifier after the noun", () => {
    expect(kinds("Ship > 12 levels.")).toEqual([["level_count", "min", 13]]);
    expect(kinds("Ship < 12 levels.")).toEqual([["level_count", "max", 11]]);
    expect(kinds("Ship >= 12 levels.")).toEqual([["level_count", "min", 12]]);
    expect(kinds("Ship <= 12 levels.")).toEqual([["level_count", "max", 12]]);
    expect(kinds("12 levels or fewer.")).toEqual([["level_count", "max", 12]]);
  });

  it("a verb is not a descriptor: a sentence about people is not a catalogue", () => {
    expect(kinds("Players aged 62 complete levels.")).toEqual([]);
    expect(kinds("Most players finish 30 levels.")).toEqual([]);
    // …and a real descriptor still reads.
    expect(kinds("Ship 140 reviewed levels.")).toEqual([["level_count", "eq", 140]]);
  });
});

/**
 * A game may start playing BY ITSELF after boot. The run then adopts that
 * session instead of starting one, and the record carried the index the run
 * had ASKED for — so a game that auto-starts level 1, asked for session 7,
 * certified level 7 (Codex 2026-09-12 X). The producer now says whether it
 * could identify what it adopted.
 */
describe("a session whose content nobody could identify (Codex 2026-09-12 X)", () => {
  const played = (over: Record<string, unknown>) => ({
    index: 7, outcome: "Won", actions: 5, seconds: 30, reachedOutcome: true, ...over,
  });

  it("is not a level played, and neither is an unidentified or self-contradictory one", () => {
    expect(finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: false })] })).toEqual([]);
    expect(finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: true })] })).toEqual([7]);
    // A producer that says NOTHING about identity certifies no content
    // either: absence was read as permission, and a malformed flag became
    // absence (Codex 2026-09-12 Z#5).
    expect(finishedSessionIndices({ sessionCount: 12, sessions: [played({})] })).toEqual([]);
    expect(finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: "false" as never })] })).toEqual([]);
    expect(finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: null as never })] })).toEqual([]);
    // …and a record that claims verification while naming a DIFFERENT session
    // as the one that ran is a contradiction, not a level played.
    expect(
      finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: true, observedIndex: 1 })] }),
    ).toEqual([]);
    // The game reporting the session it was asked for is consistent.
    expect(
      finishedSessionIndices({ sessionCount: 12, sessions: [played({ identityVerified: true, observedIndex: 7 })] }),
    ).toEqual([7]);
  });

  it("keeps the level count honest: an unidentified session does not close it", () => {
    const claim = extractNumericClaims("The game ships 3 levels.").claims;
    const three = [1, 2, 3].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 30, reachedOutcome: true }));
    const identified = assessNumericClaims(claim, evidence({ sessionCount: 3, sessions: three }));
    expect(identified[0]!.status).toBe("met");
    const adopted = assessNumericClaims(
      claim,
      evidence({ sessionCount: 3, sessions: [{ ...three[0]!, identityVerified: false }, three[1]!, three[2]!] }),
    );
    expect(adopted[0]!.status).toBe("not_met");
  });
});

/**
 * Only the frame rate consumed the built player's evidence, so a player whose
 * boot took 12 s and whose only level ran 120 s was judged MET against a 9 s
 * boot and a 60 s round — measured in the editor, where neither number is the
 * product's (Codex 2026-09-12 Z).
 */
describe("the shipped artifact answers the document's numbers (Codex 2026-09-12 Z)", () => {
  const gdd = "# GDD\n\nThe game ships 3 levels. Start-up under 9 seconds. Each round lasts under 60 seconds.";
  const editorRun = evidence({
    sessionCount: 3,
    sessions: [1, 2, 3].map((index) => ({ index, outcome: "Won", actions: 5, seconds: 10 })),
    perf: { medium: "editor-playmode-batch", bootSeconds: 0.2, playSeconds: 30, playFrames: 900, avgFps: 40, worstFrameMs: 60 },
  });
  const playerRun = (over: Partial<PlaythroughEvidence> = {}): PlaythroughEvidence => ({
    found: true, ok: true, outcome: "Won", session: 1, actions: 20,
    perf: { medium: "player", bootSeconds: 12, playSeconds: 120, playFrames: 3600, avgFps: 30, worstFrameMs: 90 },
    ...over,
  });

  it("takes the player's boot time and session length over the editor's", () => {
    const claims = extractNumericClaims(gdd).claims;
    const judged = assessNumericClaims(claims, editorRun, playerRun());
    const boot = judged.find((a) => a.claim.kind === "boot_seconds")!;
    expect(boot.status).toBe("not_met");
    expect(boot.measured).toBe(12);
    expect(boot.note).toContain("(player)");
    const session = judged.find((a) => a.claim.kind === "session_seconds")!;
    expect(session.status).toBe("not_met");
    expect(session.measured).toBe(120);
  });

  it("takes the player's session catalogue when it reported one", () => {
    const claims = extractNumericClaims(gdd).claims;
    // The shipped artifact registers ONE level; the editor project had three.
    const judged = assessNumericClaims(claims, editorRun, playerRun({
      sessionCount: 1,
      sessions: [{ index: 1, outcome: "Won", actions: 5, seconds: 30, identityVerified: true }],
    }));
    const count = judged.find((a) => a.claim.kind === "level_count")!;
    expect(count.status).toBe("not_met");
    expect(count.measured).toBe(1);
  });

  it("falls back to the editor's numbers when no player ran, exactly as before", () => {
    const claims = extractNumericClaims(gdd).claims;
    const judged = assessNumericClaims(claims, editorRun, undefined);
    expect(judged.find((a) => a.claim.kind === "boot_seconds")!.measured).toBe(0.2);
    expect(judged.find((a) => a.claim.kind === "boot_seconds")!.note).toContain("editor play mode, batch");
    expect(judged.find((a) => a.claim.kind === "level_count")!.status).toBe("met");
  });
});

/**
 * "Each round must last exactly 30 seconds" was read as a maximum, so two
 * 20-second rounds satisfied it (Codex 2026-09-12 Z).
 */
describe("an EXACT duration (Codex 2026-09-12 Z)", () => {
  const claims = extractNumericClaims("Each round must last exactly 30 seconds.").claims;
  const ran = (seconds: number): PlaythroughEvidence =>
    evidence({ perf: { medium: "player", bootSeconds: 1, playSeconds: seconds, playFrames: 300, avgFps: 30, worstFrameMs: 40 } });

  it("is neither a floor nor a ceiling, and holds within a stated tolerance", () => {
    expect(claims.map((c) => [c.kind, c.comparator, c.value])).toEqual([["session_seconds", "eq", 30]]);
    expect(assessNumericClaims(claims, ran(30))[0]!.status).toBe("met");
    expect(assessNumericClaims(claims, ran(29))[0]!.status).toBe("met");
    expect(assessNumericClaims(claims, ran(20))[0]!.status).toBe("not_met");
    expect(assessNumericClaims(claims, ran(40))[0]!.status).toBe("not_met");
  });

  it("leaves an ordinary duration a ceiling and a floor a floor", () => {
    expect(extractNumericClaims("Each round lasts 30 seconds.").claims[0]!.comparator).toBe("max");
    expect(extractNumericClaims("Each round lasts at least 30 seconds.").claims[0]!.comparator).toBe("min");
  });
});

/**
 * A document may hold several platforms and several budgets. Reading the
 * document-wide platform set for every claim let a Windows player at 60 fps
 * answer "at least 60 fps on Android", and applied both budgets to both
 * targets (Codex 2026-09-12 AA#4). And a Mac player's frame rate answered a
 * Mac document with "not measured", because "macos" is not a substring of
 * Unity's own "StandaloneOSX" (AA#5).
 */
describe("a frame-rate requirement belongs to the platform its clause names (Codex 2026-09-12 AA#4, AA#5)", () => {
  const player = (avgFps: number): PlaythroughEvidence =>
    evidence({ perf: { medium: "player", bootSeconds: 1, playSeconds: 10, playFrames: 600, avgFps, worstFrameMs: 40 } });
  const judge = (gdd: string, builtTarget: string, fps = 60) => {
    const claims = extractNumericClaims(gdd).claims.filter((c) => c.kind === "fps");
    return assessNumericClaims(claims, evidence(), player(fps), { platform: gddPlatform(gdd), builtTarget })[0]!;
  };

  it("a desktop player does not answer an Android requirement, and the Android player does", () => {
    const onWindows = judge("Ships on Windows and Android. At least 60 fps on Android.", "StandaloneWindows64");
    expect(onWindows.status).toBe("unmeasured");
    expect(onWindows.note).toContain("this requirement is for android");
    expect(judge("Ships on Windows and Android. At least 60 fps on Android.", "Android").status).toBe("met");
  });

  it("Unity's own target spelling answers a document that names the platform plainly", () => {
    const onMac = judge("Ships on macOS. At least 60 fps.", "StandaloneOSX");
    expect(onMac.status).toBe("met");
    expect(onMac.blocking).toBe(true);
    // …and a slow Mac player is a real failure, not an unmeasured one.
    expect(judge("Ships on macOS. At least 60 fps.", "StandaloneOSX", 12).status).toBe("not_met");
  });
});

/**
 * Codex round AB, executed against the reader: a document with a budget per
 * platform had both clauses in both claims, two platforms' identical numbers
 * deduplicated into one requirement, and a single session's own 90-second
 * clock was replaced by the run's 20-second sampled play time.
 */
describe("a clause is a requirement's scope, and a session's own clock is its length (Codex 2026-09-12 AB)", () => {
  it("keeps each platform's budget to its own clause", () => {
    const gdd = "Ships on Windows and Android. Windows at least 60 fps; Android at most 30 fps.";
    const claims = extractNumericClaims(gdd).claims.filter((c) => c.kind === "fps");
    expect(claims.map((c) => [c.comparator, c.value])).toEqual([["min", 60], ["max", 30]]);
    // Each fragment holds ONE clause, so each is judged on its own platform.
    expect(claims[0]!.text).not.toMatch(/Android/);
    expect(claims[1]!.text).not.toMatch(/Windows/);
  });

  it("keeps two platforms' identical numbers as two requirements", () => {
    const gdd = "Ships on Windows and Android. Windows at least 60 fps. Android at least 60 fps.";
    const claims = extractNumericClaims(gdd).claims.filter((c) => c.kind === "fps");
    expect(claims).toHaveLength(2);
    expect(claims.map((c) => c.text.includes("Android"))).toEqual([false, true]);
  });

  it("measures ONE session by its own duration", () => {
    const claims = extractNumericClaims("Each round lasts at most 60 seconds.").claims;
    const long = assessNumericClaims(
      claims,
      evidence({
        sessions: [{ index: 1, outcome: "Won", actions: 9, seconds: 90 }],
        perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 20, playFrames: 600, avgFps: 30, worstFrameMs: 40 },
      }),
    );
    expect(long[0]!.status).toBe("not_met");
    expect(long[0]!.measured).toBe(90);
    // A run that recorded no session duration still answers with its own.
    const aggregate = assessNumericClaims(
      claims,
      evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 20, playFrames: 600, avgFps: 30, worstFrameMs: 40 } }),
    );
    expect(aggregate[0]!.status).toBe("met");
    expect(aggregate[0]!.measured).toBe(20);
  });
});

/**
 * A document's durations may live in a label/value table (a round-length
 * label with its value on the next line), which no prose pattern can see — so the run kept the producer's
 * 45-second default and cut a legal multi-minute round short as unfinished
 * (Codex 2026-09-12 AB, Job 3.6). An ALLOWANCE, never a gate: a
 * typical length is not a ceiling.
 */
describe("how long a run may keep playing one session (Codex 2026-09-12 AB)", () => {
  it("reads a label/value duration table, and the prose it already knew", () => {
    expect(
      extractSessionAllowanceSeconds(
        "Round time\n38–49 min, depending on the weather\n",
      ),
    ).toBe(2940);
    expect(extractSessionAllowanceSeconds("Each round lasts 30-60 seconds.")).toBe(60);
    expect(extractSessionAllowanceSeconds("Session length: 7 minutes")).toBe(420);
    expect(extractSessionAllowanceSeconds("A puzzle game with 12 levels.")).toBeUndefined();
  });

  it("stops at the clause the label introduces, and never asks for a sitting", () => {
    // A clause about a whole evening's sitting gave the sitting as the
    // session allowance, wherever on the label's line it stood.
    expect(
      extractSessionAllowanceSeconds(
        "Round duration\nan evening sitting can run to 94 minutes; 23–51 minutes for the round itself",
      ),
    ).toBe(3060);
    // …and an explicitly enormous figure is bounded — by what ONE RUN may
    // spend on ONE session, not by a judgement about how long a game may be.
    expect(extractSessionAllowanceSeconds("Round duration\n170 minutes")).toBe(MAX_SESSION_ALLOWANCE_SECONDS);
    // A LEGAL LONG SESSION IS NOT CUT SHORT: a 43-minute round is a game
    // design, and the ten-minute ceiling made its play-through unfinishable
    // (Codex 2026-09-13 AF#13).
    expect(extractSessionAllowanceSeconds("Round length\n43 min")).toBe(2580);
  });

  it("reads the value across blank lines and every mode the label covers (Codex 2026-09-13 AF#13)", () => {
    // A converter that leaves two blank lines hid the value entirely, and a
    // semicolon between two cases of one round lost the longer one.
    expect(extractSessionAllowanceSeconds("Round duration\n\n\n5–12 min")).toBe(720);
    expect(extractSessionAllowanceSeconds("Round duration\n33–38 min solo; up to 53 min when a second player joins")).toBe(3180);
    // …while a clause that changes the subject is still not a session length.
    expect(extractSessionAllowanceSeconds("Round length\nthe retention study counts players past 97 minutes in total; 31–42 minutes a round")).toBe(2520);
  });

  it("reads a QUALIFIED label, and every subject a document may call a session (W04)", () => {
    // The label was read for one document's unqualified wording, so a table
    // that writes the same figure as "Average stage time" read as no duration
    // at all and the run kept the producer's default.
    expect(extractSessionAllowanceSeconds("Average stage time\n3–8 min")).toBe(480);
    expect(extractSessionAllowanceSeconds("Expected level length\n90 s")).toBe(90);
    expect(extractSessionAllowanceSeconds("Median puzzle duration\n45 s")).toBe(45);
    expect(extractSessionAllowanceSeconds("Target match time\n2–4 min")).toBe(240);
    expect(extractSessionAllowanceSeconds("Maximum run length\n11 min")).toBe(660);
  });

  it("drops a clause that states a RATE rather than a session length (W04)", () => {
    // A figure per week, per player or per active user is an analytics
    // statement; taken as the session allowance it let one play-through run
    // for an afternoon.
    expect(extractSessionAllowanceSeconds("Round length\n8–12 min; about 70 minutes per week of planning")).toBe(720);
    expect(extractSessionAllowanceSeconds("Average stage time\n6–9 min; 40 minutes per player across a tournament")).toBe(540);
    expect(extractSessionAllowanceSeconds("Expected level length\n5–7 min; 22 minutes per DAU in the quarterly report")).toBe(420);
    expect(extractSessionAllowanceSeconds("Round duration\n4 min; 95 minutes per day for a regular")).toBe(240);
  });

  it("is not a claim: nothing is judged against it", () => {
    const doc = "Round time\n38–49 min, depending on the weather";
    expect(extractNumericClaims(doc).claims.filter((c) => c.kind === "session_seconds")).toEqual([]);
  });
});

/**
 * Codex round AC, executed against the assessor: a document that budgets boot
 * per platform failed the platform it had not built, and a session that took
 * no time at all vanished from the floor it broke.
 */
describe("a platform's budget, and a session that took no time (Codex 2026-09-12 AC)", () => {
  const GDD_BOOT = "Ships on Windows and Android. Boot under 2 s on Windows. Boot under 9 s on Android.";
  const judgeBoot = (builtTarget: string, bootSeconds: number) => {
    const claims = extractNumericClaims(GDD_BOOT).claims.filter((c) => c.kind === "boot_seconds");
    const player = evidence({ perf: { medium: "player", bootSeconds, playSeconds: 10, playFrames: 600, avgFps: 60, worstFrameMs: 20 } });
    return assessNumericClaims(claims, evidence(), player, { platform: gddPlatform(GDD_BOOT), builtTarget });
  };

  it("answers the boot budget of the platform it built, and leaves the others unmeasured", () => {
    const onAndroid = judgeBoot("Android", 4);
    expect(onAndroid.map((a) => a.status)).toEqual(["unmeasured", "met"]);
    // The Windows clause is not FAILED by an Android measurement…
    expect(onAndroid[0]!.blocking).toBe(false);
    expect(onAndroid[0]!.note).toContain("this requirement is for windows");
    expect(onAndroid[0]!.measured).toBe(4);
    // …and Android's own 9 s budget is met and blocking.
    expect(onAndroid[1]!.blocking).toBe(true);
    // The mirror image: the Windows player answers Windows and not Android.
    const onWindows = judgeBoot("StandaloneWindows64", 4);
    expect(onWindows.map((a) => a.status)).toEqual(["not_met", "unmeasured"]);
    expect(onWindows[0]!.blocking).toBe(true);
  });

  it("does not answer a PLATFORM's budget with an editor measurement (Codex 2026-09-13 AF#7)", () => {
    // An editor boot of 1.2 s passed BOTH "under 2 s on Windows" and "under
    // 9 s on Android" while no player had been booted at all. The editor is
    // not a platform.
    const claims = extractNumericClaims(GDD_BOOT).claims.filter((c) => c.kind === "boot_seconds");
    const editorOnly = assessNumericClaims(claims, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1.2, playSeconds: 10, playFrames: 600, avgFps: 30, worstFrameMs: 40 } }), undefined, {
      platform: gddPlatform(GDD_BOOT),
      builtTarget: "Android",
    });
    expect(editorOnly.map((a) => a.status)).toEqual(["unmeasured", "unmeasured"]);
    expect(editorOnly.every((a) => a.blocking === false)).toBe(true);
    // …and a slow editor boot is not a platform FAILURE either.
    const slow = assessNumericClaims(claims, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 4, playSeconds: 10, playFrames: 600, avgFps: 30, worstFrameMs: 40 } }), undefined, {
      platform: gddPlatform(GDD_BOOT),
      builtTarget: "Android",
    });
    expect(slow.map((a) => a.status)).toEqual(["unmeasured", "unmeasured"]);
    // A budget that names NO platform is still answered by the editor.
    const plain = extractNumericClaims("The game must load in under 3 seconds.").claims;
    expect(assessNumericClaims(plain, evidence({ perf: { medium: "editor-playmode-batch", bootSeconds: 1.2, playSeconds: 10, playFrames: 600, avgFps: 30, worstFrameMs: 40 } }))[0]!.status).toBe("met");
  });

  it("ends a clause at a semicolon with no space after it", () => {
    // A document written "60 fps;Android" — no space — kept both platforms in
    // one fragment, so each claim was judged against the other's platform
    // (Codex 2026-09-12 AC J1).
    const tight = extractNumericClaims("Ships on Windows and Android. Windows at least 60 fps;Android at most 30 fps.").claims;
    expect(tight.map((c) => [c.comparator, c.value])).toEqual([["min", 60], ["max", 30]]);
    expect(tight[0]!.text).not.toMatch(/Android/);
    expect(tight[1]!.text).not.toMatch(/Windows/);
    // A DECIMAL POINT still ends nothing.
    const decimal = extractNumericClaims("Each round lasts at least 1.5 seconds.").claims;
    expect(decimal.map((c) => [c.comparator, c.value])).toEqual([["min", 1.5]]);
    // …and a decimal BEFORE a later number does not cut that number's clause
    // in half: the quote is what the report shows the reader.
    const after = extractNumericClaims("Each round lasts 1.5 s and the game ships 12 levels.").claims;
    expect(after.find((c) => c.kind === "level_count")!.text).toBe("Each round lasts 1.5 s and the game ships 12 levels.");
  });

  it("ends a clause at a comma between platforms, and not inside an abbreviation (Codex 2026-09-13 AF#12)", () => {
    const comma = extractNumericClaims("Ships on Windows and Android. Windows at least 60 fps, Android at most 30 fps.").claims;
    expect(comma.map((c) => [c.comparator, c.value])).toEqual([["min", 60], ["max", 30]]);
    expect(comma[0]!.text).not.toMatch(/Android/);
    expect(comma[1]!.text).not.toMatch(/Windows/);
    // An abbreviation's dot is not a sentence end: it used to sever "Windows"
    // from its own requirement.
    const abbreviated = extractNumericClaims(
      "Ships on Windows and Android. Windows (e.g. desktop) at least 60 fps;Android at most 30 fps.",
    ).claims;
    expect(abbreviated[0]!.text).toContain("Windows");
    expect(abbreviated[0]!.text).not.toMatch(/Android/);
    // …and an ordinary comma inside one requirement still is not a boundary.
    const plain = extractNumericClaims("The game must load in under 3 seconds, even on a cold start.").claims;
    expect(plain[0]!.text).toContain("cold start");
  });

  it("takes the document's platforms when the clause names none", () => {
    // A clause with no platform of its own inherits the document's: a boot
    // time measured on the desktop the project happens to build says nothing
    // about the handheld the GDD ships to.
    const gdd = "Ships on Android only. Boot under 2 s.";
    const claims = extractNumericClaims(gdd).claims.filter((c) => c.kind === "boot_seconds");
    const player = evidence({ perf: { medium: "player", bootSeconds: 1, playSeconds: 10, playFrames: 600, avgFps: 60, worstFrameMs: 20 } });
    const onMac = assessNumericClaims(claims, evidence(), player, { platform: gddPlatform(gdd), builtTarget: "StandaloneOSX" })[0]!;
    expect(onMac.status).toBe("unmeasured");
    expect(onMac.note).toContain("this requirement is for android");
    expect(assessNumericClaims(claims, evidence(), player, { platform: gddPlatform(gdd), builtTarget: "Android" })[0]!.status).toBe("met");
  });

  it("keeps a session length to the platform its clause names", () => {
    const gdd = "Ships on Windows and Android. Each round on Android lasts at most 30 seconds.";
    const claims = extractNumericClaims(gdd).claims.filter((c) => c.kind === "session_seconds");
    const player = evidence({
      perf: { medium: "player", bootSeconds: 1, playSeconds: 90, playFrames: 600, avgFps: 60, worstFrameMs: 20 },
      sessions: [{ index: 1, outcome: "Won", actions: 9, seconds: 90 }],
    });
    const onWindows = assessNumericClaims(claims, evidence(), player, { platform: gddPlatform(gdd), builtTarget: "StandaloneWindows64" })[0]!;
    expect(onWindows.status).toBe("unmeasured");
    expect(onWindows.blocking).toBe(false);
    expect(assessNumericClaims(claims, evidence(), player, { platform: gddPlatform(gdd), builtTarget: "Android" })[0]!.status).toBe("not_met");
  });

  it("fails a mandatory floor on a session that lasted no time, and says how many were timed", () => {
    const claims = extractNumericClaims("Each round must last at least 30 seconds.").claims;
    const both = assessNumericClaims(
      claims,
      evidence({
        sessions: [{ index: 1, outcome: "Won", actions: 9, seconds: 0 }, { index: 2, outcome: "Won", actions: 9, seconds: 30 }],
        perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 30, playFrames: 600, avgFps: 30, worstFrameMs: 40 },
      }),
    )[0]!;
    expect(both.status).toBe("not_met");
    expect(both.blocking).toBe(true);
    expect(both.note).toContain("2 session(s)");
    // A session NOBODY TIMED is unknown, not zero: the timed one still holds
    // the floor and the untimed one is disclosed rather than judged.
    // A session NOBODY TIMED leaves the requirement UNMEASURED: "each round"
    // is not answered by the rounds that happen to carry a clock (Codex
    // 2026-09-13 AF#7).
    const untimed = assessNumericClaims(
      claims,
      evidence({
        sessions: [{ index: 1, outcome: "Won", actions: 9 }, { index: 2, outcome: "Won", actions: 9, seconds: 30 }],
        perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 30, playFrames: 600, avgFps: 30, worstFrameMs: 40 },
      }),
    )[0]!;
    expect(untimed.status).toBe("unmeasured");
    expect(untimed.note).toContain("1 further session(s) carry no clock");
    // …and a timed session that BREAKS the floor still fails, untimed
    // siblings or not.
    const broken = assessNumericClaims(
      claims,
      evidence({
        sessions: [{ index: 1, outcome: "Won", actions: 9 }, { index: 2, outcome: "Won", actions: 9, seconds: 5 }],
        perf: { medium: "editor-playmode-batch", bootSeconds: 1, playSeconds: 5, playFrames: 600, avgFps: 30, worstFrameMs: 40 },
      }),
    )[0]!;
    expect(broken.status).toBe("not_met");
  });
});

/**
 * Codex round AG#3: the producer refused every endless or sandbox session as
 * "never ended after 60 actions" — a verdict no correct implementation could
 * satisfy. Whether a session must END is the document's statement, not the
 * producer's assumption.
 */
describe("does the document require an outcome (Codex 2026-09-13 AG#3)", () => {
  it("says yes when the document states a win or lose condition", () => {
    for (const text of [
      "# GDD\n\nWin condition: harvest every tree in the orchard.",
      "# GDD\n\nThe player loses when the timer runs out (game over).",
      "# GDD\n\nComplete the level to unlock the next one.",
      "# GDD\n\nKazanma koşulu: bahçedeki tüm ağaçlar hasat edilir.",
    ]) {
      expect(documentRequiresAnOutcome(text), text).toBe(true);
    }
  });

  it("says no for an endless game, a sandbox, and a document that states neither", () => {
    for (const text of [
      "# GDD\n\nAn endless runner: the player plays until they stop.",
      "# GDD\n\nA sandbox with no win state — build whatever you like.",
      "# GDD\n\nSonsuz bir oyun.",
      "# GDD\n\nA calm game about arranging tiles.",
      "",
    ]) {
      expect(documentRequiresAnOutcome(text), text).toBe(false);
    }
    // An explicit endless statement wins over a win condition described for
    // another mode: the endless mode must not be failed for lacking an
    // ending it never claimed.
    expect(documentRequiresAnOutcome("Story mode has a win condition. Endless mode never ends.")).toBe(false);
  });
});

/**
 * Codex round AG#1, reproduced end to end: a catalogue reporting three levels,
 * a StartSession that always loads the first, and an ActiveSession echoing the
 * request produced three `identityVerified: true` records and the sentence
 * "GDD level count = 3: MET". Every identity in that chain comes from the
 * implementation under test.
 */
/**
 * Codex round AG#1, reproduced end to end: a catalogue reporting three levels,
 * a StartSession that always loads the first, and an ActiveSession echoing the
 * request produced three `identityVerified: true` records and the sentence
 * "GDD level count = 3: MET". Round AH#2 then showed the fingerprint cannot be
 * an equivalence relation — two different levels in one scene share it, and
 * renaming a root makes one level look like two — so it DISCLOSES rather than
 * counts.
 */
describe("the runner's own view of the content (Codex 2026-09-13 AG#1, AH#2)", () => {
  const session = (index: number, contentFingerprint?: string) => ({
    index,
    outcome: "Won",
    actions: 12,
    reachedOutcome: true,
    identityVerified: true,
    observedIndex: index,
    seconds: 20,
    ...(contentFingerprint === undefined ? {} : { contentFingerprint }),
  });
  const claims = extractNumericClaims("The game ships 3 levels.").claims.filter((c) => c.kind === "level_count");

  it("never removes a session: the fingerprint is evidence, not an equivalence", () => {
    expect(
      finishedSessionIndices({ sessionCount: 3, sessions: [session(1, "abc-3-7"), session(2, "abc-3-7"), session(3, "abc-3-7")] }),
    ).toEqual([1, 2, 3]);
  });

  it("does not certify three levels when the runner saw one thing three times", () => {
    const verdict = assessNumericClaims(
      claims,
      evidence({ sessionCount: 3, sessions: [session(1, "abc-3-7"), session(2, "abc-3-7"), session(3, "abc-3-7")] }),
    )[0]!;
    expect(verdict.status).toBe("unmeasured");
    expect(verdict.note).toContain("SAME content for session(s) 1, 2, 3");
    // Disclosed, never a refusal: two different levels built in one scene can
    // legitimately share a fingerprint (AH#2).
    expect(verdict.blocking).toBe(false);
  });

  it("certifies three when the runner saw three different things, and when it saw none", () => {
    const distinct = assessNumericClaims(
      claims,
      evidence({ sessionCount: 3, sessions: [session(1, "aaa-3-7"), session(2, "bbb-4-9"), session(3, "ccc-5-2")] }),
    )[0]!;
    expect(distinct.status).toBe("met");
    // A producer that reports no fingerprint is read exactly as before.
    const silent = assessNumericClaims(
      claims,
      evidence({ sessionCount: 3, sessions: [session(1), session(2), session(3)] }),
    )[0]!;
    expect(silent.status).toBe("met");
  });
});

/**
 * AN ENDLESS GAME HAS NO OUTCOME TO REACH.
 *
 * The producer is already told not to demand one (`documentRequiresAnOutcome`
 * → `outcomeRequired`), and then the level count demanded one anyway: three
 * correctly played sandbox sessions read as "0 of 3 played session(s) reached
 * an outcome", NOT MET and blocking — a correct game that could never be
 * delivered (Codex 2026-09-13 AI#2).
 */
describe("the level count follows the document's outcome contract", () => {
  const ENDLESS = "# Drift\nAn endless sandbox with 3 levels. There is no win or lose condition; play continues until the player stops.";
  const sandbox = (): PlaythroughEvidence => ({
    found: true, ok: true, outcome: "None", session: 1, actions: 60,
    sessionCount: 3,
    sessions: Array.from({ length: 3 }, (_unused, i) => ({
      index: i + 1, requestedIndex: i + 1, identityVerified: true,
      outcome: "None", reachedOutcome: false, actions: 40, seconds: 45,
    })),
  });
  const claimsOf = (text: string) => extractNumericClaims(text).claims;

  it("counts an identified, played session as a level when the document requires no outcome", () => {
    expect(documentRequiresAnOutcome(ENDLESS)).toBe(false);
    const judged = assessNumericClaims(claimsOf(ENDLESS), sandbox(), undefined, { outcomeRequired: false });
    expect(judged.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "met", measured: 3, blocking: true });
    expect(judged.find((x) => x.claim.kind === "level_count")!.note)
      .toContain("3 of 3 played session(s) were identified and played (the document states no win or lose condition)");
  });

  it("…and still demands the outcome when the document states a win or lose condition", () => {
    const FINITE = "# Climb\nThe game has 3 levels. You win by reaching the summit; falling loses the run.";
    expect(documentRequiresAnOutcome(FINITE)).toBe(true);
    const judged = assessNumericClaims(claimsOf(FINITE), sandbox(), undefined, { outcomeRequired: true });
    expect(judged.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met", blocking: true });
    expect(judged.find((x) => x.claim.kind === "level_count")!.note).toContain("0 of 3 played session(s) reached an outcome");
    // A caller that says nothing keeps the stricter reading.
    expect(assessNumericClaims(claimsOf(FINITE), sandbox()).find((x) => x.claim.kind === "level_count"))
      .toMatchObject({ status: "not_met" });
  });

  it("a session the game REFUSED is not a level played under either contract", () => {
    const refused = sandbox();
    const judged = assessNumericClaims(
      claimsOf(ENDLESS),
      { ...refused, sessions: refused.sessions!.map((s, i) => (i === 0 ? { ...s, outcome: "Refused" } : s)) },
      undefined,
      { outcomeRequired: false },
    );
    expect(judged.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    expect(judged.find((x) => x.claim.kind === "level_count")!.note).toContain("2 of 3 played session(s)");
  });

  it("an unidentified session is still no level, outcome contract or not", () => {
    const anonymous = sandbox();
    const judged = assessNumericClaims(
      claimsOf(ENDLESS),
      { ...anonymous, sessions: anonymous.sessions!.map((s) => ({ ...s, identityVerified: false })) },
      undefined,
      { outcomeRequired: false },
    );
    expect(judged.find((x) => x.claim.kind === "level_count")).toMatchObject({ status: "not_met" });
    expect(finishedSessionIndices(anonymous, { outcomeRequired: false })).toEqual([1, 2, 3]);
  });
});

/**
 * A BOOT FIGURE ANSWERS WHAT IT MEASURED (Codex 2026-09-13 AI#12).
 *
 * Every producer reports the same thing: launch (or scene load) until the
 * bootstrapper's services exist. A boot budget that named a screen and a
 * class of device was reported MET from that number alone — the screen
 * could become usable at ten seconds without changing the input.
 */
describe("the boot claim and what nobody measures", () => {
  const boot = (seconds: number, medium = "player"): PlaythroughEvidence => ({
    found: true, ok: true, outcome: "Won", session: 1, actions: 5,
    perf: { medium, bootSeconds: seconds, playSeconds: 10, playFrames: 600, avgFps: 60 },
  } as PlaythroughEvidence);
  const judge = (text: string, seconds: number, medium?: string) =>
    assessNumericClaims(extractNumericClaims(text).claims, boot(seconds, medium), boot(seconds, medium))
      .find((a) => a.claim.kind === "boot_seconds")!;

  it("discloses a screen the document names and no producer records", () => {
    const toScreen = judge("# G\nStart-up to the title screen in under 8 seconds.", 1);
    expect(toScreen).toMatchObject({ status: "unmeasured", blocking: false, measured: 1 });
    expect(toScreen.note).toContain("to the bootstrapper's services");
    expect(toScreen.note).toContain("the time to a screen the player can use");
    // Every generic endpoint word, not one game's own screen name.
    for (const clause of [
      "The main menu appears within 8 seconds of launch.",
      "Boot to gameplay in under 8 seconds.",
      "Boot until the first level is playable takes under 8 seconds.",
    ]) {
      expect(judge(`# G\n${clause}`, 1).status).toBe("unmeasured");
    }
  });

  it("discloses a device class nothing here establishes", () => {
    const device = judge("# G\nThe game boots in under 8 seconds on a flagship tablet.", 1);
    expect(device).toMatchObject({ status: "unmeasured", blocking: false });
    expect(device.note).toContain("a class of device nothing here establishes");
    // A wording with no article before the screen and no hyphen in the
    // device class, asking for BOTH a screen and a device (Codex 2026-09-13 AI#12).
    const both = judge("# G\nLaunch reaches menu within 8 s on high end consoles.", 1);
    expect(both).toMatchObject({ status: "unmeasured", blocking: false });
    expect(both.note).toContain("the time to a screen the player can use and a class of device nothing here establishes");
  });

  it("a cold start is the PLAYER's own launch, and the editor's scene load is not one", () => {
    expect(judge("# G\nThe game loads in under 8 seconds from a cold start.", 1, "editor-playmode-batch").status)
      .toBe("unmeasured");
    // …and in the player, a cold start IS what was measured.
    expect(judge("# G\nThe game loads in under 8 seconds from a cold start.", 1).status).toBe("met");
  });

  it("OVER the budget is NOT MET whatever the clause asks for", () => {
    // Services are published before any screen, so a boot already over the
    // figure cannot meet it later. This must stay blocking: a stricter read
    // of the endpoint must not hide a real failure.
    const late = judge("# G\nStart-up to the menu in under 8 seconds on a budget tablet.", 11);
    expect(late).toMatchObject({ status: "not_met", blocking: true, measured: 11 });
    expect(claimsRefusal([late])).toContain("boot time");
  });

  it("a plain clause is measured and blocking, as before", () => {
    expect(judge("# G\nThe game boots in under 8 seconds.", 1)).toMatchObject({ status: "met", blocking: true });
  });
});

/**
 * WHAT ONE RUN COULD REACH IS NOT A CONSTANT (Codex 2026-09-13 AJ#1).
 *
 * The batch a run may play is bounded by its own wall-clock budget, so a game
 * whose document gives each round seven minutes is played six sessions at a
 * time, not twelve. Held against the producer's cap, such a run read NOT MET
 * and BLOCKING — refusing a correct game for the length of its own rounds.
 */
describe("the level-count waiver follows the batch the run could play", () => {
  const catalogue = (played: number, finished: number, sessionCount: number): PlaythroughEvidence => ({
    found: true, ok: true, outcome: "Won", session: 1, actions: 10,
    sessionCount,
    sessions: Array.from({ length: played }, (_unused, i) => ({
      index: i + 1, requestedIndex: i + 1, identityVerified: true,
      outcome: i < finished ? "Won" : "None", reachedOutcome: i < finished, actions: 10, seconds: 420,
    })),
  });
  const claims = extractNumericClaims("# G\nThe game ships 480 levels. Each round lasts 420 seconds.").claims;
  const judge = (played: number, finished: number, sessionsPerRun?: number) =>
    assessNumericClaims(claims, catalogue(played, finished, 480), undefined, {
      outcomeRequired: true,
      ...(sessionsPerRun === undefined ? {} : { sessionsPerRun }),
    }).find((a) => a.claim.kind === "level_count")!;

  it("names the shortfall of a run that finished the batch it could play — and still blocks on it (plan 1.10)", () => {
    const five = judge(5, 5, 5);
    expect(five).toMatchObject({ status: "not_met", blocking: true });
    expect(five.note).toContain("one run plays at most 5");
    // …and a run that did NOT finish its own batch is still blocking.
    expect(judge(5, 4, 5)).toMatchObject({ status: "not_met", blocking: true });
  });

  it("keeps the producer's cap for a caller that says nothing", () => {
    // Twelve is what every caller had before; a run of one session is not a
    // run that played its share (Codex 2026-09-11 C#21).
    expect(judge(12, 12)).toMatchObject({ status: "not_met", blocking: true });
    expect(judge(12, 12).note).toContain("one run plays at most 12");
    expect(judge(1, 1)).toMatchObject({ status: "not_met", blocking: true });
    expect(judge(1, 1).note).not.toContain("one run plays at most");
    // …and a caller cannot claim a batch LARGER than the producer's cap.
    expect(judge(12, 12, 50).note).toContain("one run plays at most 12");
    expect(judge(13, 13, 50).note).toContain("one run plays at most 12");
  });
});

/**
 * The Brain computes the batch a run can ask for from the SAME budget
 * Strada.MCP's `PLAY_RUN_BUDGET_MS` advertises. The two cannot be imported
 * into one another, so the arithmetic is pinned here: if it drifts, the
 * producer answers "ask for sessions 1-K" instead of being abandoned.
 */
describe("sessionsThatFitOneRun mirrors the producer's budget", () => {
  it("is the producer's own arithmetic, pinned", () => {
    expect(PLAY_RUN_BUDGET_MS).toBe(45 * 60 * 1000);
    expect(sessionsThatFitOneRun(45, 30)).toBe(52);
    expect(sessionsThatFitOneRun(170, 30)).toBe(15);
    expect(sessionsThatFitOneRun(345, 30)).toBe(7);
    expect(sessionsThatFitOneRun(405, 30)).toBe(6);
    // A session whose own allowance exceeds the whole budget fits NONE: the
    // batch plan trims the headroom or refuses by name (plan 0-B.5, AK#5) —
    // "at least one" re-proposed the request the producer had just refused.
    expect(sessionsThatFitOneRun(10_000, 30)).toBe(0);
  });
});

/**
 * A GAME IS COVERED ACROSS RUNS (Codex 2026-09-13 AJ#11).
 *
 * One run plays a batch bounded by its own budget, so judging each run alone
 * meant a catalogue bigger than one batch could never be completed — the last
 * sessions were never played, and the shortfall was waived for ever.
 */
describe("the level count accumulates across runs", () => {
  const run = (indices: readonly number[], sessionCount: number): PlaythroughEvidence => ({
    found: true, ok: true, outcome: "Won", session: indices[0] ?? 1, actions: 10,
    sessionCount,
    sessions: indices.map((index) => ({
      index, requestedIndex: index, identityVerified: true,
      outcome: "Won", reachedOutcome: true, actions: 10, seconds: 20,
    })),
  });
  const claims = extractNumericClaims("# G\nThe game ships 13 levels. You win a level by clearing it.").claims;
  const judge = (indices: readonly number[], earlier: readonly number[]) =>
    assessNumericClaims(claims, run(indices, 13), undefined, {
      outcomeRequired: true, sessionsPerRun: 12, verifiedSessions: earlier,
    }).find((a) => a.claim.kind === "level_count")!;

  it("completes the catalogue when the last batch lands", () => {
    const first = judge([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], []);
    expect(first).toMatchObject({ status: "not_met", blocking: true });
    expect(first.note).toContain("12 of 12 played session(s) reached an outcome");

    // The second run plays session 13; together they are the whole game.
    const second = judge([13], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    expect(second).toMatchObject({ status: "met", blocking: true });
    expect(second.note).toContain("13 session(s) reached an outcome across runs (1 of 1 in this one)");
  });

  it("counts a session once, however many runs played it", () => {
    const repeated = judge([1, 2, 3], [1, 2, 3]);
    expect(repeated.note).toContain("3 of 3 played session(s)");
    expect(repeated).toMatchObject({ status: "not_met" });
  });

  it("a run that played nothing keeps the coverage it already had", () => {
    const nothing = judge([], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
    expect(nothing).toMatchObject({ status: "met" });
  });
});

describe("extractNumericClaims — the direction a bound points", () => {
  const read = (text: string) => extractNumericClaims(text).claims.map((c) => [c.kind, c.comparator, c.value]);

  it.each([
    ["The game must never drop below 30 fps.", [["fps", "min", 30]]],
    ["Run at no less than 60 fps.", [["fps", "min", 60]]],
    ["30 fps'in altına düşmesin.", [["fps", "min", 30]]],
    ["Cap it at no more than 30 fps to save battery.", [["fps", "max", 30]]],
    ["En fazla 30 fps.", [["fps", "max", 30]]],
    ["Ship no fewer than 20 levels.", [["level_count", "min", 20]]],
    ["Ship no less than 20 levels.", [["level_count", "min", 20]]],
    ["Never more than 20 levels.", [["level_count", "max", 20]]],
    ["A level can always be finished in under 60 seconds.", [["session_seconds", "max", 60]]],
    ["Each level has at least 3 coins and lasts up to 60 seconds.", [["session_seconds", "max", 60]]],
    ["A round is never shorter than 30 seconds.", [["session_seconds", "min", 30]]],
    ["A level always lasts 30 seconds.", [["session_seconds", "eq", 30]]],
    ["Each level has exactly 3 coins and lasts 60 seconds.", [["session_seconds", "max", 60]]],
    ["A round is precisely set to 30 seconds.", [["session_seconds", "eq", 30]]],
  ])("%s", (text, claims) => {
    expect(read(text)).toEqual(claims);
  });
});

describe("extractNumericClaims — a frame rate with a fraction or a range", () => {
  it.each([
    ["Hold 59.94 fps on a console.", [["min", 59.94]]],
    ["Target 30-60 fps.", [["min", 30]]],
    ["Target 30–60 FPS.", [["min", 30]]],
    ["Run between 30 and 60 fps.", [["min", 30]]],
    ["30 ile 60 fps arasında çalışmalı.", [["min", 30]]],
    ["Cap it at no more than 30-60 fps.", [["max", 60]]],
    ["Stage 12 - 60 fps.", [["min", 60]]],
    ["iPhone 12 – 60 fps.", [["min", 60]]],
    ["Windows 11 - 60 fps.", [["min", 60]]],
  ])("%s", (text, claims) => {
    expect(extractNumericClaims(text).claims.map((c) => [c.comparator, c.value])).toEqual(claims);
  });
});

describe("extractNumericClaims — a duration or a level's own parts are not the level count", () => {
  it.each([
    ["There are 40 levels. Matches are 90 second rounds.", [40]],
    ["Each level contains 5 waves.", []],
    ["Each match is 3 rounds.", []],
    ["Expect 6 waves per level.", []],
    ["A level has 4 puzzles.", []],
    ["There are 40 levels and 90 waves.", [40]],
    ["Survive 30 waves.", [30]],
    ["The game has 40 puzzles.", [40]],
    ["A match-3 with a level editor and 200 puzzles.", [200]],
    ["Each level is hand-crafted, and the game ships 50 puzzles.", [50]],
    ["Every level is unique and the game ships 50 puzzles.", [50]],
    ["The game ships 30 rounds. A tutorial teaches the basics in 2 stages.", [30]],
    ["The game has 100 waves. The demo includes 2 levels.", [100]],
    ["The demo includes 2 levels.", [2]],
    ["After the tutorial, 40 levels follow. Survive 90 waves.", [40]],
    ["There is a tutorial and 40 levels, with 90 waves.", [40]],
    ["Each level of the game has 5 waves.", []],
  ])("%s", (text, counts) => {
    expect(extractNumericClaims(text).claims.filter((c) => c.kind === "level_count").map((c) => c.value)).toEqual(counts);
  });
});

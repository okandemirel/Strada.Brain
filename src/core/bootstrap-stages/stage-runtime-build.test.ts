/**
 * The build tool's fenced JSON verdict → the campaign's build evidence.
 * A missing or broken verdict is `ran: false` — disclosed, never a pass.
 */
import { describe, expect, it } from "vitest";
import { chmodSync, mkdtempSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { receiptOfFailure } from "../../campaign/producer-failure.js";
import type { AcceptanceSuiteRunner } from "../../campaign/scope-types.js";
import { parsePlayerBuildOutput, buildEvidenceFromToolResult, makeRunPlayer, makeRunPlaymodeSuite, makeVerifyCompile, makeGuardianPlay, makeCampaignMessenger, extractReceipt, looksLikePlayer } from "./stage-runtime.js";
import { HubChannel } from "../../channels/hub/hub-channel.js";
import type { IChannelAdapter } from "../../channels/channel.interface.js";

const artifactDir = mkdtempSync(join(tmpdir(), "build-artifact-"));
// A REAL StandaloneOSX artifact: .app is a bundle DIRECTORY holding Contents,
// and the bundle holds an actual binary. The fixture used to be a 6-byte file,
// which is exactly what an empty file named Game.app is — and the gate passed
// it (Codex 2026-09-11 E#2); then it became a bundle whose only content was a
// 6-byte file, which is what an empty bundle is (G#3).
const realArtifact = join(artifactDir, "Game.app");
mkdirSync(join(realArtifact, "Contents", "MacOS"), { recursive: true });
// A bundle is its BINARY: Contents holding only data was accepted (O#8). The
// binary starts with a 64-bit Mach-O header, which is what a Windows host
// (no execute bit) judges it by.
const machO = Buffer.alloc(64 * 1024, 7);
machO.writeUInt32BE(0xcffaedfe, 0);
writeFileSync(join(realArtifact, "Contents", "MacOS", "Game"), machO);
chmodSync(join(realArtifact, "Contents", "MacOS", "Game"), 0o755);

const built =
  "PLAYER BUILT (StandaloneOSX).\nTarget StandaloneOSX; 2 scene(s): Assets/Scenes/Orchard.unity, Assets/Scenes/Cellar.unity; 118 s; 3 warning(s); 0 error(s).\n" +
  "Artifact: /p/Builds/StandaloneOSX/Game.app — 83.9 MB on disk.\n\n```json\n" +
  JSON.stringify({
    ok: true, reasons: [],
    result: { built: true, exitCode: 0, target: "StandaloneOSX", outputPath: realArtifact, sizeBytes: 88_000_000, durationMs: 118_000, warnings: 3, scenes: ["a", "b"], errors: [] },
    artifact: { path: realArtifact, exists: true, sizeBytes: 88_000_000 },
    measuredAt: "2026-09-10T13:00:00.000Z",
  }) + "\n```";

describe("buildEvidenceFromToolResult — the tool's outer failure is not a build (audit 09.1)", () => {
  it("an isError result with an ok-shaped verdict and a real artifact is NOT ok", () => {
    const dir = mkdtempSync(join(tmpdir(), "build-evidence-"));
    // A bare executable: no extension, > 1 MB, executable bit set, and the
    // ELF magic a Windows host (no execute bit) judges it by.
    const artifact = join(dir, "Game");
    const binary = Buffer.alloc(2 * 1024 * 1024, 1);
    binary.write("\u007fELF", 0, "latin1");
    writeFileSync(artifact, binary);
    chmodSync(artifact, 0o755);
    const content =
      "Build crashed after writing the artifact\n\n```json\n" +
      JSON.stringify({ ok: true, artifact: { path: artifact, exists: true, sizeBytes: 2 * 1024 * 1024 }, result: { target: "StandaloneLinux64" } }) +
      "\n```";
    const green = buildEvidenceFromToolResult({ content, isError: false });
    expect(green.ran).toBe(true);
    expect(green.ok).toBe(true);
    const failed = buildEvidenceFromToolResult({ content, isError: true });
    expect(failed.ran).toBe(true);
    expect(failed.ok).toBe(false);
    expect((failed.reasons ?? []).join(" ")).toContain("the build tool reported an error");
    expect((failed.reasons ?? []).join(" ")).toContain("crashed after writing");
  });
});

describe("makeRunPlaymodeSuite — the campaign's own whole-suite run (CMP-8)", () => {
  it("runs the suite unfiltered under the ticket's run id, returns the receipt, and a red suite is an answer", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const receipt = JSON.stringify({ schemaVersion: 1, runId: "r1", kind: "playmode-suite", medium: "editor" });
    const registry = {
      getAvailableToolNames: () => ["unity_playmode_verify"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        asked.push(input);
        return { content: `PlayMode verification FAILED: 1 of 42 tests failed\n\n\`\`\`strada-evidence\n${receipt}\n\`\`\``, isError: true };
      },
    };
    const out = await makeRunPlaymodeSuite(registry)("/p", "r1");
    expect(asked).toEqual([{ evidenceRunId: "r1" }]);
    expect(out.receipt).toBe(receipt);
    expect(out.detail).toContain("FAILED");
    await expect(makeRunPlaymodeSuite({ getAvailableToolNames: () => [], execute: async () => ({}) })("/p", "r1")).rejects.toThrow(/not registered/);
  });
});

describe("makeRunPlaymodeSuite — the scope gate's filtered acceptance batch", () => {
  const recording = (content: string, isError = false) => {
    const asked: Array<Record<string, unknown>> = [];
    return {
      asked,
      registry: {
        getAvailableToolNames: () => ["unity_playmode_verify"],
        execute: async (_name: string, input: Record<string, unknown>) => {
          asked.push(input);
          return { content, isError };
        },
      },
    };
  };

  it("forwards the exact test names and the category to unity_playmode_verify, beside the run id", async () => {
    const { asked, registry } = recording("PlayMode verification passed: 2 of 2 tests passed (filter: …)");
    const filter = "Strada.Acceptance.M1.Acceptance_M1.R1_abc123;Strada.Acceptance.M1.Acceptance_M1.R2_def456";
    // It is the campaign's acceptance runner, exactly as the gate types it.
    const runner: AcceptanceSuiteRunner = makeRunPlaymodeSuite(registry);
    await runner("/p", "r2", { testFilter: filter, categories: "StradaAcceptance" });
    expect(asked).toEqual([{ evidenceRunId: "r2", testFilter: filter, categories: "StradaAcceptance" }]);
  });

  it("a blank filter is no filter: the call stays the whole-suite call the existing callers make", async () => {
    const { asked, registry } = recording("ok");
    await makeRunPlaymodeSuite(registry)("/p", "r3", { testFilter: "  ", categories: "" });
    await makeRunPlaymodeSuite(registry)("/p", "r4", {});
    expect(asked).toEqual([{ evidenceRunId: "r3" }, { evidenceRunId: "r4" }]);
  });

  it("returns the tool's whole output, capped at 20k characters, so `error CS` lines and failure messages can be read", async () => {
    const long = `Assets/StradaAcceptance/M1/Acceptance_M1.cs(12,5): error CS0246: The type 'Foo' could not be found\n${"x".repeat(30_000)}`;
    const { registry } = recording(long, true);
    const out = await makeRunPlaymodeSuite(registry)("/p", "r5", { testFilter: "Strada.Acceptance.M1.Acceptance_M1.R1_abc123" });
    expect(out.content?.length).toBe(20_000);
    expect(out.content === long.slice(0, 20_000)).toBe(true);
    expect(out.content?.split("\n")[0]).toContain("error CS0246");
    // The short detail an error carries is unchanged.
    expect(out.detail).toBe(long.slice(0, 300));
    const green = await makeRunPlaymodeSuite(recording("PlayMode verification passed: 1 of 1 tests passed").registry)("/p", "r6");
    expect(green.content).toBe("PlayMode verification passed: 1 of 1 tests passed");
    expect(green.detail).toBeUndefined();
  });
});

describe("makeRunPlayer — the tool's own failure reaches the caller (Codex 2026-09-11 D#6)", () => {
  const registry = (result: { content?: unknown; isError?: boolean }, names = ["unity_run_player"]) => ({
    getAvailableToolNames: () => names,
    execute: async () => result,
  });

  it("forwards the document's allowances, including whether an outcome is required (Codex 2026-09-13 AG#3)", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const recording = {
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        asked.push(input);
        return { content: "PLAYER PLAY-THROUGH OK" };
      },
    };
    await makeRunPlayer(recording)("/p", "/p/Game.app", { sessions: "all", maxActions: 80, deadlineSeconds: 150, outcomeRequired: true });
    expect(asked[0]).toMatchObject({ artifactPath: "/p/Game.app", sessions: "all", maxActions: 80, deadlineSeconds: 150, outcomeRequired: true });
    // A document that requires no outcome says nothing, and the producer's
    // own default stands.
    await makeRunPlayer(recording)("/p", "/p/Game.app", { sessions: "all" });
    expect(asked[1]).not.toHaveProperty("outcomeRequired");
  });

  it("throws what an unsupported host said, and stays silent on success", async () => {
    await expect(makeRunPlayer(registry({ content: "unsupported artifact on this host", isError: true }))("/p", "/p/Game.apk"))
      .rejects.toThrow(/unsupported artifact on this host/);
    // A run that said nothing about evidence returns no receipt — and says
    // nothing else either.
    await expect(makeRunPlayer(registry({ content: "PLAYER PLAY-THROUGH OK" }))("/p", "/p/Game.app")).resolves.toEqual({});
    await expect(makeRunPlayer(registry({}, []))("/p", "/p/Game.app")).rejects.toThrow(/not registered/);
  });
});

/**
 * THE RUN A DISPATCH ANSWERS FOR reaches the player, and its receipt comes
 * back.
 *
 * The play-through path was never given the run id, so the producer stamped
 * no receipt and a correct player run could not be admitted at all (Codex
 * 2026-09-13 AH#6).
 */
describe("makeRunPlayer carries the evidence dispatch both ways", () => {
  it("passes the run id and the platform label, and returns the receipt verbatim", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const record = '{"schemaVersion":1,"runId":"run-7","kind":"playthrough","medium":"player"}';
    const runPlayer = makeRunPlayer({
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        asked.push(input);
        return { content: `PLAY-THROUGH OK\n\n\`\`\`strada-evidence\n${record}\n\`\`\`` };
      },
    } as never);

    const played = await runPlayer("/p", "/p/Game.app", undefined, { runId: "run-7", target: "StandaloneOSX" });
    expect(asked[0]).toMatchObject({ evidenceRunId: "run-7", evidenceTarget: "StandaloneOSX" });
    // VERBATIM: the receiver hashes the bytes it validates.
    expect(played.receipt).toBe(record);

    // A dispatch with no platform label asks for none.
    await runPlayer("/p", "/p/Game.app", undefined, { runId: "run-8" });
    expect(asked[1]).not.toHaveProperty("evidenceTarget");
    expect(asked[1]).toMatchObject({ evidenceRunId: "run-8" });
  });

  it("a FAILED run keeps the receipt that explains it (Codex 2026-09-13 AI#11)", async () => {
    // A player killed at its deadline measures exactly that and says so; the
    // adapter threw the failure and dropped the receipt, so the ledger
    // recorded "no receipt came back" about a run that had explained itself.
    const record = '{"schemaVersion":1,"runId":"run-slow","kind":"playthrough","medium":"player",'
      + '"execution":{"completed":false,"exitCode":-1,"timedOut":true}}';
    const runPlayer = makeRunPlayer({
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async () => ({ content: `Player: Game.app; exit -1\n\n\`\`\`strada-evidence\n${record}\n\`\`\``, isError: true }),
    } as never);

    // The failure still propagates — nothing here makes a killed run look good.
    const failure = await runPlayer("/p", "/p/Game.app", undefined, { runId: "run-slow" }).catch((err: unknown) => err);
    expect(failure).toBeInstanceOf(Error);
    expect(String((failure as Error).message)).toContain("exit -1");
    expect(receiptOfFailure(failure)).toBe(record);
    // A failure with no receipt carries none rather than an empty string.
    const bare = await makeRunPlayer({
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async () => ({ content: "Error: not a player this machine can run", isError: true }),
    } as never)("/p", "/p/Game.apk", undefined, { runId: "run-x" }).catch((err: unknown) => err);
    expect(receiptOfFailure(bare)).toBeUndefined();
  });

  it("a report with no receipt in it answers with none rather than an empty one", async () => {
    const runPlayer = makeRunPlayer({
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async () => ({ content: "PLAY-THROUGH OK" }),
    } as never);
    expect(await runPlayer("/p", "/p/Game.app", undefined, { runId: "run-9" })).toEqual({});
  });
});

/**
 * THE COMPILE DISPATCH ANSWERS FOR ITS RUN TOO (Codex 2026-09-13 AI, the
 * compile row): it took no run id and returned no receipt, so the compile
 * behind every delivery was a file a worker could have written.
 */
describe("makeVerifyCompile carries the evidence dispatch both ways", () => {
  it("passes the run id and returns the receipt the producer put in its report", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const record = '{"schemaVersion":1,"runId":"run-c1","kind":"compile","medium":"editor","execution":{"completed":true,"exitCode":null,"timedOut":false}}';
    const verify = makeVerifyCompile({
      getAvailableToolNames: () => ["unity_verify_change"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        asked.push(input);
        return { content: JSON.stringify({ status: "passed", summary: { compileErrors: 0 }, receipt: record }) };
      },
    } as never);

    const verdict = await verify("/p", "run-c1");
    expect(asked[0]).toMatchObject({ evidenceRunId: "run-c1" });
    expect(verdict).toMatchObject({ ok: true, ran: true, errors: 0 });
    // VERBATIM: the receiver hashes these bytes.
    expect(verdict.receipt).toBe(record);
  });

  it("carries the receipt of a compile that FAILED, and of one whose tool errored", async () => {
    const record = (exitCode: number | null) =>
      `{"schemaVersion":1,"runId":"r","kind":"compile","medium":"compiler","execution":{"completed":${exitCode !== null},"exitCode":${exitCode},"timedOut":false}}`;
    const failing = makeVerifyCompile({
      getAvailableToolNames: () => ["unity_verify_change"],
      execute: async () => ({
        content: JSON.stringify({ status: "failed", summary: { compileErrors: 3 }, receipt: record(1) }),
        isError: true,
      }),
    } as never);
    const failed = await failing("/p", "r");
    expect(failed).toMatchObject({ ok: false, ran: true, errors: 3 });
    expect(failed.receipt).toBe(record(1));

    // A killed compile: no exit code to state, and the verdict is "not run".
    const killed = makeVerifyCompile({
      getAvailableToolNames: () => ["unity_verify_change"],
      execute: async () => ({ content: JSON.stringify({ status: "failed", summary: { compileErrors: 0 }, receipt: record(null) }) }),
    } as never);
    const unmeasured = await killed("/p", "r");
    expect(unmeasured).toMatchObject({ ok: false, ran: false });
    expect(unmeasured.receipt).toBe(record(null));
  });

  it("says nothing about evidence when no run was issued", async () => {
    const asked: Array<Record<string, unknown>> = [];
    const verify = makeVerifyCompile({
      getAvailableToolNames: () => ["unity_verify_change"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        asked.push(input);
        return { content: JSON.stringify({ status: "passed", summary: { compileErrors: 0 } }) };
      },
    } as never);
    const verdict = await verify("/p");
    expect(asked[0]).toEqual({});
    expect(verdict.receipt).toBeUndefined();
  });
});

describe("extractReceipt reads a fence or a field", () => {
  it("prefers the fence, falls back to the field, and invents nothing", () => {
    const record = '{"schemaVersion":1,"runId":"r"}';
    expect(extractReceipt("report\n\n```strada-evidence\n" + record + "\n```")).toBe(record);
    expect(extractReceipt(JSON.stringify({ status: "passed", receipt: record }))).toBe(record);
    expect(extractReceipt(JSON.stringify({ status: "passed" }))).toBeUndefined();
    expect(extractReceipt(JSON.stringify({ status: "passed", receipt: "   " }))).toBeUndefined();
    expect(extractReceipt(JSON.stringify({ status: "passed", receipt: { schemaVersion: 1 } }))).toBeUndefined();
    expect(extractReceipt("not a report at all")).toBeUndefined();
    expect(extractReceipt("[1,2,3]")).toBeUndefined();
  });
});

describe("parsePlayerBuildOutput", () => {
  it("an existing file that is NOT a player build does not authenticate it (Codex 2026-09-11 D#12)", () => {
    const notAPlayer = join(artifactDir, "package.json");
    writeFileSync(notAPlayer, "{}");
    const claimed = "PLAYER BUILT.\n\n```json\n" + JSON.stringify({ ok: true, reasons: [], artifact: { path: notAPlayer, exists: true } }) + "\n```";
    const parsed = parsePlayerBuildOutput(claimed);
    expect(parsed).toMatchObject({ ran: true, ok: false });
    expect(parsed.reasons?.join(" ")).toContain("not a player artifact");
    // A WebGL folder is a player build — one with a build in it. A six-byte
    // index.html beside nothing else is a page, not a game (Codex G#3).
    const webgl = join(artifactDir, "WebGL");
    mkdirSync(join(webgl, "Build"), { recursive: true });
    writeFileSync(join(webgl, "index.html"), "<html>");
    writeFileSync(join(webgl, "Build", "game.data"), Buffer.alloc(256 * 1024, 3));
    // …and the page has to load the build beside it (L#17).
    expect(looksLikePlayer(webgl)).toBe(false);
    writeFileSync(join(webgl, "index.html"), `<html><script src="Build/game.loader.js"></script></html>`);
    expect(looksLikePlayer(webgl)).toBe(true);
    expect(looksLikePlayer(notAPlayer)).toBe(false);
  });

  it("a claimed artifact that is NOT on disk is not a successful build (Codex 2026-09-11 C#12)", () => {
    const claimed = "PLAYER BUILT.\n\n```json\n" + JSON.stringify({ ok: true, reasons: [], artifact: { path: "/does/not/exist/Game.app", exists: true } }) + "\n```";
    const parsed = parsePlayerBuildOutput(claimed);
    expect(parsed).toMatchObject({ ran: true, ok: false });
    expect(parsed.reasons?.join(" ")).toContain("is not on disk");
  });

  it("ok WITHOUT an artifact on disk is not a successful build (Codex 2026-09-11 B#3)", () => {
    const noArtifact = "PLAYER BUILT.\n\n```json\n" + JSON.stringify({ ok: true, reasons: [], artifact: { exists: false } }) + "\n```";
    const parsed = parsePlayerBuildOutput(noArtifact);
    expect(parsed).toMatchObject({ ran: true, ok: false });
    expect(parsed.reasons?.join(" ")).toContain("named no artifact");
    expect(parsed.artifactPath).toBeUndefined();
  });

  it("a built player: ran, ok, artifact path and size, target, duration, scene count", () => {
    expect(parsePlayerBuildOutput(built)).toEqual({
      ran: true, ok: true, reasons: [], target: "StandaloneOSX", durationMs: 118_000, scenes: 2, builderExitCode: 0,
      artifactPath: realArtifact, sizeBytes: 88_000_000,
      detail: "PLAYER BUILT (StandaloneOSX).", measuredAt: "2026-09-10T13:00:00.000Z",
    });
  });

  it("a failed build keeps its reasons and names no artifact; an artifact that does not exist is not one", () => {
    const failed = "PLAYER BUILD FAILED.\n```json\n" + JSON.stringify({ ok: false, reasons: ["build failed with exit code 21"], result: { target: "Android", scenes: [], durationMs: 5 }, artifact: { path: "/p/x.apk", exists: false, sizeBytes: 0 } }) + "\n```";
    expect(parsePlayerBuildOutput(failed)).toMatchObject({ ran: true, ok: false, reasons: ["build failed with exit code 21"], target: "Android" });
    expect(parsePlayerBuildOutput(failed).artifactPath).toBeUndefined();
  });

  it("no verdict, or a broken one, is NOT MEASURED with the first line as the reason", () => {
    expect(parsePlayerBuildOutput("Unity crashed before the builder ran\nmore")).toEqual({ ran: false, detail: "Unity crashed before the builder ran" });
    expect(parsePlayerBuildOutput("")).toEqual({ ran: false, detail: "the build tool returned no verdict" });
    expect(parsePlayerBuildOutput("x\n```json\n{not json\n```")).toEqual({ ran: false, detail: "the build tool's verdict was not valid JSON" });
  });
});

describe("a named player artifact must BE one (Codex 2026-09-11 E#2, G#3)", () => {
  // A real container ends with its central directory; "PK\u0003\u0004" and
  // padding is a first-bytes costume (Codex 2026-09-11 L#17).
  const zip = (bytes: number): Buffer => {
    const local = Buffer.concat([Buffer.from("PK\u0003\u0004", "latin1"), Buffer.alloc(bytes, 9)]);
    const central = Buffer.concat([Buffer.from("PK\u0001\u0002", "latin1"), Buffer.alloc(42)]);
    const eocd = Buffer.alloc(22);
    eocd.write("PK\u0005\u0006", 0, "latin1");
    eocd.writeUInt16LE(1, 8);  // entries on this disk
    eocd.writeUInt16LE(1, 10); // entries in total
    eocd.writeUInt32LE(central.length, 12);
    eocd.writeUInt32LE(local.length, 16); // where the central directory starts
    return Buffer.concat([local, central, eocd]);
  };
  /** An ELF header shape: class, endianness, e_type EXEC and a machine. */
  const elf = (payload: Buffer): Buffer => {
    const head = Buffer.alloc(64);
    head[0] = 0x7f; head.write("ELF", 1, "latin1");
    head[4] = 2; head[5] = 1; head[6] = 1;
    head.writeUInt16LE(2, 16); // e_type = ET_EXEC
    head.writeUInt16LE(0x3e, 18); // e_machine = x86-64
    return Buffer.concat([head, payload]);
  };

  it("rejects a name, a size and a padded file; accepts a real package", () => {
    const empty = join(artifactDir, "empty.app");
    writeFileSync(empty, "");
    expect(looksLikePlayer(empty)).toBe(false);

    // Big enough, and nothing but padding: no package header.
    const padded = join(artifactDir, "Padded.apk");
    writeFileSync(padded, "x".repeat(131_072));
    expect(looksLikePlayer(padded)).toBe(false);

    // A real ZIP container, but too small to be a game.
    const tinyApk = join(artifactDir, "tiny.apk");
    writeFileSync(tinyApk, zip(1024));
    expect(looksLikePlayer(tinyApk)).toBe(false);

    // A real, plausible package.
    const realApk = join(artifactDir, "real.apk");
    writeFileSync(realApk, zip(256 * 1024));
    expect(looksLikePlayer(realApk)).toBe(true);

    // A LINUX player is an ELF binary, and the macOS branch used to demand
    // Mach-O of it — refusing a perfectly good build (Codex 2026-09-11 I#15).
    const linux = join(artifactDir, "Game.x86_64");
    // 0x7f "ELF", the 64-bit class byte, and the executable bit: a header
    // shape, not four magic bytes (Codex 2026-09-11 K#12).
    writeFileSync(linux, elf(Buffer.alloc(256 * 1024, 1)));
    chmodSync(linux, 0o755);
    expect(looksLikePlayer(linux)).toBe(true);
    // …a well-formed header with no execute permission is not a player — the
    // POSIX rule, stated as one (a Windows file has no execute bit to read).
    chmodSync(linux, 0o644);
    expect(looksLikePlayer(linux, "linux")).toBe(false);
    chmodSync(linux, 0o755);
    // …and neither is one whose class byte is nonsense.
    const badClass = join(artifactDir, "BadClass.x86_64");
    const wrongClass = elf(Buffer.alloc(256 * 1024, 1)); wrongClass[4] = 9;
    writeFileSync(badClass, wrongClass);
    chmodSync(badClass, 0o755);
    expect(looksLikePlayer(badClass)).toBe(false);
    const notElf = join(artifactDir, "Fake.x86_64");
    writeFileSync(notElf, Buffer.alloc(256 * 1024, 0x41));
    expect(looksLikePlayer(notElf)).toBe(false);
  });

  it("on Windows, where no file has an execute bit, judges a Linux or macOS player by its header", () => {
    // A Unity project on Windows can build Linux and macOS players; every
    // one of them was refused because stat reports 0o666 there.
    const linux = join(artifactDir, "WinBuilt.x86_64");
    writeFileSync(linux, elf(Buffer.alloc(256 * 1024, 1)));
    chmodSync(linux, 0o644);
    expect(looksLikePlayer(linux, "win32")).toBe(true);

    const bundle = join(artifactDir, "WinBuilt.app");
    mkdirSync(join(bundle, "Contents", "MacOS"), { recursive: true });
    const binary = Buffer.alloc(64 * 1024, 7);
    binary.writeUInt32BE(0xcffaedfe, 0);
    writeFileSync(join(bundle, "Contents", "MacOS", "Game"), binary);
    chmodSync(join(bundle, "Contents", "MacOS", "Game"), 0o644);
    expect(looksLikePlayer(bundle, "win32")).toBe(true);

    const bare = join(artifactDir, "WinBuiltGame");
    writeFileSync(bare, elf(Buffer.alloc(2 * 1024 * 1024, 1)));
    chmodSync(bare, 0o644);
    expect(looksLikePlayer(bare, "win32")).toBe(true);

    // …and the header is what stands in for the bit: padding is still not a binary.
    const padded = join(artifactDir, "PaddedBundle.app");
    mkdirSync(join(padded, "Contents", "MacOS"), { recursive: true });
    writeFileSync(join(padded, "Contents", "MacOS", "padding.bin"), Buffer.alloc(64 * 1024, 7));
    expect(looksLikePlayer(padded, "win32")).toBe(false);
    const noHeader = join(artifactDir, "PaddedGame");
    writeFileSync(noHeader, Buffer.alloc(2 * 1024 * 1024, 1));
    expect(looksLikePlayer(noHeader, "win32")).toBe(false);
  });

  it("rejects an EMPTY bundle and accepts one with a binary in it", () => {
    // The directory names are right and there is nothing inside anywhere.
    const hollow = join(artifactDir, "Hollow.app");
    mkdirSync(join(hollow, "Contents", "MacOS"), { recursive: true });
    expect(looksLikePlayer(hollow)).toBe(false);
    // A plist alone is metadata, not a player.
    writeFileSync(join(hollow, "Contents", "Info.plist"), "<plist/>");
    expect(looksLikePlayer(hollow)).toBe(false);
    // The bundle with a real binary in it is a player.
    expect(looksLikePlayer(realArtifact)).toBe(true);
    // A WEB BUILD IS ITS DATA: a padded index.html with no Build folder is a
    // page, not a game (Codex 2026-09-11 I#15).
    const webgl = join(artifactDir, "WebGL2");
    mkdirSync(webgl, { recursive: true });
    writeFileSync(join(webgl, "index.html"), `<html><script src="Build/game.loader.js"></script>${"<!-- pad -->".repeat(1000)}</html>`);
    expect(looksLikePlayer(webgl)).toBe(false);
    mkdirSync(join(webgl, "Build"), { recursive: true });
    writeFileSync(join(webgl, "Build", "game.data"), Buffer.alloc(256 * 1024, 5));
    expect(looksLikePlayer(webgl)).toBe(true);
  });
});

describe("a build folder must hold a build (Codex 2026-09-11 J#23)", () => {
  it("rejects an empty Build/ beside a padded page, and a near-miss ELF header", () => {
    const web = join(artifactDir, "WebGL3");
    mkdirSync(join(web, "Build"), { recursive: true });
    writeFileSync(join(web, "index.html"), `<html><script src="Build/game.loader.js"></script>${"<!-- pad -->".repeat(1000)}</html>`);
    // The payload has to be INSIDE the build directory.
    expect(looksLikePlayer(web)).toBe(false);
    writeFileSync(join(web, "Build", "game.data"), Buffer.alloc(256 * 1024, 2));
    expect(looksLikePlayer(web)).toBe(true);

    // "AELF" is not an ELF header.
    const nearMiss = join(artifactDir, "NearMiss.x86_64");
    writeFileSync(nearMiss, Buffer.concat([Buffer.from("AELF", "latin1"), Buffer.alloc(256 * 1024, 1)]));
    expect(looksLikePlayer(nearMiss)).toBe(false);
  });
});

describe("a build folder holding only a log is not a build (Codex 2026-09-11 K#12)", () => {
  it("wants the page and the data, not one of them", () => {
    const logOnly = join(artifactDir, "WebGL4");
    mkdirSync(join(logOnly, "Build"), { recursive: true });
    writeFileSync(join(logOnly, "index.html"), `<html><script src="Build/game.loader.js"></script>${"<!-- pad -->".repeat(1000)}</html>`);
    writeFileSync(join(logOnly, "Build", "build.log"), "A".repeat(4096));
    expect(looksLikePlayer(logOnly)).toBe(false);

    // Data with no page at all is not something anyone can open.
    const dataOnly = join(artifactDir, "WebGL5");
    mkdirSync(join(dataOnly, "Build"), { recursive: true });
    writeFileSync(join(dataOnly, "Build", "game.data"), Buffer.alloc(256 * 1024, 4));
    expect(looksLikePlayer(dataOnly)).toBe(false);

    // Both: a build.
    // A PAGE THAT LOADS NOTHING is not a web build: "<html>a WebGL build</html>"
    // beside 4 KB of zeros passed as a delivered game (Codex 2026-09-11 L#17).
    writeFileSync(join(dataOnly, "index.html"), "<html>a WebGL build</html>");
    expect(looksLikePlayer(dataOnly)).toBe(false);
    writeFileSync(join(dataOnly, "index.html"), `<html><script src="Build/game.loader.js"></script></html>`);
    expect(looksLikePlayer(dataOnly)).toBe(true);
  });
});

describe("magic bytes are a costume, not a player (Codex 2026-09-11 L#17, L#18)", () => {
  const elfHeader = (): Buffer => {
    const head = Buffer.alloc(64);
    head[0] = 0x7f; head.write("ELF", 1, "latin1");
    head[4] = 2; head[5] = 1; head[6] = 1;
    head.writeUInt16LE(2, 16);
    head.writeUInt16LE(0x3e, 18);
    return head;
  };

  it("refuses five magic bytes followed by 65 531 zeros", () => {
    // Exactly the artifact that reached `done`: the magic, the class byte,
    // the executable bit, and nothing else in the file at all.
    const fake = join(artifactDir, "FakeElf.x86_64");
    writeFileSync(fake, Buffer.concat([Buffer.from([0x7f]), Buffer.from("ELF", "latin1"), Buffer.from([2]), Buffer.alloc(65_536 - 5)]));
    chmodSync(fake, 0o755);
    expect(looksLikePlayer(fake)).toBe(false);

    // …an ELF header shape with no content behind it is still not a player.
    const hollow = join(artifactDir, "Hollow.x86_64");
    writeFileSync(hollow, Buffer.concat([elfHeader(), Buffer.alloc(2 * 1024 * 1024)]));
    chmodSync(hollow, 0o755);
    expect(looksLikePlayer(hollow)).toBe(false);

    // …and a header that declares no executable type is not one either.
    const notExec = join(artifactDir, "NotExec.x86_64");
    const relocatable = elfHeader(); relocatable.writeUInt16LE(1, 16);
    writeFileSync(notExec, Buffer.concat([relocatable, Buffer.alloc(256 * 1024, 7)]));
    chmodSync(notExec, 0o755);
    expect(looksLikePlayer(notExec)).toBe(false);

    // A ZIP is its central directory, not its first two bytes.
    const costume = join(artifactDir, "Costume.apk");
    writeFileSync(costume, Buffer.concat([Buffer.from("PK\u0003\u0004", "latin1"), Buffer.alloc(256 * 1024, 3)]));
    expect(looksLikePlayer(costume)).toBe(false);

    // An MZ with no PE signature behind it is not a Windows player.
    const mz = join(artifactDir, "Costume.exe");
    writeFileSync(mz, Buffer.concat([Buffer.from("MZ", "latin1"), Buffer.alloc(256 * 1024, 3)]));
    expect(looksLikePlayer(mz)).toBe(false);
    const pe = Buffer.concat([Buffer.from("MZ", "latin1"), Buffer.alloc(256 * 1024, 3)]);
    pe.writeUInt32LE(0x80, 0x3c);
    pe.write("PE\u0000\u0000", 0x80, "latin1");
    writeFileSync(mz, pe);
    expect(looksLikePlayer(mz)).toBe(true);
  });

  it("accepts a web build whose entry page is not called index.html (L#18)", () => {
    // Renaming the entry page does not invalidate its relative references,
    // and refusing it made a perfectly good build undeliverable.
    const web = join(artifactDir, "WebGL6");
    mkdirSync(join(web, "Build"), { recursive: true });
    writeFileSync(join(web, "play.html"), `<html><script src="Build/game.loader.js"></script></html>`);
    writeFileSync(join(web, "Build", "game.data"), Buffer.alloc(256 * 1024, 5));
    expect(looksLikePlayer(web)).toBe(true);
  });
});

describe("a package has to be one, not look like one (Codex 2026-09-11 O#8)", () => {
  it("refuses a zip signature with no directory, a page that loads nothing, and a bundle with no binary", () => {
    // Random bytes that merely CONTAIN the two signatures.
    const costume = join(artifactDir, "Costume2.apk");
    const bytes = Buffer.alloc(256 * 1024, 3);
    bytes.write("PK\u0003\u0004", 0, "latin1");
    bytes.write("PK\u0005\u0006", bytes.length - 40, "latin1");
    writeFileSync(costume, bytes);
    expect(looksLikePlayer(costume)).toBe(false);

    // …a zip whose directory offset is right but holds ZERO entries…
    const empty = join(artifactDir, "Empty.apk");
    const local = Buffer.concat([Buffer.from("PK\u0003\u0004", "latin1"), Buffer.alloc(256 * 1024, 9)]);
    const eocdEmpty = Buffer.alloc(22);
    eocdEmpty.write("PK\u0005\u0006", 0, "latin1");
    eocdEmpty.writeUInt16LE(0, 8);
    eocdEmpty.writeUInt16LE(0, 10);
    const centralRecord = Buffer.concat([Buffer.from("PK\u0001\u0002", "latin1"), Buffer.alloc(42)]);
    eocdEmpty.writeUInt32LE(centralRecord.length, 12);
    eocdEmpty.writeUInt32LE(local.length, 16); // a real record sits here; the count says zero
    writeFileSync(empty, Buffer.concat([local, centralRecord, eocdEmpty]));
    expect(looksLikePlayer(empty)).toBe(false);

    // …and one whose offset points at something that is not a directory.
    const bogus = join(artifactDir, "Bogus.apk");
    const eocdBogus = Buffer.alloc(22);
    eocdBogus.write("PK\u0005\u0006", 0, "latin1");
    eocdBogus.writeUInt16LE(1, 8);
    eocdBogus.writeUInt16LE(1, 10);
    eocdBogus.writeUInt32LE(46, 12);
    eocdBogus.writeUInt32LE(64, 16); // inside the file, but not a PK\u0001\u0002 record
    writeFileSync(bogus, Buffer.concat([local, eocdBogus]));
    expect(looksLikePlayer(bogus)).toBe(false);

    // A page whose script does not exist beside it.
    const dangling = join(artifactDir, "WebGL8");
    mkdirSync(join(dangling, "Build"), { recursive: true });
    writeFileSync(join(dangling, "index.html"), `<html><script src="Loader/game.js"></script></html>`);
    writeFileSync(join(dangling, "Build", "game.data"), Buffer.alloc(256 * 1024, 5));
    expect(looksLikePlayer(dangling)).toBe(false);

    // A page whose script does not exist beside it.
    const web = join(artifactDir, "WebGL7");
    mkdirSync(join(web, "Build"), { recursive: true });
    writeFileSync(join(web, "index.html"), `<html><script>console.log('hello')</script></html>`);
    writeFileSync(join(web, "Build", "game.data"), Buffer.alloc(4096));
    expect(looksLikePlayer(web)).toBe(false);
    // …and the same page once the file it names is really there.
    writeFileSync(join(web, "index.html"), `<html><script src="Build/game.loader.js"></script></html>`);
    writeFileSync(join(web, "Build", "game.loader.js"), Buffer.alloc(8 * 1024, 1));
    writeFileSync(join(web, "Build", "game.data"), Buffer.alloc(256 * 1024, 5));
    expect(looksLikePlayer(web)).toBe(true);

    // A bundle whose Contents holds data but no executable.
    const hollow = join(artifactDir, "Padding.app");
    mkdirSync(join(hollow, "Contents", "MacOS"), { recursive: true });
    writeFileSync(join(hollow, "Contents", "padding.bin"), Buffer.alloc(512 * 1024, 4));
    expect(looksLikePlayer(hollow)).toBe(false);
  });
});

describe("the player run's allowances come from the requirement (Codex 2026-09-12 T#8)", () => {
  it("passes the spec through, and nothing when there is none", async () => {
    // Only the artifact was passed, so every run used the tool's defaults —
    // 45 seconds a session, 60 actions, a 30-second boot — and a game whose
    // document asks for a 90-second round could not be played to its outcome.
    const calls: Array<Record<string, unknown>> = [];
    const registry = {
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async (_name: string, input: Record<string, unknown>) => {
        calls.push(input);
        return { content: "ok" };
      },
    };

    await makeRunPlayer(registry as never)("/p", "/p/Game.app", {
      sessions: "all", deadlineSeconds: 150, bootDeadlineSeconds: 60, maxActions: 200,
    });
    expect(calls[0]).toMatchObject({
      artifactPath: "/p/Game.app", sessions: "all", deadlineSeconds: 150, bootDeadlineSeconds: 60, maxActions: 200,
    });

    await makeRunPlayer(registry as never)("/p", "/p/Game.app");
    expect(Object.keys(calls[1]!)).toEqual(["artifactPath"]);
  });
});

describe("the compile gate answers from the compiler, not from silence (Codex 2026-09-12 R#5)", () => {
  const registry = (result: { content?: unknown; isError?: boolean }) => ({
    getAvailableToolNames: () => ["unity_verify_change"],
    execute: async () => result,
  });

  it("an errored tool is NOT MEASURED, never a zero-error compile", async () => {
    // Executed by the reviewer: {isError:true, content:"Unity Editor
    // executable not found"} and a timeout both returned {ok:true, ran:true}.
    expect(await makeVerifyCompile(registry({ isError: true, content: "Unity Editor executable not found" }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
    expect(await makeVerifyCompile(registry({ isError: true, content: "Operation timed out" }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
    // …including one whose text still carries a green-looking number from an
    // earlier run: the tool said it failed, and that outranks the text.
    expect(await makeVerifyCompile(registry({ isError: true, content: '{"compileErrors": 0, "exitCode": 0}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
    // BUT a COMPLETED compile that found errors is an answer, not a silence:
    // MCP sets isError for real compile errors, and reading the flag first
    // turned a counted failure into "not run" — which the non-final gate does
    // not treat as broken at all (Codex 2026-09-12 S#2).
    expect(await makeVerifyCompile(registry({ isError: true, content: '{"status":"failed","compileErrors": 5}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: true, errors: 5 });
  });

  it("a zero from a compile that has not finished is NOT MEASURED", async () => {
    // {status:"unknown", compileErrors:0, verified:false} passed as a clean
    // compile: the count is only an answer once the compile finished (Codex
    // 2026-09-12 S#2).
    expect(await makeVerifyCompile(registry({ content: '{"status":"unknown","compileErrors":0}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
    expect(await makeVerifyCompile(registry({ content: '{"verified":false,"compileErrors":0,"exitCode":0}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
    expect(await makeVerifyCompile(registry({ content: '{"status":"compiling","compileErrors":0}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
  });

  it("an answer with no verdict in it is NOT MEASURED", async () => {
    expect(await makeVerifyCompile(registry({ content: "the editor is busy; try again later" }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
  });

  it("a counted or stated success is green, and counted errors are red", async () => {
    expect(await makeVerifyCompile(registry({ content: '{"compileErrors": 0, "exitCode": 0}' }) as never)("/p"))
      .toMatchObject({ ok: true, ran: true, errors: 0 });
    expect(await makeVerifyCompile(registry({ content: '{"lastSucceeded": true}' }) as never)("/p"))
      .toMatchObject({ ok: true, ran: true });
    expect(await makeVerifyCompile(registry({ content: '{"compileErrors": 11}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: true, errors: 11 });
    // A "failed" with no counted error says nothing about the code.
    expect(await makeVerifyCompile(registry({ content: '{"status": "failed"}' }) as never)("/p"))
      .toMatchObject({ ok: false, ran: false });
  });
});


/**
 * The producer names the artifact BEFORE its refusal, so three long directory
 * components pushed "is not a player this machine can run" past a 300-
 * character cut — and the campaign, which classifies a foreign artifact by
 * that phrase, saw a missing proof with no cause (Codex 2026-09-12 AB J2.4).
 */
describe("a refusal survives the message length", () => {
  it("carries the producer's whole reason to the caller", async () => {
    const deep = `/p/${"a".repeat(100)}/${"b".repeat(100)}/${"c".repeat(100)}/Game.apk`;
    const refusal =
      `Error: ${deep} is not a player this machine can run ` +
      "(an .apk, WebGL folder or missing executable) — nothing was played.";
    const runPlayer = makeRunPlayer({
      getAvailableToolNames: () => ["unity_run_player"],
      execute: async () => ({ content: refusal, isError: true }),
    } as never);

    await expect(runPlayer("/p", deep)).rejects.toThrow(/is not a player this machine can run/);
  });
});

/**
 * Codex round AF#9, reproduced against the production adapter: a fenced
 * `{"ok":true}` with the tool's error flag set and no session, action or
 * outcome was returned as `{ok: true, ran: true}` — a played game. The
 * guardian then cleared its play obligation and recorded "ok".
 */
describe("makeGuardianPlay — a verdict is a record of play (Codex 2026-09-13 AF#9)", () => {
  const fence = (verdict: unknown): string => `Play-through report\n\n\`\`\`json\n${JSON.stringify(verdict)}\n\`\`\``;
  const registry = (result: { content?: unknown; isError?: boolean }, names = ["unity_playthrough"]) => ({
    getAvailableToolNames: () => names,
    execute: async () => result,
  });

  it("does not accept an empty verdict as a played game", async () => {
    const bare = await makeGuardianPlay(registry({ content: fence({ ok: true }), isError: true }))("/p");
    expect(bare.ran).toBe(false);
    expect(bare.detail).toContain("no record of play");
    // …and `{}` is not a game FAILURE either: nothing was measured, so the
    // rung stays pending instead of provoking repairs.
    const empty = await makeGuardianPlay(registry({ content: fence({}) }))("/p");
    expect(empty.ran).toBe(false);
  });

  it("accepts a record with play in it, and honours the tool's own error flag", async () => {
    const record = { session: 1, actions: 12, outcome: "Won", sessions: [{ index: 1, outcome: "Won", actions: 12 }] };
    const good = await makeGuardianPlay(registry({ content: fence({ ok: true, reasons: [], record }) }))("/p");
    expect(good).toMatchObject({ ok: true, ran: true });

    const flagged = await makeGuardianPlay(registry({ content: fence({ ok: true, reasons: [], record }), isError: true }))("/p");
    expect(flagged).toMatchObject({ ok: false, ran: true });

    const refused = await makeGuardianPlay(registry({ content: fence({ ok: false, reasons: ["session 1 never ended"], record }) }))("/p");
    expect(refused).toMatchObject({ ok: false, ran: true });
    expect(refused.detail).toContain("session 1 never ended");
  });

  it("says the rung was skipped when the tool is not registered", async () => {
    const skipped = await makeGuardianPlay(registry({}, []))("/p");
    expect(skipped).toMatchObject({ ran: false });
    expect(skipped.detail).toContain("not registered");
  });
});

/**
 * The producer's receipt travels VERBATIM: the receiver hashes the bytes it
 * validates, so anything that re-serialises the record breaks the identity it
 * exists to establish (Codex 2026-09-12 AB, AC Job 2).
 */
describe("extractReceipt", () => {
  it("returns the fenced block exactly as the producer wrote it", () => {
    const body = '{"schemaVersion":1,"runId":"r1","kind":"player-build"}';
    expect(extractReceipt(`PLAYER BUILT.\n\n\`\`\`strada-evidence\n${body}\n\`\`\``)).toBe(body);
    // A report with no receipt, and one whose block is empty, carry none.
    expect(extractReceipt("PLAYER BUILT.")).toBeUndefined();
    expect(extractReceipt("\n```strada-evidence\n\n```")).toBeUndefined();
    // The ordinary json verdict block is not a receipt.
    expect(extractReceipt('```json\n{"ok":true}\n```')).toBeUndefined();
  });
});

/**
 * Codex round AG#13: a channel that BUFFERS a frame for the next reconnect
 * resolves exactly like one that sent it, so a delivery report produced while
 * the browser was offline was recorded as reported — and a restart then
 * dropped it unread.
 */
describe("makeCampaignMessenger — queued is not delivered", () => {
  it("throws when the channel only queued the message, and returns when it left", async () => {
    const sent: string[] = [];
    let delivered = true;
    let broadcasts = 0;
    const messenger = makeCampaignMessenger(
      {
        sendMarkdown: async (_chatId: string, markdown: string) => { sent.push(markdown); },
        sendMarkdownDelivered: async (_chatId: string, markdown: string) => { sent.push(markdown); return delivered; },
      },
      () => { broadcasts++; },
    );

    await expect(messenger("chat-1", "Your game is ready.")).resolves.toBeUndefined();
    delivered = false;
    await expect(messenger("chat-1", "Your game is ready.")).rejects.toThrow(/queued for a client that is not connected/);
    // Both attempts reached the channel, and the status broadcast ran either way.
    expect(sent).toHaveLength(2);
    expect(broadcasts).toBe(2);
  });

  // Audit channels#3: "web,telegram" boots a HubChannel, and the hub had no
  // sendMarkdownDelivered, so the messenger fell back to sendMarkdown and a
  // report buffered for an offline browser was recorded as reported.
  it("still says queued when the channel is a hub in front of an offline web member", async () => {
    const member = (name: string, extras: Record<string, unknown> = {}): IChannelAdapter =>
      ({
        name,
        connect: async () => undefined,
        disconnect: async () => undefined,
        isHealthy: () => true,
        onMessage: () => undefined,
        sendText: async () => undefined,
        sendMarkdown: async () => undefined,
        ...extras,
      }) as IChannelAdapter;
    const webChat = "6f9619ff-8b86-d011-b42d-00c04fc964ff";
    const hub = new HubChannel(
      [
        member("web", { claimsChatId: (id: string) => id === webChat, sendMarkdownDelivered: async () => false }),
        member("telegram", { claimsChatId: (id: string) => /^\d+$/.test(id) }),
      ],
      { ownerStore: null },
    );
    const messenger = makeCampaignMessenger(hub, () => undefined);
    await expect(messenger(webChat, "Your game is ready.")).rejects.toThrow(/queued for a client that is not connected/);
  });

  it("uses a channel that cannot tell exactly as before", async () => {
    const sent: string[] = [];
    const messenger = makeCampaignMessenger(
      { sendMarkdown: async (_chatId: string, markdown: string) => { sent.push(markdown); } },
      () => undefined,
    );
    await expect(messenger("chat-1", "Your game is ready.")).resolves.toBeUndefined();
    expect(sent).toEqual(["Your game is ready."]);
  });
});

import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, normalize } from "node:path";
import { DotnetBuildTool, DotnetTestTool, parseBuildOutput, parseTrxReport } from "./dotnet-tools.js";
import { ShellExecTool } from "./shell-exec.js";
import type { ToolContext } from "./tool.interface.js";
import { checkReadOnlyBlock, getReadOnlySystemPrompt } from "../../security/read-only-guard.js";
import { runProcess } from "../../utils/process-runner.js";
import { SelfVerification } from "../autonomy/self-verification.js";

// The "handles dotnet not installed gracefully" tests previously ran the REAL `dotnet` binary:
// on a runner WITH dotnet installed (GitHub ubuntu-latest) that meant an actual `dotnet build`
// whose cold start (NuGet init / workload resolution) could exceed the 30s test timeout — a CI
// flake, and the test wasn't testing what its name claims. Mock the process runner to the
// spawn-failure shape runProcess resolves with when the binary is missing, so the tests are
// hermetic and actually exercise the not-installed path.
vi.mock("../../utils/process-runner.js", () => ({
  runProcess: vi.fn().mockResolvedValue({
    stdout: "",
    stderr: "spawn dotnet ENOENT: command not found",
    exitCode: -1,
    timedOut: false,
    durationMs: 1,
  }),
}));

const ctx: ToolContext = {
  projectPath: "/tmp/test-project",
  workingDirectory: "/tmp/test-project",
  readOnly: false,
};

describe("parseBuildOutput", () => {
  it("parses MSBuild errors", () => {
    const output = `
Build started...
Assets/Scripts/Player.cs(15,10): error CS0246: The type or namespace name 'Foo' could not be found
Assets/Scripts/Enemy.cs(30,5): error CS1002: ; expected
Build FAILED.
`;
    const { errors, warnings } = parseBuildOutput(output);
    expect(errors).toHaveLength(2);
    expect(errors[0]!.file).toBe("Assets/Scripts/Player.cs");
    expect(errors[0]!.line).toBe(15);
    expect(errors[0]!.column).toBe(10);
    expect(errors[0]!.code).toBe("CS0246");
    expect(errors[0]!.severity).toBe("error");
    expect(errors[1]!.code).toBe("CS1002");
  });

  it("parses MSBuild warnings", () => {
    const output = `
Assets/Scripts/Util.cs(5,1): warning CS0168: The variable 'x' is declared but never used
Build succeeded.
`;
    const { errors, warnings } = parseBuildOutput(output);
    expect(errors).toHaveLength(0);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]!.code).toBe("CS0168");
    expect(warnings[0]!.severity).toBe("warning");
  });

  it("handles clean build output", () => {
    const output = `
Build started...
  Restoring packages...
  MyProject -> /output/MyProject.dll

Build succeeded.
    0 Warning(s)
    0 Error(s)
`;
    const { errors, warnings } = parseBuildOutput(output);
    expect(errors).toHaveLength(0);
    expect(warnings).toHaveLength(0);
  });

  it("parses mixed errors and warnings", () => {
    const output = `
Foo.cs(1,1): error CS0001: err1
Foo.cs(2,2): warning CS0002: warn1
Bar.cs(3,3): error CS0003: err2
`;
    const { errors, warnings } = parseBuildOutput(output);
    expect(errors).toHaveLength(2);
    expect(warnings).toHaveLength(1);
  });
});

/**
 * The console parser these replaced read the verdict from text the SDK
 * localizes; its fixtures were English and synthesized ("No SDK was
 * available to capture a live run"). The TRX shapes below follow a report
 * captured from a live run (see FAILING_TRX).
 */
describe("parseTrxReport", () => {
  it("counts error, timeout and aborted results as failures and decodes the message", () => {
    const report = parseTrxReport(
      [
        `<TestRun><Results>`,
        `<UnitTestResult testName="Ns.T.Equal(a: &quot;x&quot;)" outcome="Failed"><Output><ErrorInfo><Message>Assert.Equal() Failure&#xA;Expected: 4 &amp; Actual: 3 &lt;none&gt; &amp;lt;b&amp;gt;</Message></ErrorInfo></Output></UnitTestResult>`,
        `<UnitTestResult testName="Ns.T.Hangs" outcome="Timeout" />`,
        `<UnitTestResult testName="Ns.T.Fine" outcome="Passed" />`,
        `</Results><ResultSummary outcome="Failed">`,
        `<Counters total="4" executed="4" passed="1" failed="1" error="1" timeout="1" aborted="0" notExecuted="0" />`,
        `</ResultSummary></TestRun>`,
      ].join("\n"),
    );
    expect(report).not.toBeNull();
    expect(report!.summary).toEqual({ total: 4, passed: 1, failed: 3, skipped: 0 });
    expect(report!.failures.map((f) => f.name)).toEqual(['Ns.T.Equal(a: "x")', "Ns.T.Hangs"]);
    // Decoded once: text that held a literal "&lt;b&gt;" keeps it.
    expect(report!.failures[0]!.errorMessage).toBe("Assert.Equal() Failure\nExpected: 4 & Actual: 3 <none> &lt;b&gt;");
  });

  it("reads a skipped test as neither passed nor failed", () => {
    expect(parseTrxReport(FAILING_TRX)!.summary).toEqual({ total: 5, passed: 3, failed: 1, skipped: 1 });
  });

  it("returns null, not an empty run, for a report with no summary", () => {
    expect(parseTrxReport(`<TestRun id="x"><Results>`)).toBeNull();
    expect(parseTrxReport("")).toBeNull();
  });
});

describe("dotnet_test's verdict line follows the exit code (TLS-9)", () => {
  it("a run that exited non-zero is not reported as PASSED", async () => {
    vi.mocked(runProcess).mockResolvedValueOnce({
      stdout: "  Game.Tests -> /work/bin/Game.Tests.dll\nTest run for /work/bin/Game.Tests.dll (.NETCoreApp,Version=v8.0)\n",
      stderr: "The active test run was aborted. Reason: Test host process crashed",
      exitCode: 1,
      timedOut: false,
      durationMs: 5,
    });
    const result = await new DotnetTestTool().execute({}, ctx);
    expect(result.isError).toBe(true);
    expect(result.content).toContain("Result: FAILED");
    expect(result.content).not.toContain("Result: PASSED");
  });
});

/**
 * Captured 2026-10-11 from dotnet 10.0.400 (Homebrew) on this machine —
 * LANG=C.UTF-8, macOS UI language tr-TR — running a scratch xunit project
 * with `dotnet test -c Debug -v normal --logger trx`. The console is the
 * SDK's own text, trimmed; the TRX keeps every element and attribute the
 * verdict depends on.
 */
const PRUNE_LINE =
  "         Failed to load prune package data from PrunePackageData folder, loading from targeting packs instead";
const TURKISH_PASSING_CONSOLE = [
  "     1>AddPrunePackageReferences:",
  "         Loading prune package data from PrunePackageData folder",
  PRUNE_LINE,
  "         Game.Tests -> /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll",
  "/work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll (.NETCoreApp,Version=v10.0) için test çalıştırması",
  "Toplam 1 test dosyası belirtilen desenle eşleşti.",
  "  Başarılı Game.Tests.BoardTests.ClearsRow [4 ms]",
  "  Başarılı Game.Tests.BoardTests.Cases(n: 1) [< 1 ms]",
  "",
  "Test Çalıştırması Başarılı.",
  "Toplam test sayısı: 2",
  "     Geçti: 2",
  " Toplam süre: 0,4120 Saniye",
].join("\n");
const TURKISH_FAILING_CONSOLE = [
  "     1>AddPrunePackageReferences:",
  "         Loading prune package data from PrunePackageData folder",
  PRUNE_LINE,
  "  Başarılı Game.Tests.BoardTests.ClearsRow [4 ms]",
  "  Atlandı Game.Tests.BoardTests.Later [1 ms]",
  "  Başarılı Game.Tests.BoardTests.Cases(n: 1) [< 1 ms]",
  "  Başarılı Game.Tests.BoardTests.Cases(n: 2) [< 1 ms]",
  "  Başarısız Game.Tests.BoardTests.BoardSwapFails [< 1 ms]",
  "  Hata İletisi:",
  "   swap broke",
  "  Yığın İzleme:",
  "     at Game.Tests.BoardTests.BoardSwapFails() in /work/Game.Tests/UnitTest1.cs:line 9",
  "",
  "Test Çalıştırması Başarısız.",
  "Toplam test sayısı: 5",
  "     Geçti: 3",
  "     Başarısız: 1",
  "    Atlandı: 1",
  " Toplam süre: 0,5091 Saniye",
].join("\n");

function trxResult(name: string, outcome: string, message?: string): string {
  const head =
    `    <UnitTestResult executionId="e-${name}" testId="t-${name}" testName="${name}" computerName="host" ` +
    `duration="00:00:00.0003766" testType="13cdc9d9-ddb5-4fa4-a97d-d965ccfc6d4b" outcome="${outcome}" ` +
    `testListId="8c84fa94-04c1-424b-9868-57a2d4851a1d"`;
  return message === undefined
    ? `${head} />`
    : `${head}>\n      <Output>\n        <ErrorInfo>\n          <Message>${message}</Message>\n` +
        `          <StackTrace>   at ${name}() in /work/Game.Tests/UnitTest1.cs:line 9</StackTrace>\n` +
        `        </ErrorInfo>\n      </Output>\n    </UnitTestResult>`;
}

function trx(counters: { total: number; executed: number; passed: number; failed: number }, results: string[] = []): string {
  return [
    `﻿<?xml version="1.0" encoding="utf-8"?>`,
    `<TestRun id="d2eff84b" name="@host 2026-10-11 14:09:00" xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010">`,
    ...(results.length > 0 ? ["  <Results>", ...results, "  </Results>"] : []),
    `  <ResultSummary outcome="${counters.failed > 0 ? "Failed" : "Completed"}">`,
    `    <Counters total="${counters.total}" executed="${counters.executed}" passed="${counters.passed}" ` +
      `failed="${counters.failed}" error="0" timeout="0" aborted="0" inconclusive="0" passedButRunAborted="0" ` +
      `notRunnable="0" notExecuted="0" disconnected="0" warning="0" completed="0" inProgress="0" pending="0" />`,
    `  </ResultSummary>`,
    `</TestRun>`,
  ].join("\n");
}

const FAILING_TRX = trx({ total: 5, executed: 4, passed: 3, failed: 1 }, [
  trxResult("Game.Tests.BoardTests.ClearsRow", "Passed"),
  trxResult("Game.Tests.BoardTests.Cases(n: 2)", "Passed"),
  trxResult("Game.Tests.BoardTests.Cases(n: 1)", "Passed"),
  trxResult("Game.Tests.BoardTests.Later", "NotExecuted", "not yet"),
  trxResult("Game.Tests.BoardTests.BoardSwapFails", "Failed", "swap broke"),
]);
const PASSING_TRX = trx({ total: 2, executed: 2, passed: 2, failed: 0 }, [
  trxResult("Game.Tests.BoardTests.ClearsRow", "Passed"),
  trxResult("Game.Tests.BoardTests.Cases(n: 1)", "Passed"),
]);
/** What a filter that matches nothing leaves behind: a report of zero tests. */
const ZERO_TEST_TRX = trx({ total: 0, executed: 0, passed: 0, failed: 0 });

/**
 * One `dotnet test` run: the console it printed, its exit code, and the TRX
 * reports it left in the directory it was told to write them to.
 */
function dotnetTestRun(run: { stdout: string; exitCode: number; trx?: string[]; timedOut?: boolean }): { resultsDir: () => string | undefined } {
  let dir: string | undefined;
  vi.mocked(runProcess).mockImplementationOnce(async (call) => {
    const at = call.args.indexOf("--results-directory");
    dir = at >= 0 ? call.args[at + 1] : undefined;
    if (dir !== undefined && run.trx) {
      mkdirSync(dir, { recursive: true });
      run.trx.forEach((xml, i) => writeFileSync(join(dir!, `host_2026-10-11_14_09_0${i}_net10.0.trx`), xml));
    }
    return { stdout: run.stdout, stderr: "", exitCode: run.exitCode, timedOut: run.timedOut === true, durationMs: 5 };
  });
  return { resultsDir: () => dir };
}

describe("dotnet_test's verdict comes from the TRX report and the exit code (tools#1)", () => {
  const tool = new DotnetTestTool();

  it("reads an all-passing run as PASSED, whatever language the console spoke", async () => {
    dotnetTestRun({ stdout: TURKISH_PASSING_CONSOLE, exitCode: 0, trx: [PASSING_TRX] });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: PASSED");
    expect(result.content).toContain("Total: 2 | Passed: 2 | Failed: 0 | Skipped: 0");
    // The MSBuild message is not a test, and error recovery keys on "FAILED".
    expect(result.content).not.toContain("FAILED");
    expect(result.content).not.toContain("prune package data");
    expect(result.isError).toBe(false);
  });

  it("names the test that failed and its message, not a log line that starts with 'Failed'", async () => {
    dotnetTestRun({ stdout: TURKISH_FAILING_CONSOLE, exitCode: 1, trx: [FAILING_TRX] });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: FAILED");
    expect(result.content).toContain("Total: 5 | Passed: 3 | Failed: 1 | Skipped: 1");
    expect(result.content).toContain("✗ Game.Tests.BoardTests.BoardSwapFails");
    expect(result.content).toContain("swap broke");
    expect(result.content).not.toContain("✗ to load prune package data");
    expect(result.isError).toBe(true);
  });

  it("says NOT MEASURED, never PASSED, when a filter matched no test", async () => {
    dotnetTestRun({
      stdout: "No test matches the given testcase filter `FullyQualifiedName~Nope` in /work/Game.Tests/bin/Debug/net10.0/Game.Tests.dll",
      exitCode: 0,
      trx: [ZERO_TEST_TRX],
    });
    const result = await tool.execute({ filter: "FullyQualifiedName~Nope", no_build: true }, ctx);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).not.toContain("PASSED");
    // The reason dotnet gave is shown, so the model can fix its filter.
    expect(result.content).toContain("No test matches the given testcase filter");
  });

  it("says NOT MEASURED when the run wrote no report at all (nothing to test was found)", async () => {
    dotnetTestRun({ stdout: "  Game.Core -> /work/Game.Core/bin/Debug/net10.0/Game.Core.dll\n\nBuild succeeded.\n    0 Warning(s)\n    0 Error(s)", exitCode: 0 });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).not.toContain("PASSED");
  });

  it("is never green on a report it cannot read, whatever the console claims", async () => {
    dotnetTestRun({
      stdout: "Passed!  - Failed:     0, Passed:     3, Skipped:     0, Total:     3, Duration: 8 ms - Game.Tests.dll (net8.0)",
      exitCode: 0,
      trx: [`<?xml version="1.0" encoding="utf-8"?>\n<TestRun id="x" name="cut short">\n  <Results>\n`],
    });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).not.toContain("PASSED");
  });

  it("says NOT MEASURED when every test was skipped", async () => {
    dotnetTestRun({
      stdout: "",
      exitCode: 0,
      trx: [trx({ total: 1, executed: 0, passed: 0, failed: 0 }, [trxResult("Game.Tests.BoardTests.Later", "NotExecuted", "not yet")])],
    });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).toContain("Skipped: 1");
  });

  it("is FAILED when the report records a failure, even if dotnet exited 0", async () => {
    dotnetTestRun({ stdout: "", exitCode: 0, trx: [FAILING_TRX] });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: FAILED");
    expect(result.isError).toBe(true);
  });

  it("sums the reports of every test project in a solution", async () => {
    dotnetTestRun({ stdout: "", exitCode: 1, trx: [FAILING_TRX, PASSING_TRX] });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Total: 7 | Passed: 5 | Failed: 1 | Skipped: 1");
  });

  it("shows the output when the run failed before any test did (a build error)", async () => {
    dotnetTestRun({
      stdout: "/work/Game/Board.cs(12,5): error CS1002: ; expected [/work/Game/Game.csproj]\n\nBuild FAILED.",
      exitCode: 1,
    });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: FAILED");
    expect(result.content).toContain("error CS1002");
  });

  it("is FAILED, and says it was stopped, when a run hung past its time limit", async () => {
    dotnetTestRun({ stdout: "  Passed Game.Tests.BoardTests.ClearsRow [4 ms]", exitCode: 124, timedOut: true });
    const result = await tool.execute({}, ctx);
    expect(result.content).toContain("Result: FAILED");
    expect(result.content).toContain("stopped at its time limit");
    expect(result.isError).toBe(true);
  });

  it("removes the report directory it made", async () => {
    const run = dotnetTestRun({ stdout: "", exitCode: 0, trx: [PASSING_TRX] });
    await tool.execute({}, ctx);
    expect(run.resultsDir()).toBeDefined();
    expect(existsSync(run.resultsDir()!)).toBe(false);
  });
});

/**
 * `--no-build` runs whatever the last successful compile left in bin/. After
 * a build that failed, that is the code from BEFORE the edit. Measured
 * 2026-10-11 with dotnet 10.0.400 on a scratch xunit project: an edit that
 * broke the compile and added a failing test, dotnet_build exit 1 (CS1002),
 * then dotnet_test {no_build} read "Result: PASSED, Total: 1" and the gate
 * cleared the compile and test debt of code that never compiled.
 */
describe("dotnet_test {no_build} after a build that failed (stale bin/)", () => {
  const COMPILE_ERROR =
    "  Determining projects to restore...\n  All projects are up-to-date for restore.\n" +
    "/work/Game.Tests/UnitTest1.cs(8,11): error CS1002: ; expected [/work/Game.Tests/Game.Tests.csproj]\n\nBuild FAILED.\n\n" +
    "/work/Game.Tests/UnitTest1.cs(8,11): error CS1002: ; expected [/work/Game.Tests/Game.Tests.csproj]\n    0 Warning(s)\n    1 Error(s)";
  let defaultImpl: typeof runProcess | undefined;
  const roots: string[] = [];
  beforeEach(() => {
    defaultImpl = vi.mocked(runProcess).getMockImplementation();
  });
  afterEach(() => {
    vi.mocked(runProcess).mockImplementation(defaultImpl!);
    for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
  });

  /**
   * dotnet over one project: a build (or a building test) compiles the source
   * as it is now; `--no-build` runs the last DLL that compiled, whose one
   * test passes. `compileFailure` is what a failed compile prints, or a run
   * stopped at its time limit before it printed anything. A shell_exec line
   * runs its `&&`/`;` commands the way bash would, `> file` takes a command's
   * output away from the line, and `> file 2>&1` its errors as well.
   */
  function dotnetOnDisk(source: {
    compiles: boolean;
    testsFail?: boolean;
    compileFailure?: { stdout: string } | "timeout";
  }): { calls: () => string[][] } {
    const calls: string[][] = [];
    const dotnet = (args: string[]): { stdout: string; stderr: string; exitCode: number; timedOut: boolean } => {
      calls.push(args);
      if (!args.includes("--no-build") && !source.compiles) {
        const failure = source.compileFailure ?? { stdout: COMPILE_ERROR };
        return failure === "timeout"
          ? { stdout: "", stderr: "", exitCode: 124, timedOut: true }
          : { stdout: failure.stdout, stderr: "", exitCode: 1, timedOut: false };
      }
      if (args[0] === "build") return { stdout: "  Game.Tests -> /work/bin/Game.Tests.dll\n\nBuild succeeded.", stderr: "", exitCode: 0, timedOut: false };
      const at = args.indexOf("--results-directory");
      if (at >= 0) {
        mkdirSync(args[at + 1]!, { recursive: true });
        writeFileSync(join(args[at + 1]!, "host_net10.0.trx"), source.testsFail ? FAILING_TRX : PASSING_TRX);
      }
      // What 10.0.400 printed for a run whose tests failed: "Build FAILED.",
      // and no MSBuild error line; and xunit's own line for each failed test
      // on stderr, which a `> file` leaves on the line.
      return source.testsFail
        ? {
            stdout: "  Failed Game.Tests.BoardTests.BoardSwapFails [1 ms]\nFailed!  - Failed:     1, Passed:     3, Skipped:     1, Total:     5, Duration: 9 ms - Game.Tests.dll (net10.0)\n\nBuild FAILED.\n    0 Warning(s)\n    0 Error(s)",
            stderr: "[xUnit.net 00:00:00.13]     Game.Tests.BoardTests.BoardSwapFails [FAIL]\n",
            exitCode: 1,
            timedOut: false,
          }
        : { stdout: "Passed!  - Failed:     0, Passed:     1, Skipped:     0, Total:     1, Duration: 6 ms - Game.Tests.dll (net10.0)", stderr: "", exitCode: 0, timedOut: false };
    };
    vi.mocked(runProcess).mockImplementation(async (call) => {
      const done = { durationMs: 5 };
      if (call.command === "dotnet") return { ...done, ...dotnet(call.args) };
      const parts = call.args.at(-1)!.split(/\s*(&&|;)\s*/);
      let stdout = "";
      let stderr = "";
      let exitCode = 0;
      for (let i = 0; i < parts.length; i += 2) {
        if (i > 0 && parts[i - 1] === "&&" && exitCode !== 0) continue;
        const words = parts[i]!.split(/\s+/);
        const to = words.indexOf(">");
        const redirect = words.findIndex((word) => word === ">" || word === "2>&1");
        const ran = words[0] === "dotnet"
          ? dotnet(words.slice(1, redirect < 0 ? undefined : redirect))
          : { stdout: "", stderr: "", exitCode: 0, timedOut: false };
        if (to < 0) stdout += `${ran.stdout}\n`;
        if (to < 0 || !words.slice(to).includes("2>&1")) stderr += ran.stderr;
        exitCode = ran.exitCode;
        if (ran.timedOut) return { ...done, stdout, stderr, exitCode, timedOut: true };
      }
      return { ...done, stdout, stderr, exitCode, timedOut: false };
    });
    return { calls: () => calls };
  }

  const workspace = (): ToolContext => {
    const root = mkdtempSync(join(tmpdir(), "strada-stale-dll-"));
    roots.push(root);
    for (const name of ["Game.Core", "Game.Tests"]) {
      mkdirSync(join(root, name));
      writeFileSync(join(root, name, `${name}.csproj`), `<Project Sdk="Microsoft.NET.Sdk" />`);
    }
    return { projectPath: root, workingDirectory: root, readOnly: false };
  };
  const testsProject = "Game.Tests/Game.Tests.csproj";

  it("does not run the last good DLL after the build failed, and names the failure", async () => {
    const at = workspace();
    const dotnet = dotnetOnDisk({ compiles: false });
    const verifier = new SelfVerification();
    verifier.track("file_write", { path: "Game.Tests/UnitTest1.cs" }, { toolCallId: "w", content: "written", isError: false });

    const build = await new DotnetBuildTool().execute({ project: testsProject }, at);
    expect(build.isError).toBe(true);
    verifier.track("dotnet_build", { project: testsProject }, { toolCallId: "b", content: build.content, isError: build.isError, metadata: build.metadata });

    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).not.toContain("PASSED");
    expect(result.content).toContain("CS1002");
    // The label is the path as normalized for this platform: backslashes on Windows.
    expect(result.content).toContain(normalize(testsProject));
    expect(result.isError).toBe(false);
    // Nothing ran: the DLL in bin/ is not the code on disk.
    expect(dotnet.calls().filter((args) => args[0] === "test")).toEqual([]);

    verifier.track("dotnet_test", { project: testsProject, no_build: true }, { toolCallId: "t", content: result.content, isError: result.isError, metadata: result.metadata });
    expect(verifier.needsVerification()).toBe(true);
  });

  it("runs again once a build of the same target has succeeded", async () => {
    const at = workspace();
    const source = { compiles: false };
    dotnetOnDisk(source);
    await new DotnetBuildTool().execute({ project: testsProject }, at);
    source.compiles = true;
    expect((await new DotnetBuildTool().execute({ project: testsProject }, at)).isError).toBe(false);

    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
    expect(result.content).toContain("Result: PASSED");
  });

  it("is refused after a failed build of another project in the workspace (a referenced library is stale too)", async () => {
    const at = workspace();
    const source = { compiles: false };
    dotnetOnDisk(source);
    await new DotnetBuildTool().execute({ project: "Game.Core/Game.Core.csproj" }, at);
    source.compiles = true;
    await new DotnetBuildTool().execute({ project: testsProject }, at);

    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).toContain(normalize("Game.Core/Game.Core.csproj"));
  });

  it("treats a building dotnet_test that failed to compile as a failed build, and one that exited 0 as a clean one", async () => {
    const at = workspace();
    const source = { compiles: false };
    dotnetOnDisk(source);
    expect((await new DotnetTestTool().execute({ project: testsProject }, at)).content).toContain("Result: FAILED");
    expect((await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at)).content).toContain("Result: NOT MEASURED");

    source.compiles = true;
    expect((await new DotnetTestTool().execute({ project: testsProject }, at)).content).toContain("Result: PASSED");
    expect((await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at)).content).toContain("Result: PASSED");
  });

  it("does not read a building run whose TESTS failed as a failed build", async () => {
    const at = workspace();
    dotnetOnDisk({ compiles: true, testsFail: true });
    expect((await new DotnetTestTool().execute({ project: testsProject }, at)).content).toContain("Result: FAILED");
    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
    expect(result.content).toContain("Result: FAILED");
    expect(result.content).toContain("✗ Game.Tests.BoardTests.BoardSwapFails");
  });

  it("does not hold one workspace's failed build against another", async () => {
    dotnetOnDisk({ compiles: false });
    await new DotnetBuildTool().execute({ project: testsProject }, workspace());
    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, workspace());
    expect(result.content).toContain("Result: PASSED");
  });

  /**
   * Measured with dotnet 10.0.400 (review of d02df154): `[Fact] void
   * NewFails(int x)` failed the compile on xunit's own analyzer, `error
   * xUnit1001:`, which a `[A-Z]{2,}\d+` code pattern does not read. The
   * building run wrote no TRX, was not recorded, and the next no_build run
   * read "Result: PASSED, Total: 1" from the old DLL.
   */
  it.each([
    ["an analyzer error whose code is mixed-case", { stdout: "/work/Game.Tests/UnitTest1.cs(9,17): error xUnit1001: Fact methods cannot have parameters. [/work/Game.Tests/Game.Tests.csproj]\n\nBuild FAILED.\n    0 Warning(s)\n    1 Error(s)" }, "xUnit1001"],
    ["an error with no code", { stdout: "/work/Game.Tests/Game.Tests.csproj : error : The project file could not be loaded.\n\nBuild FAILED." }, "error : The project file"],
    ["a run stopped at its time limit before any test host started", "timeout" as const, "timed out"],
  ])("treats a building dotnet_test that wrote no report and failed (%s) as a failed build", async (_case, compileFailure, named) => {
    const at = workspace();
    dotnetOnDisk({ compiles: false, compileFailure });
    expect((await new DotnetTestTool().execute({ project: testsProject }, at)).content).toContain("Result: FAILED");

    const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
    expect(result.content).toContain("Result: NOT MEASURED");
    expect(result.content).not.toContain("PASSED");
    expect(result.content).toContain(named);
  });

  describe("through shell_exec", () => {
    const shell = new ShellExecTool();

    it("does not run `dotnet test --no-build` after dotnet_build failed, and the gate keeps the debt", async () => {
      const at = workspace();
      const dotnet = dotnetOnDisk({ compiles: false });
      const verifier = new SelfVerification();
      verifier.track("file_write", { path: "Game.Tests/UnitTest1.cs" }, { toolCallId: "w", content: "written", isError: false });
      await new DotnetBuildTool().execute({ project: testsProject }, at);

      const input = { command: `dotnet test ${testsProject} --no-build` };
      const result = await shell.execute(input, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.content).toContain("CS1002");
      expect(result.content).not.toContain("Passed!");
      expect(dotnet.calls().filter((args) => args[0] === "test")).toEqual([]);

      verifier.track("shell_exec", input, { toolCallId: "s", content: result.content, isError: result.isError, metadata: result.metadata });
      expect(verifier.needsVerification()).toBe(true);
    });

    it("records a shell `dotnet build` that failed, so dotnet_test {no_build} is refused", async () => {
      const at = workspace();
      dotnetOnDisk({ compiles: false });
      expect((await shell.execute({ command: `dotnet build ${testsProject}` }, at)).isError).toBe(true);

      const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.content).toContain("dotnet build");
      expect(result.content).toContain("CS1002");
    });

    /**
     * Measured with dotnet 10.0.400: `dotnet build P > /dev/null` over a
     * source that did not compile printed nothing at all and exited 1. With
     * no error line to read it was never recorded, and the next no_build run
     * read "Result: PASSED, Total: 1" from the last good DLL.
     */
    it.each([
      ["sent to /dev/null", `dotnet build ${testsProject} > /dev/null`],
      ["sent to a log with its errors", `dotnet build ${testsProject} > build.log 2>&1`],
      ["sent to /dev/null after `cd … &&`", "cd Game.Tests && dotnet build > /dev/null"],
    ])("records a shell `dotnet build` whose output was %s by its exit code", async (_case, command) => {
      const at = workspace();
      const source = { compiles: false };
      const dotnet = dotnetOnDisk(source);
      const verifier = new SelfVerification();
      verifier.track("file_write", { path: "Game.Tests/UnitTest1.cs" }, { toolCallId: "w", content: "written", isError: false });

      const build = await shell.execute({ command }, at);
      expect(build.isError).toBe(true);
      expect(build.content).not.toContain("CS1002");

      const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.content).not.toContain("PASSED");
      expect(result.content).toContain("shell_exec dotnet build");
      expect(result.content).toContain("exit code 1");
      verifier.track("dotnet_test", { project: testsProject, no_build: true }, { toolCallId: "t", content: result.content, isError: result.isError, metadata: result.metadata });
      expect(verifier.needsVerification()).toBe(true);
      expect((await shell.execute({ command: `dotnet test ${testsProject} --no-build` }, at)).content).toContain("Result: NOT MEASURED");
      expect(dotnet.calls().filter((args) => args[0] === "test")).toEqual([]);

      // The same hidden line, once it compiles, clears what it recorded.
      source.compiles = true;
      expect((await shell.execute({ command }, at)).isError).toBe(false);
      expect((await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at)).content).toContain("Result: PASSED");
    });

    /**
     * Review of the hidden-build fix: two more lines over a source that did
     * not compile printed nothing and exited 1 (measured, 10.0.400), and
     * neither was recorded, because a `dotnet test` in them might have set
     * the exit. One that got to its tests says so even with its output
     * hidden: xunit names each failed test on stderr. A line that printed
     * nothing never got that far, so its exit is its build's.
     */
    it.each([
      ["a hidden build, then a no-build test `&&` never ran", `dotnet build ${testsProject} > /dev/null && dotnet test ${testsProject} --no-build`],
      ["a building `dotnet test` with its output hidden", `dotnet test ${testsProject} > /dev/null`],
      ["a building `dotnet test` with its output and errors in a log", `dotnet test ${testsProject} > test.log 2>&1`],
    ])("records the failed build of a line that printed nothing and exited non-zero (%s)", async (_case, command) => {
      const at = workspace();
      const source = { compiles: false };
      dotnetOnDisk(source);
      const verifier = new SelfVerification();
      verifier.track("file_write", { path: "Game.Tests/UnitTest1.cs" }, { toolCallId: "w", content: "written", isError: false });

      const line = await shell.execute({ command }, at);
      expect(line.isError).toBe(true);
      expect(line.content).not.toContain("CS1002");

      const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.content).not.toContain("PASSED");
      expect(result.content).toContain("exit code 1");
      verifier.track("dotnet_test", { project: testsProject, no_build: true }, { toolCallId: "t", content: result.content, isError: result.isError, metadata: result.metadata });
      expect(verifier.needsVerification()).toBe(true);

      // The same line, once it compiles, clears what it recorded.
      source.compiles = true;
      expect((await shell.execute({ command }, at)).isError).toBe(false);
      expect((await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at)).content).toContain("Result: PASSED");
    });

    /**
     * With both streams in a log, a run whose tests failed prints as little
     * as one that did not compile (measured, 10.0.400). The line is held
     * against its build: no-build runs are not measured until a build is
     * clean, which costs one build; reading it the other way read a stale
     * DLL as PASSED.
     */
    it("holds a line that printed nothing against its build even when its tests were what failed", async () => {
      const at = workspace();
      dotnetOnDisk({ compiles: true, testsFail: true });
      expect((await shell.execute({ command: `dotnet test ${testsProject} > test.log 2>&1` }, at)).isError).toBe(true);

      const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.content).not.toContain("PASSED");

      expect((await new DotnetBuildTool().execute({ project: testsProject }, at)).isError).toBe(false);
      const measured = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(measured.content).toContain("Result: FAILED");
      expect(measured.content).toContain("✗ Game.Tests.BoardTests.BoardSwapFails");
    });

    it.each([
      ["a building `dotnet test` with its output hidden", `dotnet test ${testsProject} > /dev/null`],
      ["a hidden build that compiled, then a no-build test", `dotnet build ${testsProject} > /dev/null && dotnet test ${testsProject} --no-build`],
      ["a hidden build that compiled, then a hidden no-build test", `dotnet build ${testsProject} > /dev/null && dotnet test ${testsProject} --no-build > /dev/null`],
    ])("does not read the non-zero exit of a line whose tests failed (%s) as a failed build", async (_case, command) => {
      const at = workspace();
      dotnetOnDisk({ compiles: true, testsFail: true });
      expect((await shell.execute({ command }, at)).isError).toBe(true);

      const result = await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at);
      expect(result.content).toContain("Result: FAILED");
      expect(result.content).not.toContain("NOT MEASURED");
    });

    it("says NOT MEASURED when the line's own build failed before its no-build test ran", async () => {
      const at = workspace();
      dotnetOnDisk({ compiles: false });
      // `;` runs the test whatever the build did, and the line exits with the test's 0.
      const result = await shell.execute({ command: "dotnet build; dotnet test --no-build" }, at);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(result.metadata?.["verdict"]).toBe("NOT MEASURED");
    });

    it("runs a line that rebuilds before its no-build test, and a clean shell build clears the failure for dotnet_test too", async () => {
      const at = workspace();
      const source = { compiles: false };
      dotnetOnDisk(source);
      await new DotnetBuildTool().execute({ project: testsProject }, at);
      source.compiles = true;

      // A redirection moves the build's output, not its status.
      const line = await shell.execute({ command: `dotnet build ${testsProject} 2>&1 && dotnet test ${testsProject} --no-build` }, at);
      expect(line.isError).toBe(false);
      expect(line.content).toContain("Passed!");
      expect(line.content).not.toContain("NOT MEASURED");
      expect((await new DotnetTestTool().execute({ project: testsProject, no_build: true }, at)).content).toContain("Result: PASSED");
    });

    it("keeps a line whose own build failed under && an error, and says its tests were not measured", async () => {
      const at = workspace();
      const dotnet = dotnetOnDisk({ compiles: false });
      const result = await shell.execute({ command: "dotnet build && dotnet test --no-build" }, at);
      expect(result.isError).toBe(true);
      expect(result.content).toContain("Result: NOT MEASURED");
      expect(dotnet.calls().filter((args) => args[0] === "test")).toEqual([]);
    });

    it("does not read a shell `dotnet test` whose TESTS failed as a failed build", async () => {
      const at = workspace();
      dotnetOnDisk({ compiles: true, testsFail: true });
      expect((await shell.execute({ command: `dotnet test ${testsProject}` }, at)).isError).toBe(true);
      const result = await shell.execute({ command: `dotnet test ${testsProject} --no-build` }, at);
      expect(result.content).not.toContain("NOT MEASURED");
      expect(result.content).toContain("Failed!");
    });
  });
});

/**
 * The verdict line is what the self-verification gate reads. A zero-test run
 * exits 0, and that exit emptied the unrun-test debt (tools#1 claim 3).
 */
describe("a dotnet_test run that measured nothing does not settle the test gate", () => {
  async function gateAfter(run: { stdout: string; exitCode: number; trx?: string[] }): Promise<SelfVerification> {
    const verifier = new SelfVerification();
    verifier.track("file_write", { path: "Game.Tests/BoardTests.cs" }, { toolCallId: "w", content: "written", isError: false });
    dotnetTestRun(run);
    const result = await new DotnetTestTool().execute({}, ctx);
    verifier.track("dotnet_test", {}, { toolCallId: "t", content: result.content, isError: result.isError, metadata: result.metadata });
    return verifier;
  }

  it("keeps the written tests owed after a run of zero tests", async () => {
    const verifier = await gateAfter({ stdout: "", exitCode: 0, trx: [ZERO_TEST_TRX] });
    expect(verifier.needsVerification()).toBe(true);
    expect(verifier.getPrompt()).toContain("[TESTS NOT RUN]");
  });

  it("still clears them after a run that passed", async () => {
    const verifier = await gateAfter({ stdout: TURKISH_PASSING_CONSOLE, exitCode: 0, trx: [PASSING_TRX] });
    expect(verifier.needsVerification()).toBe(false);
  });
});

describe("DotnetBuildTool", () => {
  const tool = new DotnetBuildTool();

  it("has correct metadata", () => {
    expect(tool.name).toBe("dotnet_build");
    expect(tool.inputSchema.properties).toHaveProperty("project");
    expect(tool.inputSchema.properties).toHaveProperty("configuration");
  });

  it("blocks in read-only mode", async () => {
    const result = await tool.execute({}, { ...ctx, readOnly: true });
    expect(result.isError).toBe(true);
    expect(result.content).toContain("read-only");
  });

  it("handles dotnet not installed gracefully", async () => {
    // This test verifies the tool doesn't crash when dotnet isn't available
    const result = await tool.execute({}, ctx);
    // Should return an error but not throw
    expect(result.content).toBeDefined();
    expect(typeof result.content).toBe("string");
  });

  it("takes a configuration NAME only, for build and test alike (TLS-17)", async () => {
    for (const configuration of ["-p:Foo=bar", "Release; x", "", 7]) {
      for (const t of [tool, new DotnetTestTool()]) {
        vi.mocked(runProcess).mockClear();
        const result = await t.execute({ configuration }, ctx);
        expect(result.content, String(configuration)).toContain("'configuration' must be a build configuration name");
        expect(runProcess).not.toHaveBeenCalled();
      }
    }
    await tool.execute({ configuration: "Staging" }, ctx);
    expect(vi.mocked(runProcess).mock.calls.at(-1)![0].args).toEqual(expect.arrayContaining(["-c", "Staging"]));
  });
});

describe("DotnetTestTool", () => {
  const tool = new DotnetTestTool();

  it("has correct metadata", () => {
    expect(tool.name).toBe("dotnet_test");
    expect(tool.inputSchema.properties).toHaveProperty("filter");
    expect(tool.inputSchema.properties).toHaveProperty("no_build");
  });

  it("blocks in read-only mode", async () => {
    const result = await tool.execute({}, { ...ctx, readOnly: true });
    expect(result.isError).toBe(true);
    expect(result.content).toContain("read-only");
  });

  it("handles dotnet not installed gracefully", async () => {
    const result = await tool.execute({}, ctx);
    expect(result.content).toBeDefined();
    expect(typeof result.content).toBe("string");
  });
});

/**
 * Audited 2026-09-02: the read-only prompt promised "Running builds and tests
 * (read-only verification)" and the guard let dotnet_build/dotnet_test through,
 * while both tools refused with "disabled in read-only mode". A capability the
 * platform advertises must not be one the tool refuses.
 */
describe("read-only contract for dotnet_build and dotnet_test", () => {
  it("is refused by the guard before the tool has to refuse it", () => {
    for (const name of ["dotnet_build", "dotnet_test"]) {
      const verdict = checkReadOnlyBlock(name, true);
      expect(verdict.allowed).toBe(false);
      expect(verdict.suggestion).toMatch(/bin\/ and obj\//);
    }
  });

  it("is not promised by the read-only system prompt", () => {
    const prompt = getReadOnlySystemPrompt();
    expect(prompt).not.toMatch(/Running builds and tests \(read-only verification\)/);
    expect(prompt).toMatch(/Blocked Operations[\s\S]*Running builds and tests/);
  });

  it("still refuses at the tool when called directly in read-only mode", async () => {
    for (const tool of [new DotnetBuildTool(), new DotnetTestTool()]) {
      const result = await tool.execute({}, { ...ctx, readOnly: true });
      expect(result.isError).toBe(true);
      expect(result.content).toContain("read-only");
    }
  });
});

/**
 * `dotnet build` / `dotnet test` run the project's own MSBuild targets and
 * test code. They used to inherit the full process.env — every provider key
 * and bot token — instead of shell_exec's default-deny environment.
 */
describe("dotnet tools spawn with the default-deny environment", () => {
  it.each([
    ["dotnet_build", () => new DotnetBuildTool()],
    ["dotnet_test", () => new DotnetTestTool()],
  ] as const)("%s withholds secrets and keeps what dotnet needs", async (_name, make) => {
    process.env["STRADA_TEST_PROVIDER_API_KEY"] = "sk-must-not-leak";
    try {
      await make().execute({}, ctx);
      const call = vi.mocked(runProcess).mock.calls.at(-1)![0];
      expect(call.env).toBeDefined();
      expect(Object.values(call.env!)).not.toContain("sk-must-not-leak");
      expect(call.env!["PATH"]).toBe(process.env["PATH"]);
      expect(call.env!["DOTNET_NOLOGO"]).toBe("1");
      expect(call.env!["DOTNET_CLI_TELEMETRY_OPTOUT"]).toBe("1");
      // The machine's UI language reached the output (Turkish on this host).
      expect(call.env!["DOTNET_CLI_UI_LANGUAGE"]).toBe("en");
    } finally {
      delete process.env["STRADA_TEST_PROVIDER_API_KEY"];
    }
  });
});

describe("a cancelled run stops the dotnet process", () => {
  it.each([
    ["dotnet_build", new DotnetBuildTool()],
    ["dotnet_test", new DotnetTestTool()],
  ])("%s hands the run's signal to the process", async (_name, tool) => {
    const controller = new AbortController();
    vi.mocked(runProcess).mockClear();

    await tool.execute({}, { ...ctx, signal: controller.signal });

    expect(vi.mocked(runProcess).mock.calls.at(-1)![0].signal).toBe(controller.signal);
  });
});

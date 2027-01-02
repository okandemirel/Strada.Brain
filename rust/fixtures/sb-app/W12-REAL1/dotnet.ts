// `dotnet_build` and `dotnet_test` of the original against a real .NET SDK, on an invented xunit
// project with one passing and one failing test. Two ways to run it:
//   record.mjs dotnet.ts dotnet.json        a project of its own under the temporary home
//   W12_PROJECT=<dir> W12_NUGET=<dir> ...   the folder a replay test prepared (w12_real1_dotnet.rs)
// The packages are restored beforehand into `rust/target/w12-real1-nuget`; no feed is asked.
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const files = join(import.meta.dirname, "project");
const project = process.env["W12_PROJECT"] ?? join(realpathSync(process.env["HOME"]!), "InventedSample");
const packages = process.env["W12_NUGET"] ?? join(process.cwd(), "rust", "target", "w12-real1-nuget");
if (!existsSync(packages)) throw new Error(`no restored packages at ${packages}`);
Object.assign(process.env, {
  DOTNET_NOLOGO: "1",
  DOTNET_CLI_TELEMETRY_OPTOUT: "1",
  DOTNET_CLI_UI_LANGUAGE: "en",
  MSBUILDDISABLENODEREUSE: "1",
});
mkdirSync(project, { recursive: true });
for (const name of ["Sample.csproj", "Tests.cs"]) writeFileSync(join(project, name), readFileSync(join(files, name)));
writeFileSync(
  join(project, "nuget.config"),
  `<configuration><packageSources><clear /></packageSources><config><add key="globalPackagesFolder" value="${packages}" /></config></configuration>\n`,
);

const { DotnetBuildTool, DotnetTestTool } = await import("../../../../src/agents/tools/dotnet-tools.js");
/** A recording keeps the tool's own words; the SDK's log names this machine's folders. */
const recording = process.env["W12_PROJECT"] === undefined;
const context = { projectPath: project, workingDirectory: project, readOnly: false };

/** Times and the folder are the run's own. */
const mask = (text: string) =>
  text
    .replaceAll(project, "<project>")
    .replace(/Time Elapsed [\d:.]+/g, "Time Elapsed <time>")
    .replace(/Duration: [^\n-]+/g, "Duration: <time> ")
    .replace(/\[[\d.,]+ (ms|s|m)\]/g, "[<time>]")
    .replace(/\[xUnit\.net [\d:.]+\]/g, "[xUnit.net <time>]")
    .replace(/\(in [\d.,]+ (ms|sec|min)\)/g, "(in <time>)");

const steps: Array<[string, "build" | "test", Record<string, unknown>]> = [
  ["a passing and a failing test", "test", {}],
  ["the passing one alone", "test", { filter: "FullyQualifiedName~Passes" }],
  ["a filter that matches nothing", "test", { filter: "FullyQualifiedName~Nothing" }],
  ["break", "build", {}],
  ["no_build after a failed build", "test", { no_build: true }],
  ["a test run of a broken project", "test", {}],
  ["mended, named project, Release", "test", { project: "Sample.csproj", configuration: "Release" }],
];
const results: unknown[] = [];
for (const [name, tool, input] of steps) {
  if (name === "break") writeFileSync(join(project, "Broken.cs"), "public class Broken { int Number() => \"text\"; }\n");
  if (name.startsWith("mended")) rmSync(join(project, "Broken.cs"));
  const done = await (tool === "build" ? new DotnetBuildTool() : new DotnetTestTool()).execute(input, context as never);
  const result = done as { content: string; isError?: boolean; metadata?: Record<string, unknown> };
  const metadata = { ...result.metadata };
  delete metadata["durationMs"];
  results.push({ name, tool: `dotnet_${tool}`, input, content: recording ? mask(result.content).replace(/(--- Raw Output ---\n)[^]*$/, "$1<the SDK log>") : mask(result.content), isError: result.isError ?? false, metadata });
}
writeFileSync(process.env["SB_REPLAY_OUT"]!, `${JSON.stringify(results, null, 1)}\n`);

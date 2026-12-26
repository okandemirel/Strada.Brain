// Random sequences of calls over one project, with random plans for the stand-in.
import type { Plan, Scenario, Step } from "./world.js";
import { trx, trxResult } from "./cases.js";
export { run } from "./world.js";

export function trxLike(next: () => number): Scenario {
  const pick = <T>(all: readonly T[]): T => all[Math.floor(next() * all.length)]!;
  const projects = ["Game.Core/Game.Core.csproj", "Game.Tests/Game.Tests.csproj", "Game.Tests", ".", "$T"];
  const errorLine = ["a/b.cs(1,2): error CS1002: ; expected [p.csproj]", "p : error : no code", "x(3,4): warning CS0168: unused",
    "  error xUnit1001: nope", "b : error  NU1101:x", "no error here", "  Build FAILED.", "c: error E1:\r", ""];
  const report = () => {
    const total = Math.floor(next() * 4);
    const failed = Math.floor(next() * (total + 1));
    const passed = Math.floor(next() * (total - failed + 1));
    const results = Array.from({ length: failed }, (_, i) =>
      trxResult(`T.n${i}`, pick(["Failed", "Error", "Passed", "Aborted"]), next() < 0.7 ? pick(["boom&#xD;&#xA;at x", " ", "a &amp; b", "é😀"]) : undefined));
    return next() < 0.1 ? "<TestRun>" : trx(total, passed, failed, results);
  };
  const plan = (): Record<string, Plan> => {
    const out: Record<string, Plan> = {};
    for (const key of ["build", "test", "nobuild"]) {
      out[key] = {
        out: Array.from({ length: Math.floor(next() * 3) }, () => pick(errorLine)).join("\n"),
        ...(next() < 0.2 ? { err: pick(["T [FAIL]\n", "warn\n"]) } : {}),
        code: next() < 0.45 ? pick([1, 2, 134]) : 0,
        ...(key !== "build" && next() < 0.7 ? { trx: Array.from({ length: 1 + Math.floor(next() * 2) }, (_, i) => ({ path: `r${i}.trx`, text: report() })) } : {}),
      };
    }
    return out;
  };
  const dotnet = () => {
    const words = ["dotnet", pick(["build", "test", "test", "vstest", "run"])];
    if (next() < 0.5) words.push(pick([...projects, "x.dll", "''"]));
    while (next() < 0.35) {
      words.push(pick(["--no-build", "-c Release", "-c:Staging", "--configuration=Release", "--filter x", "-v q", "--logger trx", "-p X=1", "--nologo"]));
    }
    if (next() < 0.2) words.push(pick(["> /dev/null", "> log.txt 2>&1", "2>&1", "2> e.txt"]));
    return words.join(" ");
  };
  const shellLine = () => {
    let out = next() < 0.2 ? `cd ${pick(["Game.Core", "Game.Tests", ".", "$T"])} ${pick(["&&", ";"])} ` : "";
    out += dotnet();
    while (next() < 0.35) out += ` ${pick(["&&", "&&", ";", "||"])} ${next() < 0.75 ? dotnet() : pick(["true", "false", "echo done"])}`;
    return out;
  };
  const step = (): Step => {
    const roll = next();
    const project = next() < 0.5 ? { project: pick(projects) } : {};
    const configuration = next() < 0.3 ? { configuration: pick(["Release", "Debug", "-x"]) } : {};
    const made: Step = roll < 0.5
      ? { tool: "shell_exec", input: { command: shellLine() } }
      : roll < 0.7
        ? { tool: "dotnet_build", input: { ...project, ...configuration, ...(next() < 0.2 ? { restore: false } : {}) } }
        : { tool: "dotnet_test", input: { ...project, ...configuration, ...(next() < 0.5 ? { no_build: true } : {}) } };
    return next() < 0.55 ? { ...made, plan: plan() } : made;
  };
  return {
    files: [{ path: "Game.Core/Game.Core.csproj", text: "<Project />" }, { path: "Game.Tests/Game.Tests.csproj", text: "<Project />" }],
    plan: plan(),
    steps: Array.from({ length: 2 + Math.floor(next() * 7) }, step),
  };
}

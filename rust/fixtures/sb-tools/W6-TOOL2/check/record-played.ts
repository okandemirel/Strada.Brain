// The checker's own calls of shell_exec, the dotnet tools and the git tools on a machine whose
// processes are played (`played-world.ts`): cases written out, then seeded random sequences.
//
//   SB_SEED=<seed>[:<shell and dotnet sequences>[:<git sequences>]] draws others.
import { join } from "node:path";
import { random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../../src/utils/logger.js";
import { play, type Entry, type Played, type Scenario, type Step } from "./played-world.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const [seed, sequences, gits] = (process.env.SB_SEED ?? "815:60:150").split(":").map(Number);
const next = random(seed!);
const below = (n: number): number => Math.floor(next() * n);
const pick = <T>(all: readonly T[]): T => all[below(all.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(all: readonly T[], most: number): T[] => Array.from({ length: below(most + 1) }, () => pick(all));

const result = (name: string, outcome: string, message?: string): string =>
  `<UnitTestResult testName="${name}" outcome="${outcome}"${message === undefined ? "/>" : `><Message>${message}</Message></UnitTestResult>`}`;
const trx = (total: unknown, passed: unknown, failed: unknown, ...results: string[]): string =>
  `<TestRun><Results>${results.join("\n")}</Results><Counters total="${total}" passed="${passed}" failed="${failed}"/></TestRun>`;
const PASS = trx(1, 1, 0, result("A", "Passed"));
const project: Entry[] = [
  { path: "Game.Core/Game.Core.csproj", text: "<Project />" },
  { path: "Game.Tests/Game.Tests.csproj", text: "<Project />" },
  { path: "My Tests/a.sln", text: "x" },
  { path: "linked", link: "Game.Tests" },
  { path: "../alias", link: "$T" },
  { path: "../source/Game.Core/x.cs", text: "x" },
];
const ERROR = "a.cs(1,2): error CS1002: ; expected";
const FAILED: Played = { out: `${ERROR}\n`, code: 1 };

const record = recorder("sb-tools/W6-TOOL2/check/played");
const on = async (name: string, steps: Step[], more: Partial<Scenario> = {}): Promise<void> => {
  const scenario = { files: project, ...more, steps };
  await record.caseAsync(name, "played", scenario, () => play(scenario));
};
const step = (tool: string, input: Record<string, unknown> = {}, played: Played[] = [], context?: Step["context"]): Step =>
  ({ tool, input, played, ...(context ? { context } : {}) });

const refused = { message: "spawn E2BIG", code: "E2BIG" };
for (const tool of ["shell_exec", "dotnet_build", "dotnet_test", "git_status", "git_commit", "git_stash"]) {
  const input = tool === "shell_exec" ? { command: "ls" } : tool === "git_commit" ? { message: "m" } : {};
  await on(`${tool}: the process cannot be started`, [step(tool, input, [{ throws: refused }])]);
  await on(`${tool}: the program is not there`, [step(tool, input, Array(4).fill({ error: { message: `spawn x ENOENT`, code: "ENOENT" } }))]);
  await on(`${tool}: killed by a signal`, [step(tool, input, Array(4).fill({ signal: "SIGKILL", out: "partly" }))]);
  await on(`${tool}: the project folder is gone`, [step(tool, input, [{ error: { message: "spawn x ENOENT", code: "ENOENT" } }], { project: "$B/gone" })]);
}
await on("no folder for the reports", [step("dotnet_test")], { env: { TMPDIR: "$B/gone" } });
await on("the folder of the reports: a closing separator", [step("dotnet_test")], { env: { TMPDIR: "$B/tmp/" } });
await on("the folder of the reports: TMP, then TEMP", [step("dotnet_test")], { env: { TMPDIR: "", TMP: "", TEMP: "$B/tmp" } });
await on("reports in folders of their own", [step("dotnet_test", {}, [{ code: 1, reports: [
  { path: "z.trx", text: trx(3, 1, 1, result("z", "Failed", "1")) }, { path: "b/n/deep.trx", text: trx(3, 1, 1, result("deep", "Error")) }, { path: "b/m.trx", text: trx(1, 0, 1, result("m", "Failed", "2")) },
  { path: "a/k.trx", text: trx(1, 0, 1, result("k", "Timeout", "3")) }, { path: "B.TRX", text: "x" }, { path: "a.trx.txt", text: "x" }, { path: "c/link", link: "../b" },
] }])]);
await on("reports that cannot be read", [step("dotnet_test", {}, [{ reports: [{ path: "folder.trx", dir: true }, { path: "in.trx/y.trx", text: PASS }, { path: "gone.trx", link: "nowhere" }] }])]);
await on("a report with bytes that are no text", [step("dotnet_test", {}, [{ code: 1, reports: [{ path: "r.trx", hex: Buffer.from(trx(1, 0, 1, result("n@", "Failed", "e@@z")), "latin1").toString("hex").replaceAll("40", "e282") }] }])]);
await on("output that splits a character", [step("dotnet_build", {}, [{ chunks: ["c3", "a928312c32293a206572726f722041313a20f09f", "9880e2", "0a"], code: 1 }]), step("shell_exec", { command: "ls" }, [{ chunks: ["efbbbf61", "ed", "a080ff"] }])]);
await on("a long output keeps its ends", [step("dotnet_build", {}, [{ out: `${ERROR}\n`.repeat(900), err: "😀".repeat(9000), code: 1 }]), step("shell_exec", { command: "ls" }, [{ out: "😀a".repeat(9000) }])]);
for (const filter of ["Category=Unit&Name~a b", 5, 0, ["a", null, "b"], [], {}, true, "\ud800x"]) await on(`filter ${JSON.stringify(filter)}`, [step("dotnet_test", { filter, no_build: filter })]);
for (const name of ["linked/Game.Tests.csproj", "My Tests/a.sln", "Game.Core/", ["Game.Core"], 7, "$B/alias/Game.Core", "$B/source/Game.Core", "a\\b", "~/x", "x\u0000", " Game.Core ", "."]) {
  for (const tool of ["dotnet_build", "dotnet_test"]) {
    await on(`${tool}: project ${JSON.stringify(name)}`, [step(tool, { project: name }, [FAILED]), step("dotnet_test", { no_build: 1 }, [{ reports: [{ path: "a.trx", text: PASS }] }])]);
  }
}
await on("one workspace by two names", [step("dotnet_build", { project: "Game.Core" }, [FAILED], { project: "$B/alias" }), step("dotnet_test", { no_build: true }), step("dotnet_build", { project: "$T/Game.Core" }), step("dotnet_test", { no_build: true })]);
await on("many workspaces, the first forgotten", [
  ...Array.from({ length: 257 }, (_, i) => step("dotnet_build", {}, [FAILED], { project: `$B/w${i}` })),
  step("dotnet_test", { no_build: true }, [], { project: "$B/w0" }), step("dotnet_test", { no_build: true }, [], { project: "$B/w1" }),
]);
await on("a shell line that fails its build, then the tools", [
  step("shell_exec", { command: "cd linked; dotnet build -c Staging" }, [FAILED]), step("dotnet_test", { no_build: true, project: "Game.Core" }),
  step("dotnet_build", { project: "Game.Tests", configuration: "Staging" }), step("dotnet_test", { no_build: true }),
]);
for (const before of ["echo ", "echo  ", "sudo ", "sudo  ", "cat .env ", "cat .env  ", "cat .env\ud83d ", "sudo \ude00"]) {
  // The refusals and the failure cut a long command at 200 units, in the middle of a character or not.
  await on(`a long line of ${JSON.stringify(before)}`, [step("shell_exec", { command: before + "\u{1F600}".repeat(120) }, [{ throws: refused }])]);
}

// ─── drawn ───

const PROJECTS = ["Game.Core", "Game.Core/Game.Core.csproj", "./Game.Tests", "$T/Game.Tests", "linked", "'My Tests'", "\"My Tests/a.sln\"", "$B/alias/Game.Core", "x.dll", "bin/T.EXE", "..", "''", "$X", "gone", "$B/source/Game.Core"];
const OPTIONS = ["--no-build", "--no-build=true", "--No-Build", "-c Release", "-c", "-c ''", "-c:", "-c:Release", "-c=Staging", "--configuration Release", "--configuration:", "--configuration=Debug", "-p:Configuration=Release", "-p A=1", "--property X", "-f net8.0", "--filter 'a b'", "--filter=x", "-v q", "-v:q", "-", "--", "--a:b=c", "-l trx", "--os linux", "--nologo", "# x", "'-c' \"Release\"", "\\-c Release"];
const REDIRECTS = ["> /dev/null", "> log.txt 2>&1", "2>&1", "2> e.txt", "< in.txt", "&> all.txt", "| tail -3", "| tee log.txt", "&"];
const dotnet = (): string => {
  const words = [pick(["dotnet", "dotnet", "dotnet", "dotnet", "/usr/bin/dotnet", "DOTNET.EXE", "A=1 dotnet", "A=1 B= dotnet", "env dotnet", "'dotnet'", "d\\otnet", "time dotnet", "dotnetx", "(dotnet"]), pick(["build", "build", "test", "test", "test", "vstest", "restore", "Build", "'test'"])];
  if (chance(0.6)) words.push(pick(PROJECTS));
  while (chance(0.45)) words.push(pick([...OPTIONS, pick(PROJECTS)]));
  if (chance(0.2)) words.push(pick(REDIRECTS));
  return words.join(pick([" ", " ", "  "]));
};
const shellLine = (): string => {
  const parts = Array.from({ length: 1 + below(3) }, () =>
    pick([dotnet, dotnet, dotnet, () => `cd ${pick([...PROJECTS, "-", "-P Game.Core", "/d Game.Core", "/D", ""])}`, () => pick(["true", "echo done", "", "{ dotnet build; }", "CD Game.Core"])])());
  return parts.join(pick([" && ", " && ", "; ", " || ", "\n", " & ", " | "]));
};
const outputs = ["", "", "ok\n", `${ERROR}\n`, "x : error : none\r\n", "  : error MSB1: m\n", "p: warning CS1: w\n", "a(1,2): warning CS2: w2\nb(3,4): error E9: e\r\n", "error CS1: no colon before\n", "\u2028z: error : after a separator\n", "[FAIL] T\n", "  \n"];
const report = (i: number): Entry => ({ path: `${pick(["", "", "d/", "d/e/"])}${i}.trx`, text: chance(0.12) ? pick(["", "<Counters>", "<Counters total=\"2\"", "<CountersX total=\"2\"/><Counters total='3'/>"])
  : trx(pick([0, 1, 2, 5, "", "x", "1e2", " 3 ", "0x2", "&#50;", "-1", "Infinity", 2.5]), pick([0, 1, 2]), pick([0, 0, 1, 2]), ...Array.from({ length: below(3) }, (_, j) =>
    result(pick([`T${j}`, "", "a&lt;b&amp;gt;", "&#xD83D;&#xDE00;", "&#x110000;&#0;&bad;&QUOT;"]), pick(["Failed", "Error", "Timeout", "Aborted", "Passed", "failed", "&#70;ailed", ""]), pick([undefined, "", " \n ", "a\r\nb\n\r\nc\r", "x".repeat(599) + "😀\ny", "&#xA;m&#13;&#10;n"])))) });
const played = (): Played => ({
  ...(chance(0.7) ? { out: some(outputs, 3).join("") } : {}), ...(chance(0.3) ? { err: some(outputs, 2).join("") } : {}),
  ...(chance(0.45) ? { code: pick([1, 1, 2, 134, 255]) } : {}), ...(chance(0.05) ? { signal: "SIGTERM" } : {}),
  ...(chance(0.05) ? { error: { message: "spawn x EACCES", code: "EACCES" } } : {}), ...(chance(0.04) ? { throws: refused } : {}),
  ...(chance(0.6) ? { reports: Array.from({ length: below(4) }, (_, i) => report(i)) } : {}),
});
const drawnStep = (): Step => {
  const bare = (s: string) => s.replace(/['"]/g, "");
  const context = chance(0.3) ? { ...(chance(0.6) ? { project: pick(["$B/alias", "$T/Game.Core", "$B/gone", "$T"]) } : {}), ...(chance(0.5) ? { source: pick(["$B/source", "$T", "", "$T/Game.Core"]) } : {}), ...(chance(0.1) ? { aborted: true as const } : {}), ...(chance(0.05) ? { readOnly: true as const } : {}) } : undefined;
  const chosen = {
    ...(chance(0.5) ? { project: bare(pick(PROJECTS)) } : {}), ...(chance(0.35) ? { configuration: pick(["Release", "Debug", "Staging", "R.1-x_y", "é", "1a", " Debug", null]) } : {}),
  };
  const roll = next();
  if (roll < 0.55) {
    const command = shellLine();
    const answer = played();
    // The refusal cuts the command at 200 units, and the folder's name is not as long elsewhere.
    if (command.length + 100 * (command.split(/\$[TB]/).length - 1) > 200) delete answer.throws;
    return step("shell_exec", {
      command, ...(chance(0.15) ? { ok_exit_codes: pick([[0, 1], [1], [134, 0], []]) } : {}), ...(chance(0.15) ? { working_directory: bare(pick([...PROJECTS, "$B/source"])) } : {}),
      ...(chance(0.1) ? { timeout_ms: pick(["1e3", 99.9, 100, 600000.5, "0x3e8", [], [500], true, "x"]) } : {}),
    }, [answer], context);
  }
  return roll < 0.75
    ? step("dotnet_build", { ...chosen, ...(chance(0.3) ? { restore: pick([false, true, "false", 0, null]) } : {}) }, [played()], context)
    : step("dotnet_test", { ...chosen, ...(chance(0.6) ? { no_build: pick([true, true, false, "false", 0, []]) } : {}), ...(chance(0.2) ? { filter: pick(["a", "", 0, ["x"]]) } : {}) }, [played()], context);
};
for (let i = 0; i < sequences!; i += 1) await on(`sequence ${i}`, Array.from({ length: 2 + below(8) }, drawnStep));

const TREE = ["a.txt", ".env", "sub/.env", "/etc/x.pem", "../.ssh/config", "a\nb", "é.key", ".strada-lease-owner.json", ".strada-lease-seed.json", "sub/.strada-lease-seed.json", "hosts.yml", ".git/config", " .env", "config/secrets.json"];
const nul = (): string => some(TREE, 4).map((n) => `${n}\0`).join("") + (chance(0.1) ? pick(TREE) : "");
const HASHES = ["a".repeat(40), "^" + "0f".repeat(20), "9".repeat(64), "a".repeat(39), "A".repeat(40), "--", "", " ", "b".repeat(65)];
const TEXTS = ["", "x\n", "fatal: bad\n", " \n", "## main\n", "https://u:p@h/x http://a:b@c@d ://:x@y\n", "ssh://k:\n@h", "M a\r\n", "main\n", " origin \r\n", "$1$&\n"];
const texts = (): string => some(TEXTS, 3).join("");
const answers = (stdouts: (() => string)[]): Played[] => stdouts.map((stdout) => ({
  out: stdout(), ...(chance(0.25) ? { err: texts() } : {}), ...(chance(0.1) ? { code: pick([1, 128]) } : {}), ...(chance(0.01) ? { signal: "SIGKILL" } : {}), ...(chance(0.01) ? { throws: refused } : {}),
}));
const top = (): string => pick(["$T\n", "$T\n", "$T\n", "$T/sub\n", "$T", " $T \r\n", "/\n"]);
const ref = (): string => some(HASHES, 3).join("\n");
const values = (): unknown => pick<unknown>(["a.txt", "sub/", "dir\\f", "a b", " -x", "--", "x;y", "HEAD~1", "HEAD:.env", "main..dev", "\u001fz\u0085", "\u007f", "é\u0080", "\u2003", "!x", 0, 3, false, true, null, [], ["a"], ["a", "b"], {}, "@", ":(top)x", ".env", "$T/.env", "sub/../.ssh/id"]);
const flag = (): unknown => pick<unknown>([true, false, "no", 0, 1, null, []]);
const TAG_LINE = "On main: ";
const gitCalls: Record<string, () => [Record<string, unknown>, Played[]]> = {
  git_status: () => [{ a: 1 }, answers([texts])],
  git_diff: () => {
    const withRef = chance(0.5);
    const quiet = chance(0.4);
    return [{ ...(chance(0.4) ? { staged: flag() } : {}), ...(withRef ? { ref: values() } : {}), ...(chance(0.4) ? { path: values() } : {}) },
      answers([...(withRef ? [ref, () => ""] : []), top, quiet ? () => "a.txt\0" : nul, ...(quiet ? [] : [chance(0.6) ? () => "a.txt\0" : nul]), texts])];
  },
  git_log: () => [{ ...(chance(0.6) ? { count: pick<unknown>([values(), 1, 0, -3, 100, 101, "7", "7.5", 7.5, " 8 ", "", true, 1e400, "1e2"]) } : {}), ...(chance(0.6) ? { format: pick<unknown>(["oneline", "short", "full", "Full", values(), { a: [1, "\ud800"] }]) } : {}), ...(chance(0.4) ? { path: values() } : {}) }, answers([texts])],
  git_commit: () => {
    const files = chance(0.65);
    const plain = () => pick(["a.txt\0", "a.txt\0", "", nul()]);
    return [{ message: pick<unknown>(["m", " two\nlines \n", "-x", values()]), ...(files ? { files: pick<unknown>([".", ["a.txt", "sub/"], [], values(), [values(), values()], ["a", null, 3]]) } : {}) },
      [...answers([top, ...(files ? [plain, plain, () => some([...TREE.map((n) => ` ${n}`), ".strada-lease-owner.json"], 3).join("\n"), texts] : []), nul, texts]), { code: pick([1, 1, 1, 0]) }, ...answers([texts])]];
  },
  git_branch_list: () => [{}, answers([texts])],
  git_branch: () => [{ ...(chance(0.8) ? { action: pick<unknown>(["list", "create", "checkout", "delete", "List", values()]) } : {}), ...(chance(0.8) ? { name: values() } : {}) }, answers([texts])],
  git_push: () => {
    const branch = chance(0.5);
    return [{ ...(chance(0.5) ? { remote: pick<unknown>(["origin", " up ", values()]) } : {}), ...(branch ? { branch: pick<unknown>(["dev", values()]) } : {}), ...(chance(0.4) ? { set_upstream: flag() } : {}) },
      answers([...(branch ? [() => pick(["dev\n", " x\n", "", "a\nb\n"])] : []), () => some(["origin\n", "up\r\n", "\n", "a.txt\n"], 4).join(""), texts])];
  },
  git_stash: () => {
    // The checkout "/w6/c": its tag is the start of the SHA-256 of that path.
    const list = () => some([`${TAG_LINE}[git_stash 6b9b1a2f0a77]\n`, "WIP on main\n", `${TAG_LINE}[git_stash ${CHECKOUT}]\n`, `x [git_stash ${CHECKOUT}]\n`, `[git_stash ${CHECKOUT}] \n`, "\n"], 4).join("");
    const at = () => "/w6/c\n";
    const action = pick<unknown>(["push", "push", undefined, "pop", "drop", "list", "clear", values()]);
    const pushes = action === undefined || action === null || action === "push";
    return [{ ...(action === undefined ? {} : { action }), ...(chance(0.4) ? { message: values() } : {}) }, answers(pushes ? [at, list, texts, at, list] : [at, list, texts])];
  },
};
import { createHash } from "node:crypto";
const CHECKOUT = createHash("sha256").update("/w6/c").digest("hex").slice(0, 12);
const GIT_FILES: Entry[] = [{ path: "a.txt", text: "x" }, { path: "../lease/.strada-lease-owner.json", text: "{\"projectRoot\":\"$T\"}" }];
for (let i = 0; i < gits!; i += 1) {
  const tool = pick(Object.keys(gitCalls));
  const [input, list] = gitCalls[tool]!();
  const context = chance(0.2) ? { ...(chance(0.4) ? { readOnly: true as const } : {}), ...(chance(0.3) ? { aborted: true as const } : {}), ...(chance(0.6) ? { project: pick(["$B/lease", "$T/sub", "$B/gone"]) } : {}) } : undefined;
  const env = chance(0.1) ? { GIT_TERMINAL_PROMPT: "1", XDG_CONFIG_HOME: "$B/x", SSH_AUTH_SOCK: "", GIT_SSH_COMMAND: "no", SHELL_EXEC_ENV_PASSTHROUGH: " GIT_TERMINAL_PROMPT ,ZZ" , ZZ: "z" } : undefined;
  await on(`${tool} ${i}`, [step(tool, input, list, context)], { files: GIT_FILES, ...(env ? { env } : {}) });
}
record.write();

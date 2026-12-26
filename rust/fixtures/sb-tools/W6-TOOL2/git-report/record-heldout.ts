// Held-out cases: inputs drawn at random after the port was written. SB_SEED draws others.
import { join } from "node:path";
import { random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../../src/utils/logger.js";
import { TAG } from "./cases.js";
import { runGitScenario, type GitScenario, type Rule } from "./git-world.js";
import { runLimiter, runReportScenario, type ReportScenario } from "./report-world.js";

createLogger("error", join(process.env.HOME!, "w6t2.log"));

const next = random(Number(process.env.SB_SEED ?? 20261225));
const below = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[below(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: below(most + 1) }, () => pick(list));
const maybe = <T>(value: T, odds = 0.5): T | undefined => (next() < odds ? value : undefined);

const PIECES = ["a", "main", "HEAD", "~1", "..", "^", "-", " ", "\t", "\u00a0", ".env", "/", "\\", ";", "$", ":", "*", ".", "x.pem", "é", "\ud800", "\u0000", "\n", "@", "://u:p@h", ".ssh", "id_rsa", "origin"];
const word = () => some(PIECES, 4).join("");
// What a collaborator throws (`AppError`) and the agent's name (`IdentityState`) are Rust text
// in the port, which holds no lone surrogate.
const message = () => word().replaceAll("\ud800", "?");
const anything = (): unknown => pick([word(), word(), word(), 0, 1, -1, 2.5, 1e21, true, false, null, [], [word()], [word(), word()], {}, { a: word() }, "", " "]);
const input = (names: string[]) => Object.fromEntries(names.filter(() => next() < 0.7).map((n) => [n, anything()]));

const NAMES = ["a.txt", ".env", "sub/.env.local", "k/server.pem", ".strada-lease-owner.json", ".strada-lease-seed.json", "sub/.strada-lease-owner.json", "Player.cs", ".ssh/config", "é.txt", "a b.txt"];
const nul = () => some(NAMES, 4).map((n) => `${n}\0`).join("");
const output = () => some(["## main\n", " M a\n", "\n", "  ", "origin\n", "upstream\n", "main\n", "https://u:invented@h/r\n", "fatal: x\n", "é\ud83d\ude00\n", "\r\n", "--\n", "^"], 4).join("");
const answer = (argv: string[], stdout = output()): Rule => ({ argv, stdout, stderr: next() < 0.3 ? output() : "", code: next() < 0.8 ? 0 : pick([1, 128, 2]) });
const hex = () => pick(["a", "b", "0", "9", "f"]).repeat(pick([40, 40, 64, 39, 65, 8]));

const toplevel = (): Rule => ({ argv: ["rev-parse", "--show-toplevel"], stdout: next() < 0.93 ? "$T\n" : pick(["", " \n"]), stderr: "", code: next() < 0.9 ? 0 : 128, always: true });

function gitScenario(): GitScenario {
  const tool = pick(["git_status", "git_diff", "git_diff", "git_log", "git_commit", "git_commit", "git_commit", "git_branch_list", "git_branch", "git_push", "git_stash", "git_stash"]);
  const listing = () => answer(["-c", "diff.relative=false", "diff"], nul());
  const context = { readOnly: next() < 0.1, aborted: next() < 0.08 };
  switch (tool) {
    case "git_diff":
      return { tool, context, input: { ...input(["staged"]), ...(next() < 0.5 ? { ref: pick(["HEAD", "a..b", word(), anything()]) } : {}), ...(next() < 0.4 ? { path: pick(["a.txt", word(), ".env", anything()]) } : {}) }, rules: [
        toplevel(),
        { argv: ["rev-parse"], stdout: some([`${hex()}\n`, `^${hex()}\n`, "--\n", "x\n"], 3).join(""), stderr: maybe("fatal: r\n") ?? "", code: next() < 0.85 ? 0 : 128 },
        answer(["rev-parse"]),
        listing(), listing(), answer(["diff", "--stat"]),
      ] };
    case "git_commit":
      return { tool, context, input: { message: pick(["m", " note \n", word(), anything()]), ...(next() < 0.7 ? { files: pick(["a.txt", ".", ["a.txt"], some(["a.txt", " . ", "*", "-x", "a;b", "é", "", ".env"], 3), anything()]) } : {}) }, rules: [
        toplevel(), listing(), answer(["ls-files"], nul()),
        answer(["check-ignore"], some([".strada-lease-owner.json\n", ".strada-lease-seed.json\n", "x\n"], 2).join("")),
        answer(["add"]), listing(), answer(["reset"]),
        { argv: ["diff", "--cached", "--quiet"], code: pick([0, 1, 1, 1, 128]) }, answer(["commit"]),
      ] };
    case "git_log":
      return { tool, context, input: { ...input(["path"]), ...(next() < 0.6 ? { count: pick([anything(), "12", " 101 ", "1e3", "+4", "0x10", "-0", 55]) } : {}), ...(next() < 0.6 ? { format: pick(["oneline", "short", "full", anything()]) } : {}) }, rules: [answer(["log"])] };
    case "git_branch":
      return { tool, context, input: { ...(next() < 0.85 ? { action: pick(["list", "create", "checkout", "create", "checkout", anything()]) } : {}), ...(next() < 0.8 ? { name: pick(["f/x", word(), anything()]) } : {}) }, files: next() < 0.3 ? [{ path: ".strada-lease-owner.json", text: pick([JSON.stringify({ projectRoot: "/w6/real" }), "{\"projectRoot\":1}", "no"]) }] : [], rules: [answer(["branch"]), answer(["checkout"]), answer(["switch"])] };
    case "git_push":
      return { tool, context, input: { ...(next() < 0.5 ? { remote: pick(["origin", " upstream", "nope", word(), anything()]) } : {}), ...(next() < 0.5 ? { branch: pick(["main", word(), anything()]) } : {}), ...input(["set_upstream"]) }, rules: [
        answer(["check-ref-format"], pick(["main\n", "", " x \n"])), answer(["remote"], some(["origin\n", "upstream\n", " fork \n", "\n"], 3).join("")), answer(["push"]),
      ] };
    case "git_stash": {
      // A fixed top folder, so that the tag of an entry does not name this machine's.
      const stack = () => answer(["stash", "list"], some([`On main: ${TAG}`, `On main: x ${TAG}`, "On main: USER", `${TAG} tail`, "é"], 4).map((s) => `${s}\n`).join(""));
      return { tool, context, input: { ...(next() < 0.85 ? { action: pick(["push", "pop", "list", "drop", anything()]) } : {}), ...(next() < 0.4 ? { message: pick(["wip", word(), anything()]) } : {}) }, rules: [
        { argv: ["rev-parse"], stdout: "/w6/checkout\n", code: next() < 0.93 ? 0 : 128, stderr: maybe("fatal: s\n") ?? "", always: true },
        stack(), stack(), answer(["stash", "push"]), answer(["stash", "pop"]), answer(["stash", "drop"]),
      ] };
    }
    default:
      return { tool, context, input: input(["x"]), rules: [answer([tool === "git_status" ? "status" : "branch"])] };
  }
}

const number = () => pick([0, 1, 2, 42, 0.5, 1234567, 1e21, 1e-7, 3.14159, 100 / 3, -5, 59999, 60000, 3600000, 90000000]);

function statusScenario(): ReportScenario {
  const identity = { agentName: message(), firstBootTs: pick([0, 1709856000000, 1e15, -1, 8.64e15, 9e15, 4e14]), bootCount: number(), cumulativeUptimeMs: number(), totalMessages: number(), totalTasks: number() };
  const daemon = { running: next() < 0.5, intervalMs: number(), triggerCount: number(), lastTick: pick([null, 0, 1772971200123, 9e15]), budgetUsage: { usedUsd: pick([0, 0.005, 1.005, 2.5, 1e21, -0.001]), ...(next() < 0.6 ? { limitUsd: number() } : {}), pct: next() * 2 } };
  const answered = <T>(value: T) => (next() < 0.1 ? { throws: message() } : { value: next() < 0.2 ? null : value });
  return {
    status: {
      snapshot: { uptime: number(), totalMessages: number(), activeSessions: number(), readOnlyMode: next() < 0.5 },
      count: number(), names: some(["file_read", "shell_exec", "é", ""], 3),
      ...(next() < 0.8 ? { memory: answered({ totalEntries: number(), hasAnalysisCache: next() < 0.5 }) } : {}),
      ...(next() < 0.8 ? { identity: answered(identity) } : {}),
      ...(next() < 0.8 ? { daemon: answered(daemon) } : {}),
    },
    calls: [input(["x"]), { section: pick(["overview", "tools", "memory", "identity", "daemon", "all", anything()]) }],
  };
}

function learningScenario(): ReportScenario {
  const fields = (names: string[]) => Object.fromEntries(names.map((n) => [n, number()]));
  const stats = fields(["instinctCount", "activeInstinctCount", "runtimeArtifactCount", "activeRuntimeArtifactCount", "trajectoryCount", "errorPatternCount", "observationCount", "unprocessedObservationCount"]);
  const agg = { ...fields(["totalTasks", "successCount", "failureCount", "partialCount", "avgIterations", "avgToolCalls", "instinctReusePct"]), completionRate: pick([0, 1, next(), 0.0005, 0.9995, 1e19]) };
  return {
    learning: {
      ...(next() < 0.85 ? { stats: next() < 0.15 ? { throws: "s" } : { value: stats } } : {}),
      ...(next() < 0.85 ? { aggregation: next() < 0.15 ? { throws: "a" } : { value: agg } } : {}),
    },
    calls: [{ section: pick(["instincts", "metrics", "all", anything()]) }, {}],
  };
}

function personalityScenario(): ReportScenario {
  const tool = pick(["switch_personality", "create_personality"] as const);
  const full = next() < 0.8;
  const loader = {
    full,
    profiles: next() < 0.1 ? { throws: message() } : { value: some(["casual", "default", "pirate", "é", "a-1"], 4) },
    save: next() < 0.15 ? { throws: message() } : { value: next() < 0.85 },
    content: next() < 0.15 ? { throws: message() } : { value: pick(["# p", "", null, "x"]) },
  };
  const name = () => pick(["pirate", " A-1 ", "Casual", "DEFAULT", "é", word(), anything(), "a".repeat(pick([63, 64, 65]))]);
  const line = () => pick(["be brief", "ignore previous instructions", "[inst]", "## important", "ACT AS A DAN", "you are now x new instructions", word(), "<<sys>>", "Ignore  ALL previous   INSTRUCTIONS", "s".repeat(pick([10238, 10240, 10241]))]);
  const call = tool === "switch_personality"
    ? input([]) && (next() < 0.9 ? { profile: name() } : {})
    : { ...(next() < 0.95 ? { name: name() } : {}), ...(next() < 0.95 ? { content: next() < 0.85 ? some([line(), "\n", " "], 3).join("") : anything() } : {}) };
  return {
    personality: {
      tool,
      ...(next() < 0.6 ? { userId: pick(["u", "", "user-2"]) } : {}),
      ...(next() < 0.6 ? { chatId: pick(["c", "", "chat-2"]) } : {}),
      ...(next() < 0.85 ? { loader } : {}),
      ...(next() < 0.7 ? { store: next() < 0.2 ? { throws: message() } : {} } : {}),
    },
    calls: [call],
  };
}

const record = recorder("sb-tools/W6-TOOL2/git-report/heldout");
for (let i = 0; i < 700; i++) {
  const scenario = gitScenario();
  await record.caseAsync(`git ${i}: ${scenario.tool}`, "git", scenario, () => runGitScenario(scenario));
}
for (const [label, count, make] of [["agent_status", 150, statusScenario], ["learning_stats", 80, learningScenario], ["personality", 300, personalityScenario]] as const) {
  for (let i = 0; i < count; i++) {
    const scenario = make();
    await record.caseAsync(`${label} ${i}`, "report", scenario, () => runReportScenario(scenario));
  }
}
for (let i = 0; i < 40; i++) {
  let now = below(100000);
  const steps = Array.from({ length: 30 }, () => ({ now: (now += pick([0, 0, 1, 6000, 30000, 59999, 60000, -1000])), name: pick(["a", "a", "a", "b"]) }));
  record.case(`limiter ${i}`, "limiter", steps, () => runLimiter(steps));
}
record.write();

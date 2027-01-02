// Records whole delegations of the original (`world.ts`) over drawn deployments: which provider
// and model a tier resolves to among several, with their credentials, prices, health, chain and
// overrides, and what the delegation tool makes of a model's odd arguments. SB_SEED draws others.
// Run through record.mjs.
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { quietLog, run, type Scenario } from "./world.js";

const scratch = mkdtempSync(join(tmpdir(), "del1-"));
quietLog(join(scratch, "strada.log"));
const seed = Number(process.env.SB_SEED ?? 5);
const draw = random(seed);
const int = (n: number) => Math.floor(draw() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const maybe = (p: number) => draw() < p;
const some = <T>(list: readonly T[], p: number) => list.filter(() => maybe(p));

const KEY = "sink";
/** Credentials that are no API key; the token opens nothing. */
const SUBSCRIPTIONS: Record<string, string>[] = [
  { anthropicAuthMode: "claude-subscription", anthropicAuthToken: KEY }, { anthropicAuthMode: "claude-subscription" }, { anthropicAuthToken: KEY },
  { openaiAuthMode: "chatgpt-subscription", openaiSubscriptionAccessToken: KEY, openaiSubscriptionAccountId: "account" },
  { openaiSubscriptionAccessToken: KEY }, { openaiChatgptAuthFile: "/nowhere/auth.json" },
];
const NAMES = ["groq", "deepseek", "mistral", "together", "qwen", "kimi", "openai", "claude", "anthropic", "gemini", "opencode", "opencode2", "openrouter", "ollama", "nowhere", "fireworks", "minimax"];
const MODELS = ["bird-4", "owl-70b", "finch-mini", "bird-4:free"];
const TIERS = ["local", "cheap", "standard", "premium"];
const spelled = (name: string) => (maybe(0.1) ? ` ${name.toUpperCase()} ` : name);
const spec = (): string => {
  if (maybe(0.45)) return pick(["auto", "auto", "auto:", "AUTO", "", "  ", ":bird-4", "auto:bird-4"]);
  const name = spelled(pick(NAMES));
  return pick([name, `${name}:${pick(MODELS)}`, `${name}: ${pick(MODELS)} `, `${name}:`]);
};
const types = (): Scenario["types"] => {
  const name = pick(["code_review", "deep_analysis", "documentation", "implementation", "debug_run", "plan_it", "misc", "DECODE", "Preview_plan", "", "a b"]);
  return [{ name, tier: pick(TIERS), timeoutMs: maybe(0.8) ? 60_000 : pick([0, -5, 0.5, 1500.75, 2 ** 31 + 5, 400_000]), maxIterations: maybe(0.8) ? 4 : pick([1, 0, -1, 1.5]), ...(maybe(0.2) ? { systemPrompt: pick(["", "Look hard."]) } : {}) }];
};
const drawn = (n: number): Scenario => {
  const credentials: Record<string, Record<string, string>> = {};
  for (const name of some(NAMES, 0.35)) credentials[maybe(0.06) ? name.toUpperCase() : name] = ["openai", "claude", "anthropic"].includes(name) && maybe(0.5) ? pick(SUBSCRIPTIONS) : maybe(0.85) ? { apiKey: KEY } : pick<Record<string, string>>([{}, { apiKey: "" }]);
  const catalog: Record<string, Record<string, unknown>> = {};
  for (const id of [...MODELS, "llama3.3", "deepseek-chat"]) {
    if (maybe(0.6)) catalog[id] = {
      contextWindow: pick([8192, 200_000, 1_000_000, 3_000_000]), ...(maybe(0.5) ? { maxOutputTokens: 64_000 } : {}),
      ...(maybe(0.7) ? { inputPricePerMillion: pick([0, 0.5, 1, 3, 12]) } : {}), ...(maybe(0.7) ? { outputPricePerMillion: pick([0, 0.5, 3, 7, 8, 60]) } : {}),
      supportsVision: maybe(0.5), supportsThinking: maybe(0.5), supportsToolCalling: maybe(0.8), supportsStreaming: true,
    };
  }
  const [type] = types()!;
  return {
    name: `drawn ${n}`, calls: [{ type: type!.name }], types: [type!],
    tiers: Object.fromEntries(TIERS.map((tier) => [tier, spec()])),
    credentials,
    apiKeys: Object.fromEntries(some(NAMES, 0.12).map((name) => [name, pick([KEY, KEY, ""])])),
    ...(maybe(0.4) ? { models: Object.fromEntries(some(NAMES, 0.4).map((name) => [name, pick([...MODELS, ""])])) } : {}),
    ...(maybe(0.3) ? { baseUrls: Object.fromEntries(some(NAMES, 0.4).map((name) => [name, `http://${name}.test/v1`])) } : {}),
    ...(maybe(0.35) ? { locals: some(["ollama", " OLLAMA ", "groq", ""], 0.5) } : {}),
    ...(maybe(0.4) ? { chain: some(NAMES, 0.3).map(spelled), exhaustive: maybe(0.75) } : {}),
    ...(maybe(0.5) ? { catalog } : {}),
    ...(maybe(0.25) ? { catalog, seatPrices: Object.fromEntries(some(NAMES, 0.5).map((name) => [`${name}::${pick(MODELS)}`, { input: pick([0, 1, 5]), output: pick([0, 2, 20]) }])) } : {}),
    ...(maybe(0.4) ? { health: some(NAMES, 0.25).map((name): [string, string] => [pick(["recordQuotaExhausted", "recordOverloaded", "recordFailure", "recordOverloadedShort"]), name]) } : {}),
    ...(maybe(0.25) ? { overrides: [[pick([type!.name, ...TIERS]), pick(TIERS)]] as [string, string][] } : {}),
    selection: maybe(0.35),
    // A scenario drawn here has a history or a refusal, not both; the named ones below have both.
    ...(maybe(0.2) ? { answers: [{ status: 400 }, { text: "Done at last." }] } : maybe(0.1) ? { answers: [{ text: "Slow.", delayMs: 1200 }] } : maybe(0.12) ? { history: Array.from({ length: 1 + int(4) }, () => pick(["timeout", "ok"])) } : {}),
    ...(maybe(0.2) ? { cap: pick([0, 0.5, 1.005, -1]), spent: pick([0, 0.4, 0.5, 1.004, 2]) } : {}),
    ...(maybe(0.15) ? { caller: pick(["tree", "link", "gone"] as const), lease: { written: [] } } : {}),
    ...(maybe(0.15) ? { liveBudget: { costUsd: pick([1, 0.0001, 0]), outputTokens: pick([100_000, 150, 0]) } } : {}),
    showBrief: true,
  };
};
const scenarios: Scenario[] = Array.from({ length: process.env.SB_SEED === undefined ? 40 : 160 }, (_, n) => drawn(n));

const INPUTS: [string, Record<string, unknown>][] = [
  ["strings", { task: "Check the parser module.", context: "The API changed." }],
  ["no task", {}], ["a null task", { task: null }], ["a number", { task: 5, context: 7 }], ["false", { task: false, context: false }],
  ["lists", { task: ["a", ["b"]], context: ["c", null, "d"] }], ["objects", { task: {}, context: { a: 1 } }],
  ["a list with no text as the context", { task: "Check.", context: [] }], ["a nested list with no text", { task: "Check.", context: [[]] }], ["an empty context", { task: "Check.", context: "" }],
  ["a task with no text", { task: { toString: 1 } }], ["a context with no text", { task: "Check.", context: { toString: 1 } }],
  ["an async mode", { task: "Check.", mode: "async" }], ["a lone surrogate", { task: "a\ud83db", context: "\udc1d" }],
];
for (const [name, input] of INPUTS) {
  for (const [how, over] of [["", {}], [", selection on", { selection: true }], [", selection on and the tier overridden", { selection: true, overrides: [["cheap", "standard"]] }]] as [string, Partial<Scenario>][]) {
    scenarios.push({ name: `the tool given ${name}${how}`, calls: [{ type: "code_review", input }], lease: { written: [] }, showBrief: true, ...over });
  }
}

const audit = (what: string, more: Record<string, unknown> = {}) => ({ task: `Audit the ${what}.`, ...more });
const three = { tasks: [audit("parser"), audit("lexer", { type: "analysis", context: "It moved." }), audit("printer", { type: "nothing" })] };
const swarmed: [string, Partial<Scenario>, Record<string, unknown>][] = [
  ["three members", {}, three], ["one slot", { maxConcurrent: 1 }, three],
  ["a run's budget split", { liveBudget: { costUsd: 1, outputTokens: 90_000 } }, three],
  ["a run's budget split too small", { liveBudget: { costUsd: 0.00001, outputTokens: 3 } }, three],
  ["a cap taken by the first", { cap: 0.001, answers: [{ text: "Done.", delayMs: 500 }] }, three],
  ["a member refused twice", { answers: [{ status: 400 }, { text: "One." }, { status: 400 }, { text: "Two." }] }, three],
  ["a type with no text", {}, { tasks: [audit("parser"), audit("lexer", { type: { toString: 1 } }), audit("printer")] }],
  ["a type with no text, met while others run", { maxConcurrent: 2, answers: [{ text: "Done.", delayMs: 100 }] }, { tasks: [audit("parser"), audit("lexer"), audit("printer", { type: { toString: 1 } }), audit("linker")] }],
  ["a member refused after a history", { history: ["timeout", "ok", "ok"], answers: [{ status: 400 }, { text: "One." }, { status: 400 }, { text: "Two." }] }, three],
  ["every answer refused after a history", { history: ["timeout", "timeout", "timeout", "timeout"], answers: [{ status: 400 }] }, three],
  ["a cancel on the way", { cancelAtMs: 300, maxConcurrent: 1, answers: [{ text: "Done.", delayMs: 200 }] }, three],
];
for (const [name, over, input] of swarmed) scenarios.push({ name: `swarm: ${name}`, calls: [{ type: "swarm", input }], ...over });

const record = recorder("W8-DEL1 delegation over drawn deployments");
for (const [index, scenario] of scenarios.entries()) {
  const folder = join(scratch, `scenario-${index}`);
  mkdirSync(folder);
  await record.caseAsync(scenario.name, "delegate", scenario, () => run(scenario, index, folder));
}
record.write();
process.exit(0);

// The edges of unit W5-KRN2 that `record.ts` does not draw: odd text, numbers that are none, full
// buffers, deadlines out of range and replies that settle early or late.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-kernel/W5-KRN2/edges.ts \
//     rust/fixtures/sb-kernel/W5-KRN2/edges.json
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { ConfidenceEstimator } from "../../../../src/agent-core/routing/confidence-estimator.js";
import { ConsensusManager } from "../../../../src/agent-core/routing/consensus-manager.js";
import { TaskClassifier } from "../../../../src/agent-core/routing/task-classifier.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { clean, retrieverFor, runConsensus, runGateway, runManager, runRouter, signalOf } from "./harness.js";

const seed = Number(process.env.SB_SEED ?? 77);
const next = random(seed);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
const maybe = <T>(p: number, make: () => T): T | undefined => (chance(p) ? make() : undefined);

const NOW = 1_800_000_000_000;
pin({ now: NOW, seed });
createLogger("debug", join(tmpdir(), "krn2-edges.log"));
const rec = recorder("W5-KRN2");

const TYPES = ["planning", "code-generation", "code-review", "simple-question", "conversational", "analysis", "refactoring", "destructive-operation", "debugging"] as const;
const task = () => ({ type: pick(TYPES), complexity: pick(["trivial", "simple", "moderate", "complex"] as const), criticality: pick(["low", "medium", "high", "critical"] as const) });
const PLAIN = { type: "analysis", complexity: "simple", criticality: "low" } as const;

// ─── text the classifier may meet ────────────────────────────────────────────
const classifier = new TaskClassifier();
const pad = " zzzzzzzzzzzzzzzzzzzzzz";
const PROMPTS = [
  "\u017ftructure" + pad, "chec\u212a" + pad, "p\u0131an \u0130nspect" + pad, "éfix" + pad, "fixé" + pad, "fix_it" + pad, "fix-it" + pad, "日fix本" + pad,
  "CS\u0661\u0662\u0663\u0664" + pad, "xcs0000y" + pad, "c\u017f1234" + pad, "what\u00a0is" + pad, "what\ufeffis" + pad, "what\u0085is" + pad, "what\u2028is" + pad, "what\u180eis" + pad, "whatis" + pad,
  "how\n\n does" + pad, "clean\u3000up" + pad, "cleanupx" + pad, "RE\u0053TRUCTURE" + pad, "\ud800 debug \udc00" + pad, "\ud83d\ude00".repeat(10), "\ud83d\ude00".repeat(9) + "x",
  "\ufeff\u00a0\u2029" + "x".repeat(20) + "\u3000", "\u0085" + "x".repeat(19), "\u0085" + "x".repeat(18), "x".repeat(19) + "\u200b", "x".repeat(30) + "?\u0085", "x".repeat(30) + "?\ufeff",
  "x".repeat(30) + "?\nplan", "x".repeat(30) + "\n?", "x".repeat(30) + "\u061f", "x".repeat(30) + "\uff1f", "x".repeat(30) + "\u037e", "plan " + "x".repeat(55), "plan " + "x".repeat(54), "plan " + "x".repeat(114) + "?", "plan " + "x".repeat(115),
];
PROMPTS.forEach((prompt, i) => rec.case(`classify ${i}`, "classify", { prompt }, () => classifier.classify(prompt)));

// ─── confidence and strategy with odd numbers ────────────────────────────────
const estimator = new ConfidenceEstimator();
for (const [i, n] of [NaN, Infinity, -Infinity, -1, -0, 0.5, 1.999].entries()) {
  const caps = { maxTokens: n, streaming: true, toolCalling: false, vision: false, systemPrompt: true, contextWindow: n, thinkingSupported: true, specialFeatures: ["reviewer", "reviewer"] };
  const input = { task: { ...PLAIN, complexity: "complex" as const }, providerName: "p", providerCapabilities: caps as any, agentState: { consecutiveErrors: n, stepResults: [{ success: false }, { success: true }, { success: false }], iteration: 1 }, responseLength: n };
  rec.case(`estimate ${i}`, "estimate", input, () => estimator.estimate(input));
  for (const mode of ["auto", "always"] as const) {
    const asked = { mode, threshold: 0.5, confidence: n, task: PLAIN, count: pick([2, n]) };
    rec.case(`should consult ${mode} ${i}`, "shouldConsult", asked, () => new ConsensusManager({ mode, threshold: 0.5 }).shouldConsult(asked.confidence, asked.task, asked.count));
  }
}

// ─── the gateway ─────────────────────────────────────────────────────────────
for (const [i, [name, text, ticks, error, usage]] of ([
  [" ", "\ud800", 0, null, true], ["m", "\u0000", 1, null, false], ["m", "<think>x</think>", 2, null, true], ["m", "", 5, null, true], ["\ud83d\ude00", "\ufeff", 3, "broke", false],
] as const).entries()) {
  const input = {
    name, model: "m-1", streaming: true, hasStream: true, beats: 1, ticks, turnContext: "\ud800 context", error,
    response: { text, toolCalls: [], stopReason: "end_turn", ...(usage ? { usage: { inputTokens: 1, outputTokens: 0, totalTokens: 1 } } : {}) },
  };
  await rec.caseAsync(`gateway ${i}`, "gateway", input, () => runGateway(input));
}

// ─── the retriever: ties, odd numbers and names that fold together ───────────
const ODD = [NaN, Infinity, -Infinity, -0, 0, 0.125, 0.5, 1e-9];
function trajectories(n: number) {
  return some(n, (i) => ({
    id: `t${i % 7}`,
    taskDescription: pick(["fix the save bug", "FIX the save bug!", "fix the \u0130nventory bug", "\ud800 fix save"]),
    createdAt: NOW - pick([0, 0, 1, 45, -3]) * 86_400_000,
    outcome: { success: true, replayContext: clean({
      projectWorldFingerprint: pick([undefined, "w1", "W1", "\u00a0w1\ufeff"]),
      phaseTelemetry: some(1 + int(3), () => clean({
        phase: pick(["planning", "synthesis"]), role: "executor", source: "synthesis",
        provider: pick(["\u0130x", "i\u0307x", "\ufeffkimi\u00a0", "KIMI", "\u212aimi", "groq", "groq\u0085", "\ufeff"]),
        status: maybe(0.8, () => pick(["approved", "continued", "failed", "Approved"])),
        phaseVerdictScore: maybe(0.35, () => pick(ODD)),
        timestamp: chance(0.1) ? NaN : NOW - int(3),
      })),
    }) },
  }));
}
function replays() {
  const found = trajectories(3 + int(16));
  return { trajectories: found, verdicts: [...new Set(found.map((t) => t.id))].filter(() => chance(0.5)).map((id) => [id, pick(ODD)]), limit: pick([null, 0, -1, 7.5]), failing: false };
}
for (let i = 0; i < 40; i++) {
  const input = { ...replays(), taskDescription: pick(["fix the save bug", "\u0130nventory save", "\ufeff", "!!!"]), phase: pick(["planning", "synthesis"] as const), world: pick([null, "w1", " w1"]) };
  rec.case(`signals ${i}`, "signals", input, () => {
    const trace: string[] = [];
    const signals = retrieverFor(input, trace).getSignalsForTask({ taskDescription: input.taskDescription, phase: input.phase, projectWorldFingerprint: input.world ?? undefined });
    return { signals: signals.map(signalOf), trace };
  });
}

// ─── the router: full buffers, many rows, odd scores ─────────────────────────
const NAMES = ["claude", "Claude", " claude ", "openai", "kimi", "groq", "ollama", "gemini", "opencode", "deepseek", "\u0130x", "i\u0307x", "mistral", "together", "", "__proto__", "9"];
const MODELS = ["claude-sonnet-5", "gpt-5.2", "llama3.3", "a:free", "unknown", "", "constructor"];
const caps = () => ({ maxTokens: pick([0, 8192]), streaming: chance(0.5), structuredStreaming: false, toolCalling: chance(0.5), vision: chance(0.5), systemPrompt: true, ...(chance(0.8) ? { contextWindow: pick([0, 1, 4001, 5427, 7101, 8192, 131072, 262144, 1_048_576]) } : {}), ...(chance(0.5) ? { specialFeatures: some(int(4), () => pick(["Search", "FAST-INFERENCE", "fast-inference", "local-inference", "Privacy", "cost-aware", "coding", ""])) } : {}) });
function routerSpec(count: number) {
  const names = [...NAMES].map((n) => [next(), n] as const).sort((a, b) => a[0] - b[0]).slice(0, count).map(([, n]) => n);
  const same = chance(0.3);
  const shared = caps();
  const entries = names.map((name) => clean({
    name, label: name, defaultModel: same ? "unknown" : pick(MODELS), capabilities: same ? shared : maybe(0.5, caps),
    catalogFreshnessScore: maybe(0.3, () => pick(ODD)), officialAlignmentScore: maybe(0.3, () => pick(ODD)), catalogStale: maybe(0.3, () => chance(0.5)), catalogUpdatedAt: maybe(0.2, () => 5),
  }));
  if (count > 1 && chance(0.3)) entries.push({ ...entries[0]!, label: "again", capabilities: caps() });
  return clean({
    mode: pick(["candidates", "describe", "list"]), entries, capabilities: entries.map((e: any) => [e.name, chance(0.5) ? caps() : null]),
    preset: pick(["budget", "balanced", "performance"]), phaseSwitching: pick([null, false]), cooling: maybe(0.3, () => names.filter(() => chance(0.5))),
    retriever: maybe(0.5, replays), dynamic: chance(0.3),
    intelligence: maybe(0.4, () => ({ seatPrices: null, models: MODELS.filter((m) => m && chance(0.6)).map((m) => [m, clean({ contextWindow: pick([4001, 5427, 128000]), supportsVision: chance(0.5), supportsThinking: chance(0.5), supportsToolCalling: chance(0.5), supportsStreaming: chance(0.5), inputPricePerMillion: maybe(0.6, () => pick([0, 0.1, 0.2, 0.3])), outputPricePerMillion: maybe(0.6, () => pick([0, 0.7, 1e-7])) })]) })),
    catalog: maybe(0.4, () => ({ generatedAt: NOW, assignmentVersion: 3, stale: true, degraded: true, health: { stale: true, degraded: true, freshnessScore: 0, alignmentScore: 0 }, providers: entries.map((e: any) => ({ name: `\ufeff${e.name.toUpperCase()}\u00a0`, label: "l", defaultModel: "d", model: "", active: false, capabilityDriftReasons: [] })) })),
  });
}
const KEYS = [undefined, "", "a", " a"];
const outcome = (names: string[]) => clean({
  provider: pick(names), role: pick(["planner", "executor", "reviewer"]), phase: pick(["planning", "reflecting", "synthesis"]), source: "synthesis", status: pick(["approved", "continued", "replanned", "blocked", "failed"]),
  reason: pick(["\ud800", "r", ""]), task: task(), timestamp: pick([NOW, NOW, 0, -1, NaN, 5]), identityKey: pick(KEYS), awaitsOwner: maybe(0.1, () => true),
  telemetry: maybe(0.8, () => clean({
    verifierDecision: maybe(0.5, () => pick(["approve", "continue", "replan"])), phaseVerdictScore: maybe(0.3, () => pick(ODD)), retryCount: maybe(0.3, () => pick([NaN, Infinity, 0.5, 4, 1, -0])), rollbackDepth: maybe(0.4, () => pick([NaN, -1, 0.1, 1])),
    failureFingerprint: maybe(0.6, () => pick(["\ufefff", "f", "F", "\u00a0", "g", "h", "i", "j"])), projectWorldFingerprint: maybe(0.6, () => pick(["w", "w\u0085", " w ", "v", "u", "s"])),
    inputTokens: maybe(0.5, () => pick([0.1, 0.2, 0.3, 1e6, chance(0.1) ? Infinity : 7])), outputTokens: maybe(0.5, () => pick([0.1, 0.7, 3])),
  })),
});
for (let i = 0; i < 40; i++) {
  const spec = routerSpec(pick([1, 2, 3, 5, 9, 14]));
  const names = spec.entries.map((e: any) => e.name);
  const ask = (op: string, identityKey?: string) => ({ op, task: task(), phase: pick([null, "reflecting", "planning", "synthesis", "Planning", "constructor"]), options: clean({ identityKey, taskDescription: maybe(0.7, () => pick(["fix the save bug", "\ufeff ", "\u0130nventory save"])), projectWorldFingerprint: maybe(0.5, () => "w1") }) });
  const reads = () => some(1, () => ({ op: "read", n: pick([NaN, Infinity, -Infinity, 1.9, -1.9, 0.5, -0.5, -0, 3, -97]), identityKey: pick(KEYS) ?? null }));
  const ops: any[] = [];
  const crowd = i % 20 === 0;
  for (const _ of some(crowd ? 130 : 4 + int(24), () => 0)) ops.push(crowd && chance(0.2) ? { op: "decision", decision: clean({ provider: pick(names), reason: "why", task: PLAIN, timestamp: ops.length, identityKey: pick(KEYS), shared: maybe(0.3, () => true) }) } : { op: "outcome", outcome: outcome(names) });
  for (let k = 0; k < 6; k++) ops.push(ask(pick(["resolve", "ranked", "catalog"]), pick(KEYS)), ...reads());
  await rec.caseAsync(`router ${i}`, "router", { spec, ops }, () => runRouter(spec, ops));
}
// More identities than the last-provider map holds: the least recently used one goes first.
{
  const spec = { mode: "list", entries: ["p", "q", "r"].map((name) => ({ name, label: name, defaultModel: "unknown" })), capabilities: [], preset: "balanced", phaseSwitching: null, retriever: null, dynamic: false, intelligence: null, catalog: null, cooling: null };
  const ask = (identityKey: string) => ({ op: "resolve", task: PLAIN, phase: "reflecting", options: { identityKey } });
  const ops = [...some(100, (i) => ask(`k${i}`)), ask("k0"), ask("k100"), ask("k1"), ask("k0"), ask("k2"), ask("k3"), ask("k99"), { op: "read", n: 3, identityKey: "k0" }];
  await rec.caseAsync("router identities", "router", { spec, ops }, () => runRouter(spec, ops));
}

// ─── consensus: what a reply may look like ───────────────────────────────────
const base = (over: any) => ({ config: { mode: "always", threshold: 0.5, reviewTimeoutMs: 60000 }, confidence: 0.6, task: PLAIN, original: { text: "o" }, prompt: "p", reviewer: "rev", behaviours: [], ...over });
const answer = (text: string, more: any = {}, ticks = 0) => ({ kind: "answer", ticks, response: { text, toolCalls: [], stopReason: "end_turn", ...more } });
const verify = (name: string, input: any) => rec.caseAsync(`consensus ${name}`, "consensus", input, () => runConsensus(input));
const REPLIES = [
  '{"\\u0061pproved":true}', '{"approved":true,"x":"\\ud800"}', '{"approved":true,"x":"\ud800"}', '{\u00a0"approved":true} approved', '\ufeff{"approved":true}\ufeff', '{"approved":true,}', '{"approved":true,"n":01} approved', '{"approved":true,"n":1.} approved', '{"approved":true,"n":-0,"m":1e999}',
  '{"approved":true,"x":"a\nb"} agree', "{'approved':true}", '{"approved":" \u00a0TRUE\ufeff"}', '{"approved":"TRU\u0395"}', '{"approved":1}', '{"approved":[]}', '{"agreed":false,"approved":true}', '{"agreed":true} {"approved":"nope"}', '{"agreed":true} {"other":1}', '{"__proto__":{"approved":true}} agree', '{"__proto__":{"approved":true},"approved":true}',
  '{"Approved":true}', '{"a":{"b":1}}{"approved":true}', '\\{"approved":true}', '"{" {"approved":true}', '{ " } {"approved":true}', '{"a":"\\\\"} {"approved":true}', '{{"approved":true}}', '[{"approved":true}]', '} {"approved":true} {', '{"approved":true', '{}', '{} agree',
  "`".repeat(4) + "json\n{\"approved\":true}\n" + "`".repeat(5), "``" + "```json\n" + "` agree", "```JSON5\n{\"approved\":true}```", "```{\"approved\":true}```", "{\"appr```oved\":true}", "```\r\n{\"approved\":true}\r\n```", "```\u00e9approved",
  "D\u0130SAGREE", "DISAGREE", "AGREE\u0130", "\u212aagree", "don\u2019t agree", "DON'T AGREE", "do  not agree", "not\u00a0approved", "un-approved", "a\ud800gree", "\ud800 agree", "INCORRECT but approved", "\u0000", "\u0085", "\u200b",
  '{"approved":true,"d":' + "[".repeat(5000) + "]".repeat(5000) + "}", '{"approved":true,"d":' + '{"a":'.repeat(3000) + "1" + "}".repeat(3000) + "}", "{".repeat(400) + " agree",
  "x".repeat(499) + "\ud83d\ude00 agree",
];
for (const [i, text] of REPLIES.entries()) await verify(`reply ${i}`, base({ behaviours: [answer(text)] }));
for (const [i, original] of [
  { text: "" }, {}, { toolCalls: [] }, { text: "", toolCalls: [] }, { text: "\ud83d\ude00".repeat(501) }, { text: "x" + "\ud83d\ude00".repeat(501), toolCalls: [{ name: "a", input: {} }] },
  { toolCalls: [{ name: "\ud83d\ude00", input: { b: 1, 10: 1, 9: { z: [1e21, 1e-7, 0.1] }, "\ud800": "\udc00\u2028\u007f", "": null } }, { name: "", input: { k: "\ud83d\ude00".repeat(120) } }] },
].entries()) {
  await verify(`original ${i}`, base({ original, prompt: "\ud83d\ude00".repeat(150) + "x\ud800" + "\ud83d\ude00".repeat(120), behaviours: [answer("agree")] }));
  await verify(`original again ${i}`, base({ confidence: 0.1, original, prompt: "x" + "\ud83d\ude00".repeat(160), behaviours: [answer("second"), answer("agree")] }));
}
for (const [i, more] of [
  { usage: { inputTokens: -0, outputTokens: 0, totalTokens: 0 } }, { usage: { inputTokens: 0.1, outputTokens: 0.2, totalTokens: 0, cacheReadInputTokens: -0 }, auxiliaryUsage: { inputTokens: 0.2, outputTokens: 0.1, totalTokens: 0 } },
  { auxiliaryUsage: { inputTokens: 3, outputTokens: 4, totalTokens: 7, cacheCreationInputTokens: 1 } }, { servedBy: { provider: "", model: "" }, usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } }, { servedBy: { provider: "x" } },
].entries()) await verify(`spend ${i}`, base({ behaviours: [answer("agree", more)] }));

// ─── consensus: when a reply settles, and deadlines out of range ─────────────
const call = { id: "c", name: "n", input: {} };
for (const reviewTimeoutMs of [0, -1, NaN, 60000]) {
  for (const ticks of [0, 1, 2, 3, 6]) {
    const config = { mode: "always", threshold: 0.5, reviewTimeoutMs };
    const text = pick(["agree", "", "<think>half", "second"]);
    await verify(`settles ${reviewTimeoutMs} ${ticks}`, base({ config, behaviours: [answer(text, {}, ticks)] }));
    await verify(`settles twice ${reviewTimeoutMs} ${ticks}`, base({ config, confidence: 0.1, behaviours: [answer("second", {}, ticks), answer("agree", {}, 6 - ticks)] }));
    await verify(`fails ${reviewTimeoutMs} ${ticks}`, base({ config, behaviours: [{ kind: "throwUsage", ticks, message: "", usage: { inputTokens: pick([0, -1, 2]), outputTokens: pick([0, 0.5]), totalTokens: 0 } }] }));
    await verify(`fails second ${reviewTimeoutMs} ${ticks}`, base({ config, confidence: 0.1, behaviours: [answer("", { toolCalls: chance(0.5) ? [call] : [] }), { kind: "throw", ticks, message: "\ud83d\ude00 broke" }] }));
  }
}
for (const reviewTimeoutMs of [0.5, 1.5, 2 ** 31, 1e21, Infinity]) {
  for (const kind of ["hang", "rejectOnAbort"]) await verify(`deadline ${reviewTimeoutMs} ${kind}`, base({ config: { mode: "always", threshold: 0.5, reviewTimeoutMs }, behaviours: [{ kind, message: "aborted" }] }));
}
for (const kind of ["hang", "rejectOnAbort"]) await verify(`deadline second ${kind}`, base({ config: { mode: "always", threshold: 0.5, reviewTimeoutMs: 40 }, confidence: 0.1, behaviours: [answer("one", { usage: { inputTokens: 1, outputTokens: 2, totalTokens: 3 } }), { kind, message: "aborted" }] }));
await verify("reply on the deadline", base({ config: { mode: "always", threshold: 0.5, reviewTimeoutMs: 40 }, behaviours: [{ ...answer("agree"), kind: "late", ms: 40 }] }));
await verify("reply past the deadline", base({ config: { mode: "always", threshold: 0.5, reviewTimeoutMs: 20 }, behaviours: [{ ...answer("agree"), kind: "late", ms: 300 }] }));

// ─── the router over the real provider manager and health registry ────────────
// Last, since its lines fill the log ring.
const SEATS = ["claude", "openai", "deepseek", "groq", "mistral", "kimi", "gemini", "opencode"];
for (let i = 0; i < 24; i++) {
  const input = {
    start: 4_000_000_000_000,
    keyed: SEATS.filter(() => chance(0.6)),
    overrides: SEATS.filter(() => chance(0.2)).map((name) => [name, pick(["own-model", "big:free"])]),
    order: some(int(5), () => pick([...SEATS, "anthropic", "OpenAI", " groq ", "ollama"])),
    strict: chance(0.3), ollama: chance(0.3),
    listed: SEATS.filter(() => chance(0.4)).map((name) => [name, ["own-model", "picked"]]),
    preset: pick(["budget", "balanced", "performance"]),
    ops: some(14, () => {
      const op = pick(["prefer", "fails", "fails", "quota", "resolve", "resolve", "ranked", "catalog", "catalog"]);
      const after = pick([0, 1, 1000, 1000, 61_000, 3_600_000, 90_000_000]);
      const name = pick(SEATS);
      if (op === "prefer") return clean({ op, after, chat: pick(["c1", "c2"]), name: pick([name, "anthropic", "Claude"]), model: maybe(0.6, () => pick(["picked", "own-model"])), pin: chance(0.4) });
      if (op === "fails" || op === "quota") return { op, after, name };
      return { op, after, task: task(), phase: pick([null, "reflecting", "planning"]), options: clean({ identityKey: pick([undefined, "c1", "c2", ""]) }) };
    }),
  };
  rec.case(`manager ${i}`, "manager", input, () => runManager(input));
}

rec.write();

// Records the files of unit W1-VAL at their exports. Cases replay in the order they were
// recorded: the cost model and the logger keep state.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-values/record-values.ts \
//     rust/fixtures/sb-values/values.json
//
// `SB_SEED` draws other random inputs; `values-heldout.json` was made with one after the port.
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../src/utils/logger.js";
import * as key from "../../../src/agents/autonomy/terminal-key.js";
import * as outcome from "../../../src/agents/autonomy/terminal-outcome.js";
import { STRADA_API } from "../../../src/agents/context/strada-api-reference.js";
import { STRADA_WORK_DIVISION } from "../../../src/agents/context/strada-work-division.js";
import { stripLeakedReasoning } from "../../../src/agents/leaked-reasoning.js";
import { LEASE_SIDECAR_FILES } from "../../../src/agents/multi/workspace-lease-sidecar-files.js";
import { getResilienceMessage, renderingsOf, type MessageKey } from "../../../src/agents/resilience-messages.js";
import { negationBefore, type Governed } from "../../../src/campaign/negation-scope.js";
import * as channel from "../../../src/channels/channel-spec.js";
import { FILE_ATTACHMENT_PLACEHOLDERS } from "../../../src/common/attachment-placeholders.js";
import * as constants from "../../../src/common/constants.js";
import * as cost from "../../../src/common/cost-model.js";
import { AppError, ProviderError, ValidationError, setupGlobalErrorHandlers } from "../../../src/common/errors.js";
import * as launcher from "../../../src/common/launcher-guidance.js";
import * as setup from "../../../src/common/setup-contract.js";
import { createTokenBuckets, estimateTextTokens } from "../../../src/common/token-estimator.js";
import * as interruption from "../../../src/tasks/interruption.js";
import * as messages from "../../../src/utils/error-messages.js";
import { OTHER_TREE_NOTE_PREFIX } from "../../../src/agents/autonomy/constants.js";
import { QUOTA_LIMIT_RE, TEST_FAILURE_RE, holdsNoAnswer } from "../../../src/agents/orchestrator-runtime-utils.js";
import { stripInternalDecisionMarkers } from "../../../src/agents/orchestrator-supervisor-routing.js";
import { stripVisibleProviderArtifacts } from "../../../src/agents/orchestrator-text-utils.js";
import * as planner from "../../../src/campaign/campaign-planner.js";
import { MAX_SESSIONS_PER_RUN } from "../../../src/campaign/producer-evidence.js";
import { ACCEPTANCE_DIR } from "../../../src/campaign/scope-types.js";
import { detectLanguage } from "../../../src/dashboard/workspace-routes.js";
import { detectSupervisorFeedbackLanguage } from "../../../src/supervisor/supervisor-feedback.js";

// The logger's `warn` is a collaborator: what it is given is part of what a call did.
createLogger("warn", join(tmpdir(), "sb-values.log"));
let warned: unknown[] = [];
getLogger().warn = ((message: string, meta: unknown) => {
  warned.push([message, meta]);
  return getLogger();
}) as never;
const logged = <T>(call: () => T): { value: T; warned: unknown[] } => {
  warned = [];
  const value = call();
  return { value, warned };
};

// `extractJsonObject` is not exported: its own source text is run.
const plannerSource = readFileSync("src/campaign/campaign-planner.ts", "utf8");
const from = plannerSource.indexOf("function extractJsonObject(");
const extractJsonObject = new Function(
  "stripLeakedReasoning",
  `${stripTypeScriptTypes(plannerSource.slice(from, plannerSource.indexOf("\n}\n", from) + 2))}; return extractJsonObject;`,
)(stripLeakedReasoning) as (raw: string) => string | undefined;

const record = recorder("sb-values/values");
const rand = random(Number(process.env.SB_SEED ?? 20261224));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: Math.floor(rand() * most) }, () => pick(items)).join(between);
let serial = 0;
const add = (op: string, input: unknown, call: () => unknown): void =>
  record.case(`${op} ${serial++}`, op, input, call);

// ── Constants and tables ───────────────────────────────────────────────────
add("constants", null, () => ({
  FILE_LIMITS: constants.FILE_LIMITS,
  SESSION_CONFIG: constants.SESSION_CONFIG,
  SESSION_CLEANUP_INTERVAL_MS: constants.SESSION_CLEANUP_INTERVAL_MS,
  DEFAULT_RATE_LIMITS: constants.DEFAULT_RATE_LIMITS,
  EMBEDDING_PRESETS: constants.EMBEDDING_PRESETS,
  LEARNING_DEFAULTS: constants.LEARNING_DEFAULTS,
  WRITE_OPERATIONS: [...constants.WRITE_OPERATIONS],
  CHANNEL_DEFAULTS: constants.CHANNEL_DEFAULTS,
  CHANNEL_LABELS: channel.CHANNEL_LABELS,
  PROVIDER_COSTS: cost.PROVIDER_COSTS,
  DEFAULT_COST: cost.DEFAULT_COST,
  TERMINAL_KEYS: key.TERMINAL_KEYS,
  RED_TERMINALS: [...key.RED_TERMINALS],
  OUTAGE_TERMINALS: [...key.OUTAGE_TERMINALS],
  FAILED_TERMINAL_KEYS: [...outcome.FAILED_TERMINAL_KEYS],
  LEASE_SIDECAR_FILES: [...LEASE_SIDECAR_FILES],
  FILE_ATTACHMENT_PLACEHOLDERS,
  STRADA_WORK_DIVISION,
  SETUP_QUERY_PARAM: setup.SETUP_QUERY_PARAM,
  SETUP_BOOTSTRAP_STATES: setup.SETUP_BOOTSTRAP_STATES,
  POST_SETUP_BOOTSTRAP_LANGUAGES: setup.POST_SETUP_BOOTSTRAP_LANGUAGES,
  SYSTEM_INTERRUPTION_MARKER: interruption.SYSTEM_INTERRUPTION_MARKER,
  SHUTDOWN_ABORT_REASON: interruption.SHUTDOWN_ABORT_REASON,
  SUPERSEDED_BY_RETRY: interruption.SUPERSEDED_BY_RETRY,
  OTHER_TREE_NOTE_PREFIX,
  MAX_SESSIONS_PER_RUN,
  ACCEPTANCE_DIR,
  GDD_AUDIT_FULL_CHARS: planner.GDD_AUDIT_FULL_CHARS,
  GDD_BRIEF_CHUNK_CHARS: planner.GDD_BRIEF_CHUNK_CHARS,
  GDD_BRIEF_MAX_CHUNKS: planner.GDD_BRIEF_MAX_CHUNKS,
}));
add("stradaApi", null, () => STRADA_API);

// ── Terminal keys and outcomes ─────────────────────────────────────────────
const KEYS = key.TERMINAL_KEYS;
for (const value of [...KEYS, "provider_slow", "TASK_STUCK", "", null, 3, ["done"], {}]) {
  add("isTerminalKey", value, () => key.isTerminalKey(value));
}
for (const k of KEYS) add("terminalClass", k, () => key.terminalClass(k));
add("worst", [], () => key.worstTerminal([]));
for (let i = 0; i < 150; i++) {
  const keys = Array.from({ length: Math.floor(rand() * 5) }, () => pick(KEYS));
  add("worst", keys, () => key.worstTerminal(keys));
}
for (const k of [...outcome.FAILED_TERMINAL_KEYS, "done", "", undefined]) {
  add("isFailed", k, () => outcome.isFailedTerminalKey(k));
}
const HEADS = [
  "budget-exhausted", "provider-stall", "hard-timeout", "task-inactivity", "verdict-stop", "ask_user",
  "provider_unavailable", "provider-failure", "max-tokens-runaway", "epoch-budget-exhausted",
  "max-iterations", "user-cancel", "task-winddown", "first-success-satisfied", "failed",
  "terminal-failure", "blocked", "blocked:question", "self-managed-write-rejected", "done", "end_turn",
  "plan-review", "goal-handoff", "something", "",
];
const TAILS = ["", ":tokens", ":cost", ":loop-detected", ":health", ":x", ":ask_user", "\n", ")"];
const reason = (depth = 0): string | undefined => {
  if (rand() < 0.04) return undefined;
  if (depth < 4 && rand() < 0.3) {
    return pick(["parent-cancelled(", "parent-cancelled(", "parent-cancelled", "x parent-cancelled("])
      + (reason(depth + 1) ?? "") + pick([")", ")", ")", "", ":tokens", ")\n"]);
  }
  return pick(HEADS) + pick(TAILS);
};
for (let i = 0; i < 700; i++) {
  const why = reason();
  const status = pick(["completed", "failed", "failed", "blocked", undefined] as const);
  const quota = pick([true, false, undefined]);
  for (const [op, call] of [["keyOf", outcome.terminalKeyOf], ["messageOf", outcome.terminalMessageKeyOf]] as const) {
    add(op, [why, status, quota], () => {
      let asked = 0;
      const value = call(why, status, quota === undefined ? undefined : () => (asked++, quota));
      return { value, asked };
    });
  }
}

const LOCALES = ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"];
const MESSAGE_KEYS: MessageKey[] = [
  "provider_slow", "provider_failing", "provider_backoff", "provider_ask_user", "provider_abort",
  "provider_quota", "task_stuck", "token_budget_exceeded", "max_steps_reached", "cost_budget_exceeded",
];
for (const k of MESSAGE_KEYS) add("renderings", k, () => renderingsOf(k));
const LANGUAGES = [...LOCALES, "TR", "En-US", "ZH_tw", "xx", "", "e", "İt", "😀a", "a😀", "constructor"];
const VALUES: unknown[] = [30, 0, -0, 0.1 + 0.2, 1e21, 1e-7, NaN, Infinity, "Kimi", "$&", "$$", "$1", "$`",
  "$'", "a{seconds}b", "{max}", "", "\ud83d", "😀"];
const NAMES = ["seconds", "attempt", "max", "provider", "detail", "used", "budget", "2", "10", "s.conds",
  "max|used", "(", "a{", "nobody", "}", "+"];
for (let i = 0; i < 500; i++) {
  const k = pick(MESSAGE_KEYS);
  const language = pick(LANGUAGES);
  const params: Record<string, unknown> | undefined = rand() < 0.2
    ? undefined
    : Object.fromEntries(Array.from({ length: Math.floor(rand() * 4) }, () => [pick(NAMES), pick(VALUES)]));
  add("resilience", [k, language, params], () => getResilienceMessage(k, language, params as never));
}

const stampText = (): string => {
  const template = pick(renderingsOf(pick(MESSAGE_KEYS)));
  const cut = (text: string): string => text.slice(Math.floor(rand() * 60), text.length - Math.floor(rand() * 40));
  return draw([
    template, template, cut(template), template.replace(/ /g, () => pick([" ", "\n", "  ", "\u00a0", "\u3000"])),
    template.replace(/\{[a-z]+\}/g, "Kimi $&"), "Worker report. ", "I got stuck on the jump.", " ", "\n", "😀", "\ud83d",
  ], 4);
};
for (const text of [undefined, null, "", "   "]) {
  add("stamps", text, () => outcome.systemStampsIn(text));
  add("stock", text, () => outcome.isStockNotice(text));
}
for (let i = 0; i < 300; i++) {
  const text = stampText();
  add("stamps", text, () => outcome.systemStampsIn(text));
  add("stock", text, () => outcome.isStockNotice(text));
}
for (const k of MESSAGE_KEYS) {
  for (const template of renderingsOf(k)) {
    add("stock", `  ${template}\n`, () => outcome.isStockNotice(`  ${template}\n`));
    add("stamps", template, () => outcome.systemStampsIn(template));
  }
}

// ── Negation ───────────────────────────────────────────────────────────────
const NEGATION_WORDS = [
  "not", "no", "never", "cannot", "without", "nor", "or", "don't", "doesn’t", "nicht", "kein", "sans", "avoid",
  "be", "is", "do", "does", "have", "has", "should", "must", "will", "there", "who", "that", "which", "and",
  "but", "if", "then", "ve", "aber", "ever", "even", "really", "only", "just", "need", "try", "want", "to",
  "at", "for", "with", "in", "on", "of", "back", "a", "the", "these", "any", "contain", "contains", "include",
  "let", "allow", "ask", "tell", "run", "running", "exceeding", "player", "players", "rounds", "booster",
  "game", "Gameplay", "unity_run_tests", "`unity_build`", "**unity_x**", "instead of", "rather than",
  "not only", "under no circumstances", "at any point", "for any reason", "at this stage", "in any case",
  ",", ".", ";", ":", "(", ")", "|", "—", "5", "100", "\n", "é", "güncelle", "ısı", "😀", "\ud83d", "’", "-",
];
const GOVERNED: Governed[] = ["bound", "verb", "method"];
for (const before of [
  "", "do not build or ", "a player who has not died earns ", "do not modify code just ",
  "no two of the more than ", "players who do not use a booster get ", "with no boosters need ",
  "no round is ", "without ever exceeding ", "without boosters ", "do not ask the user to ",
  "you must not, at this stage, ", "never, under any circumstances, ", "who does not have a key ",
  "that does not ", "make sure that the game does not ",
]) {
  for (const governed of GOVERNED) add("negation", [before, governed], () => negationBefore(before, governed));
}
for (let i = 0; i < 1500; i++) {
  const before = draw(NEGATION_WORDS, 14, pick([" ", " ", " ", ""])) + pick(["", " "]);
  const governed = pick(GOVERNED);
  add("negation", [before, governed], () => negationBefore(before, governed));
}
// Short gaps after one negator, where the word classes decide.
for (let i = 0; i < 700; i++) {
  const gap = Array.from({ length: Math.floor(rand() * 6) }, () => pick(NEGATION_WORDS.slice(0, 80))).join(" ");
  const before = `${pick(["", "there is ", "the game ", "players who "])}${pick(["not", "no", "without", "never"])} ${gap} `;
  const governed = pick(GOVERNED);
  add("negation", [before, governed], () => negationBefore(before, governed));
}

// ── Channels ───────────────────────────────────────────────────────────────
const SPEC = ["web", "Telegram", "DISCORD", "cli", "slack", "teams", "whatsapp", "slac\u212a", ",", "+", " ",
  "\u00a0", "\u3000", "\ufeff", "\u0085", "\u200b", "\n", "İ", ""];
for (let i = 0; i < 250; i++) {
  const spec = pick([undefined, null]) === null && rand() < 0.02 ? null : draw(SPEC, 7);
  add("parseSpec", spec, () => channel.parseChannelSpec(spec));
  add("validSpec", spec, () => channel.isValidChannelSpec(spec));
  if (spec !== null) add("describeSpec", spec, () => channel.describeChannelSpec(spec));
}
add("parseSpec", undefined, () => channel.parseChannelSpec(undefined));
add("formatSpec", ["web", "teams"], () => channel.formatChannelSpec(["web", "teams"]));

// ── Leaked thinking, decision markers, verdict expressions ─────────────────
const REPLY = [
  "<reasoning>", "</reasoning>", "<think>", "</think>", "<THINK>", "</Think>", "<reasoning >", "Here is it.",
  "{\"a\":1}", "{", "}", "\"", "\\", "\n", "\n", "\r\n", "\r", " ", "  ", "\u2028", "\u00a0", "**", "*", "DONE",
  "done", "REPLAN", "CONTINUE", "DONE_WITH_SUGGESTIONS", "text", "😀", "\ud83d", "\ude00",
];
const replies: (string | undefined)[] = [undefined, ""];
for (let i = 0; i < 400; i++) replies.push(draw(REPLY, 14));
for (const reply of replies) {
  add("leaked", reply, () => stripLeakedReasoning(reply));
  add("markers", reply, () => stripInternalDecisionMarkers(reply));
  if (reply !== undefined) {
    add("artifacts", reply, () => stripVisibleProviderArtifacts(reply));
    add("extractJson", reply, () => extractJsonObject(reply) ?? null);
    add("balanced", reply, () => planner.balancedJsonObjects(reply));
  }
}
add("markers", null, () => stripInternalDecisionMarkers(null));
for (const text of [undefined, null, 3, "", "  ", "answer", "<think>x", "<think>x</think>", "<think>x</think> y"]) {
  for (const toolCalls of [undefined, [], [{}], "x"]) {
    add("holds", [text, toolCalls], () => holdsNoAnswer({ text, toolCalls } as never));
  }
}
const VERDICT = ["test", "tests", "Test", "assert", "assertion", "expect", "received", "fail", "failed", "unexpected",
  "quota", "Limit", "billing", "cycle", "EXCEEDED", "usage", "quot", " ", " ", "_", "-", "\n", ".", "é"];
for (let i = 0; i < 250; i++) {
  const text = draw(VERDICT, 8);
  add("quotaRe", text, () => QUOTA_LIMIT_RE.test(text));
  add("testRe", text, () => TEST_FAILURE_RE.test(text));
}

// ── The GDD functions ──────────────────────────────────────────────────────
const LINES = [
  "# Overview", "## Levels and Waves", "### Ärger", "#### deep", "  ## indented", "    # code", "1. Core Loop",
  "28.4 Çay Molası", "31. Über uns", "12) item", "- bullet", "* star", "• dot", "| a | b |", "Bomb: 3x3 blast",
  "Énergie: rises over time", "plain prose about the game and what it does", "x".repeat(90), "word ".repeat(30),
  "", "", "   ", "😀".repeat(25), "a😀".repeat(20), "Trailing \r", "\ud83d",
];
const document = (lines: number): string => Array.from({ length: lines }, () => pick(LINES)).join(pick(["\n", "\n", "\r\n"]));
for (let i = 0; i < 250; i++) {
  const text = document(Math.floor(rand() * 25));
  const chunk = pick([undefined, 40, 41, 100, 200, 1000, 7, 2.5, NaN, Infinity]);
  const max = pick([undefined, 16, 1, 2, 3, 2.5, 0, -1, NaN, Infinity]);
  add("splitGdd", [text, chunk, max], () => planner.splitGddSections(text, chunk, max));
}
// Where a cut takes nothing off, the original adds pieces until its array is full: over a minute
// a case, so only these are recorded.
add("splitGdd", ["abcdef", 1, 16], () => planner.splitGddSections("abcdef", 1, 16));
add("splitGdd", ["", 40, -1], () => planner.splitGddSections("", 40, -1));
add("splitGdd", ["# A\nx", 40, 0], () => planner.splitGddSections("# A\nx", 40, 0));
for (let i = 0; i < 60; i++) {
  const text = document(2 + Math.floor(rand() * 25));
  const threshold = pick([10, 0, -1, 2.5, 100, text.length - 1, text.length, NaN, Infinity]);
  add("window", [text, threshold], () => logged(() => planner.windowGdd(text, threshold)));
}
// Past the 50 000 and 30 000 of the head and tail, the middle exists. The text is built from its
// parts so that the fixture stays small.
const bulk = (parts: [string, number][]): string => parts.map(([s, n]) => s.repeat(n)).join("");
const windowCase = (parts: [string, number][], threshold: number | undefined) =>
  add("windowBulk", [parts, threshold], () => {
    const { value, warned: calls } = logged(() => planner.windowGdd(bulk(parts), threshold));
    // The head and the tail are slices of the input: their lengths and the middle extract say it.
    const cut = value.indexOf("\n[... middle elided");
    return { length: value.length, warned: calls, extract: cut < 0 ? null : value.slice(cut - 7, cut + 900), end: value.slice(-700) };
  });
// A middle with no structure, with less than 2% of it, with an outline over its budget, and at
// the threshold itself.
windowCase([["prose without structure 😀 ", 7000]], undefined);
windowCase([["x", 100_000], ["\n- one item\n", 1], ["y", 100_000]], 150_000);
windowCase([["- item 😀\n", 30_000]], undefined);
windowCase([["a", 150_000]], undefined);
windowCase([["a", 150_001]], undefined);
windowCase([["a😀", 60_001]], 90_001);
for (let i = 0; i < 14; i++) {
  const parts: [string, number][] = Array.from({ length: 3 + Math.floor(rand() * 4) }, () => [
    pick(["# H\nprose\n", "- item 😀\n", "| row |\n", "prose without structure ", "a😀b ", "Name: value here\n", "x", "- " + "y".repeat(300) + "\n"]),
    pick([1, 997, 3001, 9000, 20000]),
  ]);
  const threshold = pick([undefined, 80_000, 100_000, 150_000, 160_000, 200_000, 400_000]);
  windowCase(parts, threshold);
}
const REQUIREMENT = [
  "the", "The", "players", "saving", "saved", "saves", "progress", "progresses", "processes", "restarts", "levels",
  "leveled", "boxes", "matches", "wishes", "quizzes", "buses", "goes", "ties", "series", "axes", "analyses", "mice",
  "children", "indices", "constructor", "Constructor", "toString", "valueOf", "__proto__", "WebGL2Bootstrap", "camelCase",
  "PlayMode", "run", "running", "added", "3d", "10ms", "Über", "Çay", "İstanbul", "ΟΔΟΣ", "😀", "a", "of", "es", "bed",
  "red", "sing", "king", "s", ":", ": absent", ": missing now", ": no milestone implemented it", "\n", ".", "/", "-", "_",
];
for (let i = 0; i < 500; i++) {
  const text = draw(REQUIREMENT, 8, pick([" ", " ", ""]));
  add("tokens", text, () => planner.requirementTokens(text));
}

// ── Languages ──────────────────────────────────────────────────────────────
const EXTENSIONS = [".cs", ".CS", ".ts", ".tsx", ".Prefab", ".meta", ".md", ".unity", ".asmdef", ".dockerfile",
  ".r", ".x", "", ".", "..", ".constructor", ".__proto__", ".İNİ", ".KT"];
for (const ext of EXTENSIONS) {
  for (const stem of ["a/b/file", "file", "", "a.b/", "/x/.hidden", ".."]) {
    const path = stem + ext;
    add("language", path, () => detectLanguage(path));
  }
  add("language", `dir/f${ext}/`, () => detectLanguage(`dir/f${ext}/`));
}
const TASK = ["ve", "VE", "için", "İçin", "şu", "hata", "düzelt", "bak", "çöz", "dosya", "görev", "dağıt", "eve",
  "fix", "the", "ğ", "I", "İ", "ı", " ", " ", ".", "-", "a", "é"];
for (let i = 0; i < 250; i++) {
  const task = draw(TASK, 6);
  add("supervisorLanguage", task, () => detectSupervisorFeedbackLanguage(task));
}

// ── Tokens, interruptions ──────────────────────────────────────────────────
const SCRIPT = ["a", " ", "1", "中", "一", "鿿", "\u3400", "\u3000", "。", "ひ", "カ", "한", "힯", "é", "😀", "\ud83d",
  "\ua000", "\u31f0", "\uff21", "\n"];
for (let i = 0; i < 200; i++) {
  const text = draw(SCRIPT, 30);
  add("estimate", text, () => estimateTextTokens(text));
}
for (let i = 0; i < 200; i++) {
  const steps = Array.from({ length: Math.floor(rand() * 5) }, () =>
    rand() < 0.5 ? draw(SCRIPT, 9) : pick([0, 1, 3, -1, -0.5, 0.5, 100, NaN, Infinity, -Infinity, 1e300]));
  add("buckets", steps, () => {
    const b = createTokenBuckets();
    return steps.map((step) => (typeof step === "string" ? b.addText(step) : b.addLatinChars(step), b.totalTokens()));
  });
}
const INTERRUPTED = [interruption.SYSTEM_INTERRUPTION_MARKER, " ", "\n", "\t", "\u00a0", "\ufeff", "\u0085", "shutting down",
  "x", "[strada:interrupted=user]", "\ud83d"];
for (let i = 0; i < 120; i++) {
  const text = rand() < 0.05 ? undefined : draw(INTERRUPTED, 4);
  add("interrupted", text, () => interruption.systemInterrupted(text));
  if (text !== undefined) add("mark", text, () => interruption.markSystemInterruption(text));
}

// ── Error messages ─────────────────────────────────────────────────────────
const ERROR = [
  "all providers failed", "no providers available", "fetch failed", "ECONNREFUSED", "ENOTFOUND", "network error",
  "NetworkManager", "network unreachable", "budget exceeded", "budget is exhausted", "rate limit", "task cancelled",
  "aborted", "context length", "too many tokens", "API error 401", "HTTP 401", "status code: 401", "401", "140123",
  "unauthorized", "invalid api key", "authentication_error", "authentication failed", "Task interrupted", "ENOENT",
  "/home/a/b.ts", "/Users/x/y", "/var/log:", "/v1/chat", "src/a.ts:12", "b.mjs:3", "a.js:x", " at ", "\n    at foo (bar)",
  "sk-abcdefgh", "sk-ant-abc", "SK-ABCDEFG", "ghp_123456", "AKIAABCDEF", "eyJhbGciOi.J9-x", "xoxb-12345678", "key-12345",
  "token-abcdef", "reading 'budget'", " ", " ", " ", "\n", ":", ",", ".", "é", "😀", "\ud83d", "x".repeat(40), "y".repeat(113),
];
const thrown = (): { error: string } | { value: unknown } =>
  rand() < 0.7
    ? { error: draw(ERROR, 8, pick([" ", ""])) }
    : { value: pick<unknown>([undefined, null, 0, -0, 1e21, NaN, false, true, {}, [], [1, [null, undefined, "a"]], draw(ERROR, 4, " ")]) };
const toThrown = (t: ReturnType<typeof thrown>): unknown => ("error" in t ? new Error(t.error) : t.value);
for (let i = 0; i < 700; i++) {
  const t = thrown();
  add("classify", t, () => messages.classifyErrorMessage(toThrown(t)));
  add("toolError", t, () => messages.describeToolError(toThrown(t)));
  const text = draw(ERROR, 8, pick([" ", ""]));
  add("classifyTask", text, () => messages.classifyTaskErrorMessage(text));
}
for (let at = 110; at <= 122; at++) {
  const text = "a".repeat(at) + "😀" + "b".repeat(9);
  add("toolError", { error: text }, () => messages.describeToolError(new Error(text)));
}

// ── Launcher ───────────────────────────────────────────────────────────────
for (const platform of ["win32", "linux", "darwin", "freebsd"] as const) {
  add("launcher", platform, () => [
    launcher.getSourceLauncherCommand(platform),
    launcher.getSourceInstallCommand(platform),
    launcher.getSourceDoctorCommand(platform),
    launcher.getSourceSetupCommand(platform),
    launcher.getSourceSetupCommand(platform, "web"),
    launcher.getSourceSetupCommand(platform, "terminal"),
    launcher.getPackagedAppHomeDescription(platform),
  ]);
}
add("bare", [], () => launcher.getBareCommand());
add("bare", ["setup", "--web", ""], () => launcher.getBareCommand(["setup", "--web", ""]));
for (const appData of [undefined, "", "C:\\Users\\a\\AppData\\Local", "/x//y/../z/"]) {
  for (const home of ["/home/a", "", "rel/./b"]) {
    for (const platform of ["win32", "linux"] as const) {
      add("guidance", [platform, appData, home], () => [
        launcher.getWindowsInstallBinDir({ LOCALAPPDATA: appData }, home),
        launcher.getPlatformInstallCommandGuidance(platform, { LOCALAPPDATA: appData }, home),
      ]);
    }
  }
}

// ── Setup contract ─────────────────────────────────────────────────────────
const failure = () => pick<unknown>([
  { providerId: "a", providerName: "A", detail: "d" }, { providerId: "a", providerName: "A" },
  { providerId: 1, providerName: "A", detail: "d" }, null, "x", [],
]);
const autonomy = () => pick<unknown>([
  { enabled: true }, { enabled: true, hours: pick([0, 0.999, 1, 24, 168, 168.5, -1, "2", null]) }, { enabled: false },
  { enabled: 1 }, {}, [], null, 0, "", "x",
]);
const bootstrap = () => pick<unknown>([
  { language: pick(["en", "fr", "EN", "it", 1]) }, { language: "tr", autonomy: autonomy() }, {}, [], null, "en",
]);
const status = (): unknown => {
  const out: Record<string, unknown> = {};
  if (rand() < 0.95) out.state = pick(["collecting", "saved", "booting", "ready", "failed", "other", 1, null]);
  if (rand() < 0.3) out.detail = pick(["d", 1, null]);
  if (rand() < 0.3) out.readyUrl = pick(["/x", 1, null]);
  if (rand() < 0.3) out.providerFailures = pick<unknown>([[], [failure(), failure()], null, {}, "x"]);
  if (rand() < 0.3) out.providerWarnings = pick<unknown>([[failure()], null]);
  if (rand() < 0.3) out.postSetupBootstrap = bootstrap();
  return rand() < 0.05 ? pick([null, [], "ready", 3]) : out;
};
for (let i = 0; i < 300; i++) {
  for (const [op, call, value] of [
    ["isStatus", setup.isSetupStatusResponse, status()],
    ["isBootstrap", setup.isPostSetupBootstrap, bootstrap()],
    ["isFailure", setup.isSetupProviderFailure, failure()],
    ["isState", setup.isSetupBootstrapState, pick<unknown>(["ready", "Ready", null, 1, ["ready"]])],
  ] as const) {
    add(op, value, () => call(value));
  }
}

// ── Error classes ──────────────────────────────────────────────────────────
// The clock and the frames of the stack are Node's: the time is pinned and the stack left out.
const serialized = (e: AppError): unknown => {
  Object.defineProperty(e, "timestamp", { value: new Date(1_700_000_000_123) });
  const { stack, ...json } = e.toJSON();
  return { json, header: String(stack).split("\n    at ")[0], message: e.message };
};
for (const args of [
  ["m"], ["", "CODE"], ["m", "C", 418], ["m", "C", 418, { a: 1, "2": [null] }], ["m", "C", 1.5, {}, false],
  ["\ud83d", undefined, undefined, undefined, undefined],
] as const) {
  add("appError", args, () => serialized(new AppError(...(args as unknown as [string]))));
}
for (const args of [
  ["bad"], ["bad", { name: ["required"], "1": [], "0": ["a", "b"] }], ["bad", {}, { why: "x" }],
] as const) {
  add("validationError", args, () => {
    const e = new ValidationError(...(args as unknown as [string]));
    return { ...(serialized(e) as object), fields: e.fieldErrors ? [...e.fieldErrors] : null };
  });
}
for (const args of [
  ["claude", "boom"], ["p😀", "", "CODE"], ["p", "m", undefined, { status: 1 }],
  ["p", "m", "X", { z: 1, providerName: "other" }], ["p", "m", "X", { "3": true }],
] as const) {
  add("providerError", args, () => serialized(new ProviderError(...(args as unknown as [string, string]))));
}

// The rejection handler: what it prints and hands on, and that its remover removes it.
for (const [name, rejection] of [
  ["error", { stack: "Error: rejected sk-ant-api03-" + "A".repeat(40) + "\n    at x" }],
  ["no stack", { name: "TypeError", message: "password=hunter2hunter2", stack: undefined }],
  ["string", "token ghp_" + "b".repeat(36)],
  ["number", 42],
] as const) {
  add("rejection", [name, rejection], () => {
    const printed: unknown[] = [];
    const handed: unknown[] = [];
    const original = console.error;
    console.error = (...parts: unknown[]) => void printed.push(parts.join(" "));
    const before = process.listeners("unhandledRejection").length;
    const remove = setupGlobalErrorHandlers((e) => handed.push(e.message));
    const listener = process.listeners("unhandledRejection").at(-1)!;
    let reasonValue: unknown = rejection;
    if (typeof rejection === "object") {
      const e = new Error((rejection as { message?: string }).message ?? "");
      e.name = (rejection as { name?: string }).name ?? e.name;
      e.stack = rejection.stack;
      reasonValue = e;
    }
    (listener as (r: unknown) => void)(reasonValue);
    remove();
    console.error = original;
    // A reason that is no Error gets a stack of Node's own: only its first line is kept.
    const lines = typeof rejection === "object" ? printed : printed.map((p) => String(p).split("\n    at ")[0]);
    return { printed: lines, handed, removed: process.listeners("unhandledRejection").length === before };
  });
}

// ── Cost model (last: it changes module state) ─────────────────────────────
const PROVIDERS = [...Object.keys(cost.PROVIDER_COSTS), "nobody", "nobody-2", "", "constructor", "toString", "__proto__",
  "hasOwnProperty", "Claude", "flat"];
const MODELS = [undefined, "", "m", "m-free", "m:free", "M-FREE", "free", "-free", "x free", "free-m", "m-freé", "priced",
  "zero", "claude-x"];
let uninstall: (() => void) | undefined;
const install = () => {
  uninstall = cost.installModelPriceLookup((provider, model) =>
    model === "priced" ? { input: 7, output: 11 } : model === "zero" ? { input: 0, output: 0 } : undefined);
};
const tokensNumber = () => pick([0, 1, 1000, 123_456.789, -5, NaN, undefined, 1e12]);
for (let i = 0; i < 1500; i++) {
  const provider = pick(i < 1100 ? PROVIDERS.filter((p) => p !== "__proto__") : PROVIDERS);
  const model = pick(MODELS);
  const which = pick(["resolve", "resolve", "free", "estimate", "estimate", "estimate", "seen", "isFlat", "other"]);
  if (which === "resolve") add("cost.resolve", [provider, model], () => logged(() => cost.resolveCostRates(provider, model)));
  else if (which === "free") add("cost.free", [provider, model], () => logged(() => cost.isFreeSeat(provider, model)));
  else if (which === "seen") add("cost.seen", null, () => [...cost.getUnpricedProvidersSeen()]);
  else if (which === "isFlat") add("cost.isFlat", provider, () => cost.isFlatFeeProvider(provider));
  else if (which === "estimate") {
    const usage = {
      inputTokens: tokensNumber() ?? 10, outputTokens: tokensNumber() ?? 20,
      cacheCreationInputTokens: tokensNumber(), cacheReadInputTokens: tokensNumber(), model,
    };
    add("cost.estimate", [usage, provider], () => logged(() => cost.estimateCostWithCache(usage, provider)));
  } else {
    const change = pick(["install", "uninstall", "mark", "set", "delete"]);
    if (change === "install") add("cost.install", null, () => void install());
    else if (change === "uninstall") add("cost.uninstall", null, () => void uninstall?.());
    // `__proto__` as a key would change the table's prototype, which nothing does.
    else if (provider === "__proto__") continue;
    else if (change === "mark") add("cost.mark", provider, () => void cost.markProviderFlatFee(provider));
    else if (change === "set") add("cost.set", provider, () => void (cost.PROVIDER_COSTS[provider] = { input: 1, output: 2 }));
    else add("cost.delete", provider, () => void delete cost.PROVIDER_COSTS[provider]);
  }
}

// Letters Unicode 18 assigned: Node 26.15 knows 17, where they are no letters and have no case.
for (const text of ["save\ua7ddslot", "SAVE\uab6c slots", "ΟΔΟΣ\ua7dd ΟΔΟΣ\u1ade", "Jump\u{1df40}Pad"]) {
  add("tokens", text, () => planner.requirementTokens(text));
}
record.write();

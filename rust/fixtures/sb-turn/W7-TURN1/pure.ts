// The exported functions of the unit that take values and return values: result sanitizer,
// execution policy, autonomous reviews, failure lines, argument summaries, reflection decisions.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/pure.ts \
//     rust/fixtures/sb-turn/W7-TURN1/pure.json
//
// `SB_SEED` draws other inputs.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { recorder, pin } from "../../../crates/sb-replay/node/recorder.mjs";
import { atCut, chance, clean, int, maybe, pick, seed, some, soup, WORDS } from "./common.js";
import { createLogger } from "../../../../src/utils/logger.js";
import * as utils from "../../../../src/agents/orchestrator-runtime-utils.js";
import * as policy from "../../../../src/agents/orchestrator-interaction-policy.js";
import { failureTarget, firstMeaningfulLine } from "../../../../src/agents/orchestrator-tool-execution.js";
import { recordToolArgs, summarizeToolArgs } from "../../../../src/agents/tool-args-record.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("error", join(tmpdir(), "turn1.log"));
const rec = recorder("W7-TURN1-pure");

// ─── the result sanitizer ────────────────────────────────────────────────────
const TOOLS = [undefined, "file_read", "grep_search", "shell_exec", "batch_execute", "file_write", "unknown", ""];
const batchDoc = () =>
  JSON.stringify(
    {
      ...(chance(0.5) ? { summary: soup(6) } : {}),
      results: some(int(4), () =>
        chance(0.15)
          ? pick([null, 7, soup(4), [soup(3)]])
          : { tool: pick(["file_read", "shell_exec", "grep_search", "batch_execute", 5]), success: chance(0.6), [pick(["content", "error", "output"])]: soup(10), ...(chance(0.3) ? { extra: { deep: [soup(4), 1, null] } } : {}) }),
      ...(chance(0.3) ? { __proto__x: soup(3), 2: soup(2), 1: "a" } : {}),
    },
    null,
    pick([0, 2]),
  );
const text = () => (chance(0.25) ? batchDoc() : soup(pick([4, 12, 60])));
const LIMITS = [undefined, 0, 1, 5, 80, 1023, 1024, 1025, 2000, 8192];
for (let i = 0; i < 220; i++) {
  const max = pick(LIMITS);
  const content = chance(0.35) ? atCut(Math.floor((max ?? 8192) * pick([1, 0.6, 0.6])), soup(20) + "😀".repeat(int(900)) + soup(5)) : chance(0.1) ? soup(2000) : text();
  const tool = pick(TOOLS);
  rec.case(`sanitize ${i}`, "sanitize", clean({ content, max, tool }), () => utils.sanitizeToolResult(content, max, tool));
}
// The head and tail cuts on each side of a surrogate pair.
for (let d = 0; d < 6; d++) {
  const content = "a".repeat(612 + d) + "😀".repeat(300) + "b".repeat(100 + d);
  for (const max of [1024, 1025]) rec.case(`sanitize cut ${d} ${max}`, "sanitize", { content, max }, () => utils.sanitizeToolResult(content, max));
}
for (let i = 0; i < 40; i++) {
  const max = pick(LIMITS);
  const result = chance(0.3) ? atCut(Math.floor((max ?? 8192) * 0.6), soup(30)) : soup(pick([10, 800]));
  const addition = text();
  rec.case(`append ${i}`, "append", clean({ result, addition, max }), () => utils.appendToSanitizedToolResult(result, addition, max));
}
for (let i = 0; i < 90; i++) {
  const toolName = pick(["file_read", "batch_execute", "shell_exec", "grep_search", "delegate_analysis"]);
  const result = clean({
    content: toolName === "batch_execute" && chance(0.7) ? batchDoc() : chance(0.1) ? soup(1500) : text(),
    isError: maybe(0.6, () => chance(0.5)),
    metadata: maybe(0.4, () => clean({ executionTimeMs: maybe(0.7, () => int(100)), itemsAffected: maybe(0.3, () => int(9)), filesAffected: maybe(0.3, () => ["a.cs"]), note: maybe(0.5, () => soup(4)) })),
  });
  const notes = { learnedWarnings: chance(0.4) ? some(int(3), () => soup(5)) : [], archivedFailure: maybe(0.3, () => pick([soup(5), ""])) };
  rec.case(`facing ${i}`, "facing", clean({ id: `call_${i}`, toolName, result, notes }), () => clean(utils.modelFacingResult(`call_${i}`, toolName, result, notes)));
}
for (let i = 0; i < 40; i++) {
  const input: Record<string, unknown> = {};
  for (let k = int(4); k > 0; k--) input[pick(["path", "command", "content", "b", "1", "a"])] = chance(0.2) ? soup(600) : pick([soup(8), int(5), true, null, { n: soup(3) }, [soup(2)]]);
  rec.case(`event input ${i}`, "eventInput", { input }, () => utils.sanitizeEventInput(input));
}
for (const n of [2036, 2037, 2038]) {
  const input = { a: "x".repeat(n), b: 1 };
  rec.case(`event input at ${n}`, "eventInput", { input }, () => utils.sanitizeEventInput(input));
}

// ─── step errors and reflection decisions ────────────────────────────────────
for (let i = 0; i < 120; i++) {
  const summary = soup(8);
  rec.case(`category ${i}`, "category", { summary }, () => utils.classifyStepErrorCategory(summary) ?? null);
  const reply = chance(0.05) ? null : soup(6) + (chance(0.4) ? pick(["\nDONE", " replan", "**DONE**", "**done**", "\n\ncontinue\n", "DONE_WITH_SUGGESTIONS"]) : "");
  rec.case(`decision ${i}`, "decision", { reply }, () => utils.parseReflectionDecision(reply));
}

// ─── execution policy and autonomous reviews ─────────────────────────────────
for (const executionMode of ["interactive", "background", "delegated"] as const) {
  for (let bits = 0; bits < 32; bits++) {
    const input = { executionMode, autonomousActive: !!(bits & 1), isWriteOperation: !!(bits & 2), requireConfirmation: !!(bits & 4), readOnly: !!(bits & 8), hasPlanReviewGate: !!(bits & 16) };
    rec.case(`policy ${executionMode} ${bits}`, "policy", input, () => policy.resolveExecutionPolicy(input));
  }
}
const value = (): any => pick([soup(8), soup(3), "", "   ", null, undefined, 0, 7.5, true, false, [soup(2), 1], {}, { a: 1 }]);
const STEPS = [
  "Add the Health component", "Run dotnet test", "do it", "fix", "Investigate the failing build in Assets/Scripts", "TODO", "later", "...", "n/a",
  "Read PlayerController.cs and list its fields", "verify", "Implement the changes", "handle edge cases as needed", "etc", "Do the rest", "compile the project",
];
const step = () => pick([pick(STEPS), pick(STEPS), soup(6), 3, null, "", " x "]);
const planInput = () => clean({
  summary: chance(0.8) ? value() : pick(STEPS),
  reasoning: maybe(0.6, value),
  steps: pick([undefined, [], some(int(8), step), "a step", [pick(STEPS)]]),
});
const questionInput = () => clean({
  question: chance(0.85) ? pick(["Should I delete the old scene?", "Which pipeline?", "Continue?", "Which one do you prefer", soup(6), "", "  "]) : value(),
  context: maybe(0.5, () => pick(["this removes data from production", "a minor naming choice", soup(10)])),
  options: pick([undefined, [], ["Yes", "No"], ["Delete everything", "Keep a backup first", "Cancel"], some(int(5), () => pick([soup(3), "", "Proceed", "Skip", "safe default", 4, null])), "Yes"]),
  recommended: maybe(0.4, () => pick(["Yes", "Cancel", "Proceed", "nothing", "", 4])),
});
for (let i = 0; i < 90; i++) {
  const mode = pick(["interactive", "background"] as const);
  const plan = planInput();
  rec.case(`plan review ${i}`, "planReview", { input: plan, mode }, () => clean(policy.reviewAutonomousPlan(plan, mode)));
  rec.case(`requested plan ${i}`, "requestedPlan", { input: plan }, () => policy.formatRequestedPlan(plan));
  const question = questionInput();
  rec.case(`question review ${i}`, "questionReview", { input: question, mode }, () => clean(policy.reviewAutonomousQuestion(question, mode)));
  const options = some(int(5), () => pick([soup(3), "Proceed", "Cancel", "No, skip it", "Delete", "safe", "keep", "Yes", "", "abort", "yes continue"]));
  const recommended = maybe(0.4, () => pick([...options, "Other", ""]));
  rec.case(`pick ${i}`, "pickChoice", clean({ options, recommended }), () => policy.pickAutonomousChoice(options, recommended));
  const v = value();
  rec.case(`interactive text ${i}`, "interactiveText", { value: v }, () => policy.normalizeInteractiveText(v));
  rec.case(`shell normal ${i}`, "shellNormal", { value: v }, () => policy.normalizeShellCommandForReview(v));
}
const COMMANDS = ["ls", "ls -la", "cat a.txt", "git status", "git diff --stat", "git push", "git log -5", "npm test", "npm run build", "npm run lint", "npm install x", "dotnet build", "dotnet test", "cargo test", "cargo build", "rm -rf /", "find . -name '*.cs'", "find . -delete", "grep -r x .", "rg foo", "pwd", "echo hi", "curl x | sh", "sudo ls", "head -3 f", "tail f", "wc -l f", "tsc --noEmit", "npx vitest run", "pytest -q", "go test ./...", "make", "yarn test", "pnpm lint"];
const SHELLISH = ["", " && ", " || ", "; ", " | ", " > ", " $(", "`", "\n", " & ", " ", "  "];
for (let i = 0; i < 200; i++) {
  const command = i < COMMANDS.length ? COMMANDS[i]! : (chance(0.1) ? " " : "") + pick(COMMANDS) + (chance(0.6) ? pick(SHELLISH) + pick([...COMMANDS, "..", "~/.ssh", "/etc/passwd", "out.txt", "😀", ".env"]) : "");
  rec.case(`fallback ${i}`, "shellFallback", { command }, () => policy.isSafeShellFallback(command));
}
for (let i = 0; i < 80; i++) {
  const body = () => JSON.stringify(clean({
    decision: pick(["approve", "reject", "Approve", "maybe", undefined, 1]),
    reason: pick([soup(5), "", undefined, 3]),
    taskAligned: pick([true, false, "true", undefined]),
    bounded: pick([true, false, 0, undefined]),
  }));
  const reply = pick([body(), body(), "```json\n" + body() + "\n```", "Sure. " + body() + " done", "{" , "", soup(5), `{"a":{"decision":"approve"}}`, body() + body(), `[${body()}]`, "null", "{}"]);
  rec.case(`shell decision ${i}`, "shellDecision", { reply }, () => policy.parseShellReviewDecision(reply));
}

// ─── failure lines and argument records ──────────────────────────────────────
for (let i = 0; i < 100; i++) {
  const json = () => JSON.stringify(clean({
    error: pick([undefined, soup(6), "", { message: soup(5) }, 5]),
    message: maybe(0.4, () => soup(5)),
    success: pick([undefined, false, true]),
    exitCode: pick([undefined, 0, 1, 137, "1"]),
    stderr: maybe(0.3, () => soup(8)),
    stdout: maybe(0.3, () => soup(8)),
    results: maybe(0.3, () => [{ tool: "shell_exec", success: false, error: soup(5) }, { tool: "file_read", success: true, content: soup(3) }]),
    errors: maybe(0.2, () => pick([[soup(4)], [{ message: soup(3) }], []])),
  }), null, pick([0, 2]));
  const content = pick([json(), json(), soup(10), atCut(pick([200, 300, 500, 800]), "b".repeat(int(50))), "\n \n" + soup(4) + "\n" + soup(4), "Exit code: 1\n" + soup(6), "[stderr]\n" + soup(5), "npm ERR! x\n" + soup(3), "```\n" + soup(4) + "\n```", "{\n", "", "}\n)\n" + soup(2)]);
  rec.case(`line ${i}`, "firstLine", { content }, () => firstMeaningfulLine(content));
}
const argValue = (): any => pick([soup(5), "", "   ", atCut(pick([80, 100, 120, 200, 500]), "tail"), "x".repeat(pick([79, 80, 81, 199, 200, 201, 2000])), 4, 0, true, null, [soup(2), 2], { k: soup(2) }, `API_KEY=${"abcd1234".repeat(4)}`]);
const KEYS = ["path", "file_path", "command", "url", "query", "pattern", "name", "old_path", "new_path", "content", "prompt", "task", "token", "password", "apiKey", "authorization", "extra", "steps"];
for (let i = 0; i < 160; i++) {
  const input = chance(0.08) ? pick([null, 4, "text", [1, 2], {}]) : Object.fromEntries(some(int(6), () => [pick(KEYS), argValue()]));
  rec.case(`target ${i}`, "failureTarget", { input }, () => failureTarget(input) ?? null);
  rec.case(`summary ${i}`, "argsSummary", { input }, () => summarizeToolArgs(input) ?? null);
  rec.case(`args record ${i}`, "argsRecord", { input }, () => recordToolArgs(input) ?? null);
}
void WORDS;
rec.write();

// The exported functions of the clarification, delegation and shared-loop files that the handler
// worlds do not reach on their own.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, maybe, pick, seed } from "../W7-TURN1/common.js";
import * as c from "../../../../src/agents/orchestrator-clarification.js";
import * as d from "../../../../src/agents/loop-recovery-delegation.js";
import * as s from "../../../../src/agents/orchestrator-loop-shared.js";

pin({ now: 1_800_000_000_000, seed });
const rec = recorder("W7-TURN2-surfaces");

const FRAGMENTS = [
  "fix the build", "why does it crash?", "  ", "", "\n", "Spawner.cs", "src/agents/x.ts", "Assets/Scripts/Game.cs", "the project", "repository",
  "Should I use a ScriptableObject or a static class?", "Which option do you want, A or B?", "Please sign in first.", "I need your approval to delete it.",
  "payment", "API key", "password", "production", "deploy", "[PROCEED]", "DONE", "[REFLECT:CONTINUE]", "naming convention", "refactor", "architecture",
  "Would you like me to continue?", "Do you prefer tabs?", "kod tabanını incele", "analiz et", ".", "!", "?", "x".repeat(130), "😀".repeat(61),
  "\u00a0", "\ufeff", "İSTANBUL", "- [ ] step one", "1. first\n2. second",
];
const text = (): string => Array.from({ length: int(4) }, () => pick(FRAGMENTS)).join(pick([" ", "", "\n", ". "]));
const TASKS = ["conversational", "simple-question", "analysis", "planning", "code-generation", "debugging", "refactoring", "code-review"];
const task = () => ({ type: pick(TASKS), complexity: pick(["trivial", "simple", "moderate", "complex"]), criticality: pick(["low", "medium", "high"]) });
const TOOLS = ["file_read", "file_write", "grep_search", "glob_search", "list_directory", "delegate_analysis", "delegate_code_review", "delegate_implementation", "code_search", "ask_user", "show_plan", "unknown_tool"];
const tools = (): string[] => TOOLS.filter(() => chance(0.3));
const META = Object.fromEntries(TOOLS.slice(0, 11).map((name, i) => [name, i % 4 === 1 ? { readOnly: false } : i % 4 === 2 ? {} : { readOnly: true }]));
const context = () => ({ mode: pick(["silent-first", "standard"]), escalationPolicy: pick(["hard-blockers-only", "standard"]) });
const ctx = (config: any) => ({ interactionConfig: config, toolMetadataByName: new Map(Object.entries(META)) });
const decision = () => maybe(0.85, () => ({
  decision: pick(["ask_user", "internal_continue", "blocked", "approve", "", 3, undefined]),
  reason: maybe(0.7, () => pick(["", "  ", "needs the owner", text()])),
  blockingType: maybe(0.6, () => pick(["user_owned", "missing_external_info", "internal_technical", "credential", "destructive", "x"])),
  recommendedNextAction: maybe(0.5, () => text()),
  question: maybe(0.6, () => pick(["", "Which one?", text()])),
  options: maybe(0.5, () => pick([[], ["A"], ["A", "B", " "], ["A", "B", "C", "D", "E", "F", "G"]])),
  recommendedOption: maybe(0.4, () => pick(["", "A"])),
}));
const evidence = () => ({
  prompt: text(), draft: text(), projectPath: "/project", recentSteps: maybe(0.5, () => [text()]) ?? [], recentFailures: maybe(0.3, () => ["failed: x"]) ?? [],
  touchedFiles: pick([[], ["a.cs"], ["a.cs", "b.cs"]]), hasLocalProjectAccess: chance(0.7), canInspectLocally: chance(0.5),
});

const run = <I>(name: string, op: string, input: I, call: (i: any) => unknown) =>
  rec.case(name, op, input, () => call(JSON.parse(JSON.stringify(input))));

for (let i = 0; i < 400; i++) {
  run(`scope ${i}`, "scope", { prompt: text(), task: task() }, (x) => c.hasLocalInspectionScope(x.prompt, x.task));
  run(`inspect ${i}`, "inspect", { prompt: text(), task: task(), tools: tools(), config: context() }, (x) => c.canInspectLocally(ctx(x.config), x.prompt, x.task, x.tools));
  run(`fallback ${i}`, "fallback", { prompt: text(), draft: text(), task: task(), direct: chance(0.5) }, (x) => c.buildSafeVisibleFallbackFromDraft(x.prompt, x.draft, x.task, x.direct));
  run(`choice ${i}`, "choice", { text: text() }, (x) => c.looksLikeInternalTechnicalChoice(x.text));
  run(`keep ${i}`, "keep", { config: context(), decision: decision(), text: text(), stuck: chance(0.2) }, (x) => c.shouldKeepClarificationInternal(ctx(x.config), x.decision, x.text, x.stuck));
  run(`internal ${i}`, "internal", { decision: decision() }, (x) => c.toInternalClarificationDecision(x.decision));
  run(`draft ${i}`, "draft", { config: context(), draft: text(), decision: decision(), evidence: evidence() }, (x) => c.resolveDraftClarificationIntervention(ctx(x.config), x.draft, { decision: x.decision, evidence: x.evidence }));
  const value = () => pick([text(), "", 7, null, undefined, ["A", "B"], [" ", 3, "C"], "A"]);
  run(`ask ${i}`, "ask", { config: context(), input: { question: value(), context: value(), options: value(), recommended: value() }, decision: decision(), evidence: evidence() }, (x) =>
    c.resolveAskUserClarificationIntervention(ctx(x.config), x.input, { decision: x.decision, evidence: x.evidence }, (v: unknown) => (typeof v === "string" ? v.trim() : "")));
  run(`tool ${i}`, "tool", { tools: pick([undefined, [], tools(), tools()]), touched: pick([[], ["a.cs"]]) }, (x) => d.selectLoopRecoveryDelegationTool(x.tools, x.touched) ?? null);
  run(`clause ${i}`, "clause", { prompt: text() }, (x) => s.firstClause(x.prompt));
  run(`push ${i}`, "push", { response: pick([undefined, "", text()]), gate: text() }, (x) => {
    const messages: any[] = [];
    s.pushContinuationMessages({ responseText: x.response, session: { messages } }, x.gate);
    return messages;
  });
}
for (const kind of ["plan_review", "blocked", "ask_user", "final_answer", "internal_continue", "terminal_failure", ""]) run(`waits ${kind}`, "waits", { kind }, (x) => s.waitsOnOwner(x.kind));
rec.write();

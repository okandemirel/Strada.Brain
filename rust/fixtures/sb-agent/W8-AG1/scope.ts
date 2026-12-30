// The run-scoped state around withTaskExecutionContext, and the clarification review of ask_user.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createInitialState } from "../../../../src/agents/agent-state.js";
import { build, capabilities, logs, providers } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 6 });
const rec = recorder("W8-AG1-scope");

type Step =
  | { probe: true }
  | { fail: string }
  | { throws: string }
  | { enter: Record<string, unknown>; body: Step[] };

const ctx = (taskRunId?: string, chatId = "chat-1", extra: Record<string, unknown> = {}) => ({ chatId, userId: "u-1", ...(taskRunId === undefined ? {} : { taskRunId }), ...extra });
const enter = (context: Record<string, unknown>, ...body: Step[]): Step => ({ enter: context, body });
const probe: Step = { probe: true };
const fail: Step = { fail: "grep" };

const SCOPES: Array<[string, Step[]]> = [
  ["outside", [probe, fail, probe]],
  ["no run id", [enter(ctx(), probe, fail), probe]],
  ["empty run id", [enter(ctx(""), probe, fail), probe]],
  ["one run", [enter(ctx("run-1"), probe, fail, probe), probe]],
  ["nested same run", [enter(ctx("run-1"), fail, enter(ctx("run-1"), fail, probe), probe, enter(ctx("run-1"), probe)), probe]],
  ["nested other run", [enter(ctx("run-1"), fail, enter(ctx("run-2"), fail, probe), probe), probe]],
  ["nested other chat", [enter(ctx("run-1"), fail, enter(ctx("run-1", "chat-2"), fail, probe), probe), probe]],
  ["the run throws", [enter(ctx("run-1"), fail, { throws: "it broke" }), probe]],
  ["answering and delegated", [enter(ctx("run-1", "chat-1", { answering: true, delegated: true, identityKey: "id-1", conversationId: "conv-1" }), probe)]],
];

for (const [name, steps] of SCOPES) {
  await rec.caseAsync(`scope ${name}`, "scope", { steps }, async () => {
    const o = build();
    const seen: unknown[] = [];
    async function walk(body: Step[]): Promise<void> {
      for (const step of body) {
        if ("probe" in step) {
          const held = o.getTaskExecutionContext();
          seen.push(["probe",
            held ? [held.chatId, held.taskRunId ?? null] : null,
            [o.resolveTaskRunId("chat-1") ?? null, o.resolveTaskRunId("chat-2") ?? null, o.resolveTaskRunId() ?? null, o.resolveTaskRunId("") ?? null, o.resolveTaskRunId("chat-1", "given") ?? null, o.resolveTaskRunId("chat-1", "") ?? null],
            o.runScope("chat-1"),
            [...o.toolConsecutiveErrors.keys()],
          ]);
        } else if ("fail" in step) {
          o.trackToolError(o.toolBreakerScope("chat-1").key, step.fail, true);
        } else if ("throws" in step) {
          throw new Error(step.throws);
        } else {
          try {
            await o.withTaskExecutionContext(step.enter, () => walk(step.body));
          } catch (error: any) {
            seen.push(["threw", error.message]);
          }
        }
      }
    }
    await walk(steps);
    return seen;
  });
}

const input = { question: "  Which scene should I change? ", context: "Two scenes hold a tower.", options: [" Main ", "", 7, "Menu"], recommended: "Main" };
const CLARIFY: Array<[string, any]> = [
  ["asks", { input, reply: { decision: "ask_user", question: " Which one? ", options: ["A", " ", "B"], recommendedOption: " A ", reason: " only the person knows " } }],
  ["asks with blanks", { input, reply: { decision: "ask_user", question: "   ", reason: "  " } }],
  ["blocked", { input, reply: { decision: "blocked", reason: "needs a key" } }],
  ["asks a hard blocker", { input, reply: { decision: "ask_user", blockingType: "credential_or_access", question: " Which key? ", options: ["A", " ", "B"], recommendedOption: " A ", reason: " only the person knows " } }],
  ["asks a hard blocker with blanks", { input, reply: { decision: "ask_user", blockingType: "credential_or_access", question: "   ", options: "none", reason: "  " } }],
  ["blocked hard", { input: { question: "May I delete it?" }, reply: { decision: "blocked", blockingType: "risky_irreversible_action", reason: "needs a yes" } }],
  ["kept inside", { input, reply: { decision: "internal_continue", reason: "look it up", recommendedNextAction: "search the project" }, touchedFiles: ["a.cs"] }],
  ["unreadable", { input, reply: "no idea" }],
  ["no fields", { input: {}, reply: "no idea" }],
  ["reviewer fails", { input, throws: "503 overloaded" }],
];

for (const [name, spec] of CLARIFY) {
  await rec.caseAsync(`clarify ${name}`, "clarify", spec, async () => {
    const calls: any[] = [];
    const provider = {
      name: "mock",
      capabilities: capabilities(),
      chat: async (system: string, messages: unknown[]) => {
        calls.push(["chat", system.slice(-400), messages]);
        if (spec.throws) throw new Error(spec.throws);
        return { text: typeof spec.reply === "string" ? spec.reply : JSON.stringify(spec.reply), toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 5, outputTokens: 3, totalTokens: 8 } };
      },
    };
    const o = build({ providerManager: providers(provider) });
    o.recordExecutionTrace = (p: any) => calls.push(["trace", p.chatId, p.identityKey, p.assignment.providerName, p.assignment.role, p.phase, p.source]);
    o.recordAuxiliaryUsage = (p: string, u: any, _h: unknown, m: unknown) => calls.push(["usage", p, u ? [u.inputTokens, u.outputTokens] : null, m ?? null]);
    o.recordPhaseOutcome = (p: any) => calls.push(["outcome", p.assignment.providerName, p.phase, p.source, p.status, p.reason, p.telemetry !== undefined]);
    o.recordRuntimeArtifactEvaluation = () => calls.push(["artifact"]);
    logs();
    let result: unknown = null;
    let thrown: unknown = null;
    try {
      result = await o.resolveAskUserClarificationIntervention({
        chatId: "chat-1", identityKey: "identity-1", toolCall: { id: "c1", name: "ask_user", input: spec.input },
        prompt: "Move the tower", state: createInitialState("Move the tower"), touchedFiles: spec.touchedFiles,
      });
    } catch (error: any) {
      thrown = error.message;
    }
    return { result, thrown, calls, logs: logs().filter((l) => /^(warn|error)/.test(l)) };
  });
}

rec.write();

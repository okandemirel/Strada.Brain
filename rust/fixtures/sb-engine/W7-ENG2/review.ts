// Records the two reviews of review.ts the runs do not reach: the shell command review and the
// visibility review, with every collaborator that can answer oddly or throw.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, maybe, pick, seed } from "../../sb-turn/W7-TURN1/common.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { reviewShellCommandWithProvider, runVisibilityReview } from "../../../../src/agent-core/engine/review.js";
import { installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("error", join(tmpdir(), "eng2-review.log"));
const rec = recorder("W7-ENG2-review");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const telemetry = (t: any) => (t ? [t.verifierDecision, t.phaseVerdict, t.phaseVerdictScore, t.retryCount, t.failureFingerprint, t.inputTokens, t.outputTokens] : null);
const TASK = { type: "code-generation", complexity: "moderate", criticality: "medium" };

async function drive(op: string, w: any): Promise<string[]> {
  const trace: string[] = [];
  let ticks = 0;
  let done = false;
  const spin = () => { if (!done && ticks < 1000) { ticks++; queueMicrotask(spin); } };
  const push = (name: string, value: unknown) => { trace.push(`${ticks} ${name} ${J(value)}`); };
  const thrown = (who: string) => { if (w.fail === who) throw new Error(`${who} broke`); };
  const provider = (name: string): any => {
    const answer = (how: string, system: string, messages: any[], options: any) => {
      push(how, [name, system, messages, options ?? null]);
      thrown("provider");
      return { text: w.reply, toolCalls: [], stopReason: "end_turn", usage: w.usage, servedBy: w.served };
    };
    return {
      name, capabilities: { streaming: w.streams },
      chat: async (s: string, m: any[], _t: any, o: any) => answer("chat", s, m, o),
      ...(w.streams === undefined ? {} : {
        chatStream: async (s: string, m: any[], _t: any, chunk: (text: string) => void, o: any) => {
          for (const part of w.chunks) chunk(part);
          return answer("chatStream", s, m, o);
        },
      }),
    };
  };
  const main = provider("chain");
  const manager = {
    getProvider: (key: string) => { push("getProvider", key); thrown("getProvider"); return main; },
    getActiveInfo: (key: string) => { push("activeInfo", key); return w.active && { providerName: w.active.name, model: w.active.model }; },
    listAvailable: () => [{ name: "chain", label: "Chain", defaultModel: "m-list" }],
    ...(w.picks ? { buildPickedProvider: (p: any, b: any, order: any) => { push("picked", [p.seat, p.model, b, order ?? null]); return w.picks.unbuildable ? undefined : provider("picked"); } } : {}),
  };
  const counters = {
    metrics: { recordTokenUsage: (i: number, o: number, p: string) => push("metrics", [i, o, p]) },
    rateLimiter: { recordTokenUsage: (i: number, o: number, p: string, m: any, c: any) => { push("rate", [i, o, p, m ?? null, c?.cacheReadInputTokens ?? null]); thrown("rate"); } },
  };
  const deps: any = {
    getSupervisorRoutingContext: () => ({ providerManager: manager, taskClassifier: { classify: () => TASK }, ...counters }),
    ...counters,
    resolveTaskRunId: (chat?: string, explicit?: string) => explicit ?? `run-of-${chat}`,
    providerRouter: {
      recordExecutionTrace: (r: any) => { push("trace", [r.provider, r.model ?? null, r.role, r.phase, r.source, r.reason, r.identityKey, r.chatId, r.taskRunId, r.task.type]); thrown("trace"); },
      recordPhaseOutcome: (r: any) => { push("outcome", [r.provider, r.model ?? null, r.role, r.phase, r.source, r.status, String(r.reason), r.identityKey, telemetry(r.telemetry), r.task.type]); if (w.fail === "outcome" || w.fail === r.status) throw new Error("outcome broke"); },
    },
    metricsRecorder: null,
    providerManager: manager,
    systemPrompt: () => "SYSTEM",
    taskClassifier: { classify: (p: string) => { push("classify", p); return { ...TASK, type: "analysis" }; }, classifyToolCall: () => TASK },
    streamingEnabled: w.streaming,
    onUsage: w.ownSink ? (u: any) => push("depsUsage", [u.provider, u.model ?? null, u.inputTokens]) : undefined,
  };
  const onUsage = w.sink ? (u: any) => push("onUsage", [u.provider, u.model ?? null, u.inputTokens, u.outputTokens]) : undefined;
  let uninstall = () => {};
  if (w.picks) {
    const chooser: any = {
      choose: (r: any) => { push("choose", [r.kind, r.role, r.baseline.seat, r.baseline.model]); return w.picks.stands ? undefined : { seat: "better", model: "m-better", newcomer: false, accountListedModel: false, why: "record" }; },
      trial: () => undefined, standing: () => ({ label: "strong", n: 9, price: 1 }), stands: () => true,
    };
    uninstall = installModelSelector(new ModelSelector(chooser, () => {}, Date.now));
  }
  queueMicrotask(spin);
  try {
    if (op === "shell") {
      const out = await reviewShellCommandWithProvider(deps, "chat-1", w.command, w.mode, { ...w.options, onUsage }, w.input);
      push("result", [out.approved, out.reason === undefined ? "<absent>" : out.reason]);
    } else {
      const seat = (role: string) => ({ role, providerName: `p-${role}`, modelId: `m-${role}`, provider: main, reason: "because" });
      const strategy: any = { task: TASK, planner: seat("planner"), executor: seat("executor"), reviewer: seat("reviewer"), synthesizer: seat("synthesizer"), usesMultipleProviders: w.several, providerPinned: false };
      const out = await runVisibilityReview(deps, { chatId: "chat-1", identityKey: "id-1", prompt: w.prompt, draft: w.draft, evidence: w.evidence, task: TASK as any, strategy, canInspectLocally: w.local, usageHandler: onUsage });
      push("result", [out.decision ?? null, out.usage?.totalTokens ?? null]);
    }
  } catch (e: any) {
    push("threw", [e.name, e.message]);
  }
  done = true;
  uninstall();
  return trace;
}

const COMMANDS = [
  "ls", "git status && ls -la", "npm test", "dotnet build", "dotnet test /projects/game/Game.sln", "dotnet build /projects/game/Game.sln", "rm -rf /", "git checkout -- a.cs",
  "/opt/unity/Editor/Unity -batchmode -projectPath /projects/game -runTests -testPlatform EditMode -logFile -", "grep -rn x src", "echo é𝔘 > a", "", "  dotnet build  ", "cat a\nrm b",
  "dotnet build /projects/source/Game.sln", "sed -n 1,3p a.cs", "npm run build", "Unity -batchmode -quit -projectPath .",
];
const REASONS: any[] = ['"fine"', '""', "5", "null", '["a","b"]', '{"a":1}', "true", '"é𝔘"', undefined];
const shellReply = () => {
  const parts = [`"decision":${pick(['"approve"', '"approve"', '"reject"', '"reject"', '"maybe"', "null", "true"])}`];
  const reason = pick(REASONS);
  if (reason !== undefined) parts.push(`"reason":${reason}`);
  if (chance(0.5)) parts.push(`"taskAligned":${pick(["true", "false", '"no"', "null"])}`);
  if (chance(0.5)) parts.push(`"bounded":${pick(["true", "false", "0"])}`);
  const json = `{${parts.join(",")}}`;
  return pick([json, json, json, "```json\n" + json + "\n```", `Verdict: ${json} thanks`, "", "no idea", "[]", "[1]", '"approve"', "null", `{${json}`]);
};
const seen = () => ({
  streams: pick([undefined, true, true, false]), chunks: pick([[], ["{}"], ['{"decision":', '"approve"}'], [""]]), streaming: pick([undefined, true, false]),
  usage: maybe(0.8, () => ({ inputTokens: 1 + int(9), outputTokens: int(4), totalTokens: 9, cacheReadInputTokens: maybe(0.3, () => 2) })),
  served: maybe(0.5, () => pick([{ provider: "claude", model: "m-served" }, { provider: "gemini" }])),
  active: maybe(0.7, () => pick([{ name: "claude", model: "m-active" }, { name: "openai" }, { model: "m-alone" }])),
  picks: maybe(0.3, () => ({ unbuildable: maybe(0.2, () => true), stands: maybe(0.2, () => true) })),
  sink: chance(0.5), ownSink: chance(0.5),
});
const BLOCKS = [
  "plain  text\n here", "", [{ type: "text", text: "a block" }, { type: "tool_use", id: "t", name: "file_read", input: { path: "a.cs", n: 1 } }, { type: "tool_result", tool_use_id: "t", content: "result\ttext" }],
  [{ type: "image", source: {} }, { type: "text", text: "" }], [], "w".repeat(219) + "😀 tail", [{ type: "tool_use", id: "t", name: "x" }], [{ type: "tool_result", tool_use_id: "t", content: [{ type: "text", text: "inner" }] }],
];
for (let i = 0; i < 300; i++) {
  const w = {
    ...seen(), command: pick(COMMANDS), mode: pick(["interactive", "background", "delegated"]), reply: shellReply(),
    options: {
      userId: maybe(0.4, () => pick(["user-9", " ", ""])), taskPrompt: maybe(0.7, () => pick(["fix  the\nloader", "   ", "é𝔘 task"])),
      sessionMessages: maybe(0.6, () => Array.from({ length: int(7) }, () => ({ role: pick(["user", "assistant"]), content: pick(BLOCKS) }))),
      projectPath: maybe(0.6, () => "/projects/game"), sourceProjectPath: maybe(0.3, () => "/projects/source"),
    },
    input: {
      ...(chance(0.6) ? { working_directory: pick(["src", " . ", "", null, 5, "../other", "/projects/game/sub"]) } : {}),
      ...(chance(0.6) ? { timeout_ms: pick([5000, "60000", "soon", null, true, "", 1e21, -1, "0x10"]) } : {}),
    },
    fail: maybe(0.3, () => pick(["provider", "getProvider", "trace", "rate", "outcome", "approved", "blocked", "failed"])),
  };
  await rec.caseAsync(`shell ${i}`, "shell", w, () => drive("shell", w));
}
for (let i = 0; i < 120; i++) {
  const word = pick(['"allow"', '"internal_continue"', '"INTERNAL-continue"', '"other"', "5", "null"]);
  const json = `{"decision":${word},"reason":${pick(['"because"', '""', "5", "null"])},"recommendedNextAction":${pick(['"read it"', "7", '""'])}}`;
  const w = {
    ...seen(), reply: pick([json, json, json, word, "```json\n" + json + "\n```", `so ${json}.`, "", "hm", "[]"]),
    prompt: pick(["do it", "é𝔘", ""]), draft: pick(["Done.", "You could run the tests.", ""]), local: chance(0.5), several: chance(0.5),
    evidence: { totalStepCount: int(9), inspectionStepCount: int(3), verificationStepCount: int(3), mutationStepCount: int(3), recentSteps: pick([[], ["- read a.cs", "built"]]), touchedFiles: pick([[], ["a.cs"]]) },
    fail: maybe(0.3, () => pick(["provider", "trace", "rate", "outcome", "approved", "continued"])),
  };
  await rec.caseAsync(`visibility ${i}`, "visibility", w, () => drive("visibility", w));
}
rec.write();

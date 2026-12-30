// Supervisor admission with every decision and reason, the role prompt and the synthesis.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { runBudget } from "../../../../src/agent-core/control/budget-scope.js";
import { ProviderRouter } from "../../../../src/agent-core/routing/provider-router.js";
import { build, capabilities, channel, logs, providers } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 2 });
const rec = recorder("W8-AG1-admission");

const image = { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo=" } };
const text = (t: string) => ({ type: "text", text: t });

const COMPLEX = "Refactor the authentication architecture across all modules, migrate the database schema, add integration tests and verify the whole system end to end";
const SIMPLE = "rename a variable";
const PROMPTS = [
  "hi", SIMPLE, "write one C# file under Assets/Scripts that logs a message when the game starts up today",
  "add a weather service, its config and two tests", "fix the null reference error in PlayerController", COMPLEX,
  "Design and implement a multiplayer inventory system with persistence, networking and a UI, then profile it",
  "", "   ", "😀".repeat(50) + " refactor the architecture and migrate every service",
];

const tree = (nodes: Array<[string, string | null]>) => ({ rootId: "g0", sessionId: "s", taskDescription: "a goal", nodes, createdAt: 1 });
const asTree = (t: any) => t && {
  rootId: t.rootId, sessionId: t.sessionId, taskDescription: t.taskDescription, createdAt: t.createdAt,
  nodes: new Map(t.nodes.map(([id, parentId]: any) => [id, { id, parentId, task: `do ${id}`, dependsOn: [], depth: parentId ? 1 : 0, status: "pending", createdAt: 1, updatedAt: 1 }])),
};

const attachment = (type: string, extra: Record<string, unknown> = {}) => ({ type, name: `file.${type}`, ...extra });

interface Row {
  name: string;
  input: any;
}
const base = { prompt: COMPLEX, chatId: "chat-1" };
const rows: Row[] = [];
for (const [i, prompt] of PROMPTS.entries()) rows.push({ name: `prompt ${i}`, input: { params: { prompt, chatId: "chat-1" } } });
for (const [i, prompt] of PROMPTS.entries()) rows.push({ name: `prompt moderate ${i}`, input: { threshold: "moderate", params: { prompt, chatId: "chat-1" } } });
const add = (name: string, input: any) => rows.push({ name, input: { ...input, params: { ...base, ...(input.params ?? {}) } } });
add("no brain", { brain: null });
add("not decomposable", { brain: { should: false } });
add("null result", { brain: { result: null } });
add("brain throws", { brain: { throws: "node runner exploded" } });
add("brain throws, aborted", { brain: { throws: "boom" }, aborted: true });
add("brain throws, report", { brain: { throws: "boom" }, report: true, params: { prompt: COMPLEX } });
add("brain throws, report fails", { brain: { throws: "boom" }, report: "fail" });
add("brain throws, channel fails", { brain: { throws: "boom" }, channelFails: true });
add("busy", { busy: true });
add("busy conversation", { busy: true, params: { conversationId: "conv-9", channelType: " web " } });
add("activation throws", { activation: "throw" });
add("activation", { activation: "ok" });
add("goal tree of one", { params: { prompt: SIMPLE, goalTree: tree([["g0", null]]) } });
add("goal tree of chain", { params: { prompt: SIMPLE, goalTree: tree([["g0", null], ["g1", "g0"]]) } });
add("goal tree of two", { params: { prompt: SIMPLE, goalTree: tree([["g0", null], ["g1", "g0"], ["g2", "g0"]]) } });
add("goal tree with image", { provider: { vision: true, reply: "- a red error dialog" }, params: { prompt: SIMPLE, goalTree: tree([["g0", null], ["g1", "g0"], ["g2", "g0"]]), userContent: [text("look"), image] } });
add("everything passed", {
  params: { conversationId: "conv-1", channelType: "web", userId: "u-1", taskRunId: "task-1", userContent: "plain text content" },
  usage: true,
});
const rich: Array<[string, any]> = [
  ["image block", { userContent: [text("see this"), image] }],
  ["image only", { userContent: [image] }],
  ["text blocks only", { userContent: [text("a"), text("b")] }],
  ["tool use block", { userContent: [{ type: "tool_use", id: "t1", name: "grep", input: { q: 1 } }] }],
  ["tool result block", { userContent: [{ type: "tool_result", tool_use_id: "t1", content: "found it" }] }],
  ["attachments", { attachments: [attachment("image", { mimeType: "image/png", data: { $bytes: "iVBORw0KGgo=" }, size: 8 }), attachment("file", { url: "https://example.invalid/a.txt" })] }],
  ["video and audio", { attachments: [attachment("video"), attachment("audio", { mimeType: "audio/ogg", size: 3 }), attachment("document", { mimeType: "application/pdf", size: 2_000_000 })] }],
  ["unsupported image", { attachments: [attachment("image", { mimeType: "image/tiff", size: 8 })] }],
  ["empty attachments", { attachments: [] }],
  ["string content with attachment", { userContent: "typed", attachments: [attachment("file")] }],
  ["blocks with attachment notes", { userContent: [text("typed"), image], attachments: [attachment("image", { mimeType: "image/png", url: "https://example.invalid/x.png" })] }],
];
for (const [name, extra] of rich) {
  add(`no vision ${name}`, { params: extra });
  add(`vision ${name}`, { provider: { vision: true, reply: "- a red error dialog <!-- internal --> " }, params: extra });
}
add("vision reply empty", { provider: { vision: true, reply: "   " }, params: { userContent: [image] } });
add("vision throws", { provider: { vision: true, throws: "vision down" }, params: { userContent: [image] } });
add("vision usage", { provider: { vision: true, reply: "ok", usage: { inputTokens: 10, outputTokens: 4 }, servedBy: { provider: "backup", model: "m-2" } }, params: { userContent: [image] } });
add("vision candidate", { provider: { vision: false }, candidates: [{ name: "blind", vision: false }, { name: "seer", vision: true }], seer: "- seen", params: { userContent: [image] } });
add("vision candidate without provider vision", { provider: { vision: false }, candidates: [{ name: "seer", vision: true }], seerBlind: true, params: { userContent: [image] } });
add("usage handed on", { usage: true, onUsage: true });
add("vision usage handed on", { onUsage: true, provider: { vision: true, reply: "ok", usage: { inputTokens: 10, outputTokens: 4 } }, params: { userContent: [image] } });
add("tool use without input", { params: { userContent: [{ type: "tool_use", id: "t1", name: "grep" }] } });
add("supervisor result", { brain: { result: { success: true, output: "done all", partial: false } } });

function revive(v: any): any {
  if (Array.isArray(v)) return v.map(revive);
  if (v && typeof v === "object") {
    if (typeof v.$bytes === "string") return Buffer.from(v.$bytes, "base64");
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, revive(x)]));
  }
  return v;
}

for (const { name, input } of rows) {
  await rec.caseAsync(name, "admission", input, async () => {
    logs();
    const calls: unknown[] = [];
    const sent: unknown[] = [];
    const spec = input.provider ?? { vision: false, reply: "" };
    const scripted = (providerName: string, vision: boolean, reply: any) => ({
      name: providerName,
      capabilities: capabilities(vision),
      chat: async (system: string, messages: unknown[]) => {
        calls.push(["chat", providerName, system, messages]);
        if (reply.throws) throw new Error(reply.throws);
        return { text: reply.reply ?? "", toolCalls: [], stopReason: "end_turn", usage: reply.usage, servedBy: reply.servedBy };
      },
    });
    const main = scripted("mock", spec.vision, spec);
    const seer = scripted("seer", !input.seerBlind, { reply: input.seer });
    const provider = providers(main, {
      getProviderByName: (n: string) => (n === "seer" ? seer : main),
      listExecutionCandidates: () => (input.candidates ?? []).map((c: any) => ({ name: c.name, label: c.name, defaultModel: `${c.name}-1` })),
      getProviderCapabilities: (n: string) => capabilities((input.candidates ?? []).find((c: any) => c.name === n)?.vision ?? false),
    });
    const controller = new AbortController();
    if (input.aborted) controller.abort();
    const brain = input.brain === null ? undefined : {
      shouldExecute: (task: string, goalTree: any) => {
        calls.push(["shouldExecute", task, goalTree?.nodes.size ?? null]);
        return input.brain?.should ?? true;
      },
      execute: async (task: string, context: any) => {
        calls.push(["execute", task, {
          chatId: context.chatId, channelType: context.channelType ?? null, userId: context.userId ?? null,
          conversationId: context.conversationId ?? null, taskRunId: context.taskRunId ?? null,
          attachments: context.attachments?.length ?? null, userContent: context.userContent ?? null,
          planningPrompt: context.planningPrompt, goalTree: context.goalTree?.nodes.size ?? null,
          budget: context.runBudget ? (runBudget() === context.runBudget ? "scoped" : "unscoped") : null,
        }]);
        if (input.onUsage) context.onUsage({ provider: "node-provider", inputTokens: 2, outputTokens: 1 });
        if (input.usage) {
          context.onPlanningUsage?.({ provider: "planner-provider", model: "planner-model", usage: { inputTokens: 7, outputTokens: 3 } });
        }
        if (input.brain?.throws) throw new Error(input.brain.throws);
        return input.brain && "result" in input.brain ? input.brain.result : { success: true, output: "supervised", partial: false };
      },
    };
    const ch = channel(sent);
    if (input.channelFails) {
      ch.sendText = async () => { throw new Error("channel gone"); };
      ch.sendMarkdown = async () => { throw new Error("channel gone"); };
    }
    const o = build({
      providerManager: provider,
      channel: ch,
      ...(brain ? { supervisorBrain: brain } : {}),
      ...(input.threshold ? { supervisorComplexityThreshold: input.threshold } : {}),
    });
    const onUsage = input.onUsage ? (e: any) => calls.push(["onUsage", e.provider, e.inputTokens, e.outputTokens]) : undefined;
    o.recordProviderUsage = (p: string, u: unknown, h: unknown, m: unknown) => calls.push(["usage", p, u ?? null, m ?? null, h !== undefined && h === onUsage]);
    const params: any = revive(input.params);
    const p = { ...params, goalTree: asTree(params.goalTree) };
    if (input.aborted) p.signal = controller.signal;
    if (onUsage) p.onUsage = onUsage;
    if (input.report) p.reportUpdate = async (note: string) => { calls.push(["report", note]); if (input.report === "fail") throw new Error("no monitor"); };
    if (input.activation) p.onActivated = async (narrative: unknown) => { calls.push(["activated", narrative]); if (input.activation === "throw") throw new Error("ui"); };
    if (input.busy) o.activeSupervisorScopes.add(o.resolveSupervisorScope(p.chatId, p.channelType, p.conversationId));
    const d = await o.evaluateSupervisorAdmission(p);
    return {
      decision: { path: d.path, reason: d.reason, ...(d.result ? { success: d.result.success, output: d.result.output } : {}) },
      calls,
      sent,
      scopes: [...o.activeSupervisorScopes],
      logs: logs().filter((l) => /^(warn|debug\|Supervisor)/.test(l)),
    };
  });
}

// The role prompt of a pinned strategy, and the synthesis over a finished run.
const steps = (n: number) => Array.from({ length: n }, (_, i) => ({ toolName: `tool_${i}`, success: i % 3 !== 0, summary: `step ${i} said 😀` }));
const SYNTH: Array<[string, any]> = [
  ["draft empty", { prompt: "p", draft: "" }],
  ["draft markers only", { prompt: "p", draft: "  " }],
  ["single provider", { prompt: "p", draft: "a draft", single: true }],
  ["no router", { prompt: "p", draft: "a draft", noRouter: true }],
  ["literal single", { prompt: 'Reply with exactly: DONE', draft: "all good", single: true }],
  ["synthesized", { prompt: "summarize the run", draft: "the draft", steps: 3, plan: "1. look\n2. fix", reply: "Here is the result." }],
  ["many steps", { prompt: "p", draft: "d", steps: 11, reply: "r" }],
  ["literal", { prompt: 'Reply with exactly: DONE', draft: "d", reply: "DONE and more" }],
  ["empty reply", { prompt: "p", draft: "the draft", reply: "   " }],
  ["throws", { prompt: "p", draft: "the draft", throws: "synth down" }],
  ["served by another", { prompt: "p", draft: "d", reply: "r", usage: { inputTokens: 5, outputTokens: 2 }, servedBy: { provider: "backup", model: "m-9" } }],
];
for (const [name, input] of SYNTH) {
  await rec.caseAsync(`synthesis ${name}`, "synthesis", input, async () => {
    const calls: unknown[] = [];
    const provider = {
      name: "mock",
      capabilities: capabilities(),
      chat: async (system: string, messages: unknown[]) => {
        calls.push(["chat", system, messages]);
        if (input.throws) throw new Error(input.throws);
        return { text: input.reply ?? "", toolCalls: [], stopReason: "end_turn", usage: input.usage, servedBy: input.servedBy };
      },
    };
    const manager = providers(provider);
    const o = build({ providerManager: manager, streamingEnabled: false, ...(input.noRouter ? {} : { providerRouter: new ProviderRouter(manager as never, "balanced") }) });
    const strategy = o.buildFixedSupervisorExecutionStrategy(input.prompt, "identity-1", "mock", "default", provider);
    const rolePrompts = ["planner", "executor", "reviewer", "synthesizer"].map((r) => o.buildSupervisorRolePrompt(strategy, strategy[r]));
    strategy.usesMultipleProviders = !input.single;
    const slim = (p: any) => ({ ...p, assignment: [p.assignment.role, p.assignment.providerName, p.assignment.modelId ?? null, p.assignment.servedBy ?? null], task: p.task });
    o.recordExecutionTrace = (p: any) => calls.push(["trace", slim(p)]);
    o.recordPhaseOutcome = (p: any) => calls.push(["outcome", slim(p)]);
    o.recordProviderUsage = (p: string, u: unknown, _h: unknown, m: unknown) => calls.push(["usage", p, u ?? null, m ?? null]);
    const visible = await o.synthesizeUserFacingResponse({
      chatId: "chat-1", identityKey: "identity-1", prompt: input.prompt, draft: input.draft,
      agentState: { stepResults: steps(input.steps ?? 0), plan: input.plan ?? null },
      strategy, systemPrompt: "SYSTEM",
    });
    return { visible, task: strategy.task, rolePrompts, catalog: [strategy.planner.assignmentVersion ?? null, strategy.planner.catalogVersion ?? null], calls };
  });
}

rec.write();

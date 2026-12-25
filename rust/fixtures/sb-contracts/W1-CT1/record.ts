// Records the files of unit W1-CT1 at their exports.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-contracts/W1-CT1/record.ts \
//     rust/fixtures/sb-contracts/W1-CT1/cases.json
//
// `SB_SEED` draws other random inputs; `heldout.json` was made with one after the port.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import * as events from "../../../../src/agent-core/events/agent-event.js";
import * as state from "../../../../src/agents/agent-state.js";
import * as agents from "../../../../src/agents/multi/agent-types.js";
import * as delegation from "../../../../src/agents/multi/delegation/delegation-types.js";
import { hasToolCalls } from "../../../../src/agents/providers/provider-core.interface.js";
import * as providers from "../../../../src/agents/providers/provider.interface.js";
import * as supervisor from "../../../../src/agents/supervisor/supervisor-types.js";
import * as input from "../../../../src/agents/tools/tool-input.js";
import * as tools from "../../../../src/agents/tools/tool.interface.js";
import * as rejection from "../../../../src/channels/attachment-rejection.js";
import * as channels from "../../../../src/channels/channel-core.interface.js";
import * as messages from "../../../../src/channels/channel-messages.interface.js";
import * as confirmation from "../../../../src/channels/confirmation-payload.js";
import { ToolCategories } from "../../../../src/core/tool-registry-types.js";
import * as tasks from "../../../../src/tasks/types.js";
import * as types from "../../../../src/types/index.js";

createLogger("warn", join(tmpdir(), "sb-contracts.log"));
let warned: unknown[] = [];
getLogger().warn = ((message: string, meta: unknown) => {
  warned.push([message, meta]);
  return getLogger();
}) as never;

const record = recorder("sb-contracts/W1-CT1");
const rand = random(Number(process.env.SB_SEED ?? 20261225));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: Math.floor(rand() * most) }, () => pick(items)).join(between);
const times = (n: number, make: (i: number) => void): void => {
  for (let i = 0; i < n; i++) make(i);
};
let serial = 0;
const add = (op: string, inp: unknown, call: () => unknown): void =>
  record.case(`${op} ${serial++}`, op, inp, call);

const TEXT = ["a", "B", " ", "\t", "\u00a0", "\u2028", "\ufeff", "\u200b", ":", "-", "7", "0", "é", "İ", "😀", "\ud800", "\udc00", '"', "\\", "\n", "\u0001", "…", "_", "."];
// Ids and names are UTF-8 strings in the port: no lone surrogate reaches them.
const ID_TEXT = TEXT.filter((t) => t !== "\ud800" && t !== "\udc00");
const KEYS = ["a", "b", "A", "10", "2", "0", "01", "4294967294", "4294967295", "path", "file", "name", "new_path", "é", "\ud800", "\ue000", "😀", "toString", "constructor", ""];
const NUMBERS = [0, -0, 1, -1, 2.5, -2.5, 3, 12, 199, 200, 201, 1e21, 1e-7, 9007199254740993, NaN, Infinity, -Infinity, 0.1 + 0.2];
const PHASES = Object.values(state.AgentPhase);

function value(depth: number): unknown {
  const kind = Math.floor(rand() * (depth > 2 ? 5 : 8));
  if (kind === 0) return pick([null, true, false]);
  if (kind === 1) return pick(NUMBERS);
  if (kind === 2) return draw(TEXT, 8);
  if (kind === 3) return pick(["", "  ", " 12 ", "-0", "-12", "+3", "1.5", "1e3", "0x10", "\u00a07\u2028", "9".repeat(400), "１２", "12a", "- 1"]);
  if (kind === 4) return pick([undefined, null]);
  if (kind === 5) return Array.from({ length: Math.floor(rand() * 4) }, () => value(depth + 1));
  return object(depth + 1);
}
function object(depth = 0): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  times(Math.floor(rand() * 5), () => {
    out[pick(KEYS)] = value(depth);
  });
  return out;
}

// ── Constants and tables ───────────────────────────────────────────────────
add("constants", null, () => ({
  delegationTypes: delegation.DEFAULT_DELEGATION_TYPES,
  escalation: delegation.ESCALATION_CHAIN,
  categories: Object.entries(ToolCategories),
  maxText: messages.MAX_INCOMING_TEXT_LENGTH,
  keepText: messages.INBOUND_TEXT_KEEP_LENGTH,
  notAnswered: confirmation.CONFIRMATION_NOT_ANSWERED,
  downloadFailed: rejection.ATTACHMENT_DOWNLOAD_FAILED,
  mismatch: rejection.ATTACHMENT_CONTENT_MISMATCH,
  daemonChannel: tasks.DAEMON_RUN_CHANNEL,
  goalChannel: tasks.GOAL_RUN_CHANNEL,
  systemChannels: [...tasks.SYSTEM_RUN_CHANNELS],
  statuses: Object.values(tasks.TaskStatus),
  active: [...tasks.ACTIVE_STATUSES],
  terminal: [...tasks.TERMINAL_STATUSES],
  phases: PHASES,
}));

// ── agent-state ────────────────────────────────────────────────────────────
for (const from of PHASES) {
  for (const to of PHASES) {
    add("transition", { from, to }, () => ({
      can: state.canTransition(from, to),
      state: state.transitionPhase({ ...state.createInitialState("t"), phase: from }, to),
    }));
  }
}
add("initial", "do it", () => state.createInitialState("do it"));
const targets: unknown[] = [undefined, {}, { path: "  " }, { path: "", file: "\u00a0", name: "n" }, { path: 3, new_path: " x " }, { name: "\ufeff" }, { new_path: "\u200b" }];
times(120, () => targets.push(object()));
for (const t of targets) add("target", t, () => state.stepTargetPath(t as never) ?? null);
const signed: unknown[] = [undefined, null, {}, { b: 1, a: 2 }, { "10": 1, "2": 2, b: 3, a: 4, "1": [] }, { u: undefined, n: NaN, z: -0 }, [undefined, { y: 1, x: undefined }], "x\ud800", 1e21];
times(150, () => signed.push(value(0)));
for (const s of signed) add("signature", s, () => state.stepInputSignature(s));
// Nesting far under and far over JavaScript's stack.
for (const depth of [50, 1000, 100_000]) {
  let deep: unknown = 1;
  times(depth, () => {
    deep = [deep];
  });
  add("deepSignature", depth, () => {
    try {
      return state.stepInputSignature(deep);
    } catch (error) {
      return { threw: (error as Error).name };
    }
  });
}

// ── agent-types, supervisor-types, tasks/types ─────────────────────────────
times(30, () => {
  const inp = { channelType: pick(["web", "cli", "telegram"]), id: draw(ID_TEXT, 10) };
  add("agentKey", inp, () => agents.resolveAgentKey(inp.channelType as never, inp.id));
});
times(60, () => {
  const snapshot = {
    provider: draw(ID_TEXT, 5),
    ...(rand() < 0.6 ? { model: draw(ID_TEXT, 5) } : {}),
    ...(rand() < 0.6 ? { updatedAt: pick(NUMBERS) } : {}),
    stale: rand() < 0.5,
    degraded: rand() < 0.5,
  };
  add("catalogVersion", snapshot, () => supervisor.createCatalogVersion(snapshot));
});
times(80, () => {
  const inp = { chatId: draw(ID_TEXT, 8), channelType: draw(ID_TEXT, 6), ...(rand() < 0.7 ? { conversationId: draw(ID_TEXT, 8) } : {}) };
  add("conversationKey", inp, () => tasks.getTaskConversationKey(inp.chatId, inp.channelType, inp.conversationId));
});
add("idShapes", null, () => ({
  task: /^task_[0-9a-f]{8}$/.test(tasks.generateTaskId()),
  agent: /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(agents.createAgentId()),
}));

// ── tool-input ─────────────────────────────────────────────────────────────
const NAMES = ["a", "count", "toString", "constructor", "__proto__", "hasOwnProperty", "name", "0"];
for (const digits of ["9007199254740993", "-9007199254740993", " 123456789012345678901234 "]) {
  const inp = { count: digits };
  add("integerArg", { input: inp, name: "count" }, () => input.integerArg(inp, "count"));
}
times(500, () => {
  const name = pick(NAMES);
  const inp: Record<string, unknown> = object();
  if (rand() < 0.8 && name !== "__proto__") inp[name] = value(0);
  add("integerArg", { input: inp, name }, () => input.integerArg(inp, name));
  const preview = input.summarizeInput(inp);
  add("require", { input: inp, name }, () => ({
    preview,
    string: input.requireString(inp, name, preview),
    nonEmpty: input.requireNonEmptyString(inp, name, preview),
  }));
});
// The preview cut, at and around 200 units, with a pair across it.
for (let n = 184; n <= 196; n++) {
  const inp = { k: `${"x".repeat(n)}😀😀tail` };
  add("summary", inp, () => input.summarizeInput(inp));
}

// ── tool.interface ─────────────────────────────────────────────────────────
const meta = (name: string) => ({ name, description: "d", category: "file", riskLevel: "safe", isReadOnly: true, requiresConfirmation: false });
for (const property of [false, true]) {
  for (const method of ["none", "value", "undefined", "throws"]) {
    add("metadata", { property, method }, () => {
      const calls: string[] = [];
      const tool = {
        name: "orig",
        description: "what it does",
        inputSchema: { type: "object", properties: {} },
        execute(this: { name: string }) {
          calls.push(`execute on ${this.name}`);
          return Promise.resolve({ content: "ran" });
        },
        ...(property ? { metadata: meta("from property") } : {}),
        ...(method === "none"
          ? {}
          : {
              getMetadata: () => {
                calls.push("getMetadata");
                if (method === "throws") throw new Error("no");
                return method === "value" ? meta("from method") : undefined;
              },
            }),
      };
      let read: unknown;
      try {
        read = tools.getToolMetadata(tool as never) ?? null;
      } catch (error) {
        read = { threw: (error as Error).message };
      }
      const copy = tools.namespaceRuntimeTool(tool as never, "ns.orig");
      void copy.execute({}, {} as never);
      return {
        read,
        copy: { name: copy.name, description: copy.description, inputSchema: copy.inputSchema, isPlugin: copy.isPlugin, metadata: tools.getToolMetadata({ metadata: copy.metadata } as never) ?? null },
        calls,
      };
    });
  }
}

// ── attachment rejection ───────────────────────────────────────────────────
times(25, () => {
  const rejected = Array.from({ length: Math.floor(rand() * 4) }, () => ({ name: draw(TEXT, 8), reason: draw(TEXT, 8) }));
  add("rejected", rejected, () => rejection.rejectedAttachmentsReply(rejected));
});

// ── channel-core ───────────────────────────────────────────────────────────
for (let mask = 0; mask < 64; mask++) {
  const names = ["startStreamingMessage", "updateStreamingMessage", "finalizeStreamingMessage", "sendTypingIndicator", "sendAttachment", "requestConfirmation"];
  const channel = Object.fromEntries(names.filter((_, i) => mask & (1 << i)).map((n) => [n, () => {}]));
  add("capabilities", mask, () => ({
    streaming: channels.supportsStreaming(channel),
    rich: channels.supportsRichMessaging(channel),
    interactive: channels.supportsInteractivity(channel),
  }));
}
for (const system of [true, false]) {
  const calls: unknown[] = [];
  const sender = {
    sendText: (c: string, t: string) => {
      calls.push(["sendText", c, t]);
      return Promise.resolve();
    },
    ...(system
      ? {
          sendSystemMessage: (c: string, t: string) => {
            calls.push(["sendSystemMessage", c, t]);
            return Promise.resolve();
          },
        }
      : {}),
  };
  add("notice", system, () => {
    void channels.sendChannelNotice(sender as never, "c1", "text");
    return [...calls];
  });
}

// ── channel-messages ───────────────────────────────────────────────────────
const units = [15_790, 15_798, 15_799, 15_800, 15_801, 15_999, 16_000, 16_001, 20_000];
for (const at of units) {
  for (const tail of ["", "a", "😀", "\ud800", "\udc00"]) {
    const body = { head: at, mid: tail, rest: pick([0, 1, 300]) };
    add("limit", body, () => {
      warned = [];
      const out = messages.limitIncomingText("x".repeat(body.head) + body.mid + "y".repeat(body.rest));
      // The run of x and y is written by its length.
      return { out: out.replace(/x{100,}/g, (m) => `<x ${m.length}>`).replace(/y{100,}/g, (m) => `<y ${m.length}>`), warned };
    });
  }
}

// ── confirmation-payload ───────────────────────────────────────────────────
times(40, () => {
  const uuid = draw(["a", "f", "0", "-", "9", "--"], 40);
  add("shortId", uuid, () => confirmation.shortConfirmationId(uuid));
});
times(30, () => {
  const inp = { id: draw(ID_TEXT, 5), index: pick(NUMBERS) };
  add("encode", inp, () => confirmation.encodeConfirmationChoice(inp.id, inp.index));
});
const payloads = ["", ":", ":1", "a:", "a:1", "a:007", "a:999", "a:1000", "a:-1", "a:1.0", "a: 1", "a:１", "a:b:2", "a::3", "😀:0", "a:0\n", "a\n:0"];
times(150, () => payloads.push(draw(["a", ":", "1", "2", "0", "-", " ", "\n", "١"], 9)));
for (const p of payloads) add("decode", p, () => confirmation.decodeConfirmationChoice(p) ?? null);
times(80, () => {
  const inp = { options: Array.from({ length: Math.floor(rand() * 4) }, (_, i) => `o${i}`), index: pick(NUMBERS) };
  add("optionAt", inp, () => confirmation.confirmationOptionAt(inp.options, inp.index) ?? null);
});
const MAXES = [-Infinity, -3, -1, -0, 0, 0.5, 1, 1.5, 2, 2.5, 3, 4, 5, 8, 20, NaN, Infinity];
times(500, () => {
  const inp = { text: draw(["a", "b", "😀", "\ud800", "\udc00", " "], 10), max: pick(MAXES) };
  add("fit", inp, () => confirmation.fitText(inp.text, inp.max));
});

// ── agent-event ────────────────────────────────────────────────────────────
const signal = { kind: "editing", message: "m", userSummary: "u" };
const bodies: Array<Record<string, unknown>> = [
  { type: "run.started", prompt: "p", mode: "m" },
  { type: "run.ending", reason: "r" },
  { type: "run.ended", status: "completed" },
  { type: "step.started", step: 1, phase: "planning" },
  { type: "step.completed", step: 1, phase: "executing" },
  { type: "phase.changed", from: "planning", to: "failed" },
  { type: "epoch.rolled", epoch: 2 },
  { type: "backoff", ms: 5, reason: "r" },
  { type: "intent.ack", summary: "s" },
  { type: "model.call.started", provider: "p", streaming: true },
  { type: "model.delta", channel: "answer", text: "t" },
  { type: "model.delta", channel: "reasoning", text: "t" },
  { type: "model.delta", channel: "tool-args", text: "t" },
  { type: "model.tool_call", toolName: "n", toolCallId: "i" },
  { type: "model.call.finished", stopReason: "end_turn", empty: false },
  { type: "tool.started", toolName: "n", toolCallId: "i" },
  { type: "tool.finished", toolName: "n", toolCallId: "i", success: true },
  { type: "narrative", signal },
  { type: "heartbeat", source: "tool-revive" },
  { type: "ask_user", question: "q", visibleText: "v" },
  { type: "show_plan", visibleText: "v" },
  { type: "error", message: "boom\ud800" },
  { type: "capability", message: "gone" },
];
for (const body of bodies) {
  const event = { runId: "r", seq: 1, ts: 2, ...body };
  add("progress", body, () => ({
    progress: events.agentEventToTaskProgress(event as never),
    visible: events.isVisibleContent(event as never),
  }));
}
for (const update of ["", "text", { kind: "goal", message: "g", files: ["f"] }]) {
  add("passThrough", update, () => events.agentEventToTaskProgress(update as never));
}

// ── types/index ────────────────────────────────────────────────────────────
add("shapes", null, () => ({
  ok: types.ok(1),
  err: types.err("e"),
  isOk: [types.isOk(types.ok(1)), types.isOk(types.err("e"))],
  some: types.some(1),
  none: types.none(),
  isSome: [types.isSome(types.some(0)), types.isSome(types.none())],
  brand: types.createBrand("id", "ChatId"),
  duration: types.durationMs(-1.5),
}));

for (const calls of [undefined, [], [{ id: "i", name: "n", input: {} }]]) {
  add("hasToolCalls", calls, () => hasToolCalls({ role: "assistant", content: "", ...(calls ? { tool_calls: calls } : {}) }));
}

// ── provider.interface: the calls, and the turn they resume in ─────────────
for (const streaming of [true, false]) {
  for (const hasStream of [true, false]) {
    for (const mode of [undefined, true, false]) {
      for (const behaviour of ["at once", "after a tick", "fails", "empty"]) {
        const name = { streaming, hasStream, mode: mode ?? null, behaviour };
        const log: unknown[] = [];
        const reply = async (which: string, onChunk?: (c: string) => void) => {
          if (behaviour === "after a tick") await null;
          if (behaviour === "fails") throw new Error(`${which} failed`);
          onChunk?.("");
          onChunk?.("he\ud83d");
          onChunk?.("\ude00y");
          return { text: behaviour === "empty" ? "" : `${which} text`, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 2, totalTokens: 3 } };
        };
        const provider = {
          name: "p",
          capabilities: { streaming },
          chat: (system: string, msgs: unknown, offered: unknown[], options?: { maxTokens?: number }) => {
            log.push(["chat", system, msgs, offered.length, options?.maxTokens ?? null]);
            return reply("chat");
          },
          ...(hasStream
            ? {
                chatStream: (system: string, msgs: unknown, offered: unknown[], onChunk: (c: string) => void, options?: { maxTokens?: number }) => {
                  log.push(["chatStream", system, msgs, offered.length, options?.maxTokens ?? null]);
                  return reply("chatStream", onChunk);
                },
              }
            : {}),
        };
        const call = providers
          .streamOrChatText(provider as never, "sys", "hi", { maxTokens: 7 }, mode === undefined ? undefined : { streaming: mode })
          .then(
            (r) => log.push(["done", r.text]),
            (e: Error) => log.push(["threw", e.message]),
          );
        const ticks = (async () => {
          for (let i = 0; i < 6; i++) {
            log.push(`tick ${i}`);
            await null;
          }
        })();
        await Promise.all([call, ticks]);
        add("stream", name, () => ({ supports: providers.supportsStreaming(provider as never), log }));
      }
    }
  }
}

record.write();

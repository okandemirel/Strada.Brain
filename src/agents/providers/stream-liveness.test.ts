/**
 * The chain's first-response timer is cleared only by the stream callback. An
 * adapter that called it for visible text alone let a model that was thinking,
 * or writing a large tool call, be aborted as unresponsive while it streamed.
 * Each case here runs the real adapter over a fake network, behind a real chain,
 * and lets several budgets pass after the first textless events.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClaudeProvider } from "./claude.js";
import { FallbackChainProvider } from "./fallback-chain.js";
import { GeminiProvider } from "./gemini.js";
import { OpenAIProvider } from "./openai.js";
import { ProviderHealthRegistry } from "./provider-health.js";
import type { IAIProvider, IStreamingProvider, ProviderResponse } from "./provider.interface.js";

vi.mock("../../utils/logger.js", () => {
  const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => logger, getLoggerSafe: () => logger };
});

const BUDGET_MS = 1_000;
const mockFetch = vi.fn();

/** An SSE response the test writes to; aborting the request ends it, as a socket does. */
function liveStream(): { send(frame: string): void; end(): void } {
  let controller!: ReadableStreamDefaultController<Uint8Array>;
  const body = new ReadableStream<Uint8Array>({ start: (c) => void (controller = c) });
  mockFetch.mockImplementation(async (_url: unknown, init: { signal?: AbortSignal | null }) => {
    init.signal?.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")));
    return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
  });
  // An aborted stream takes no more writes; the case then fails on its assertion.
  const unlessAborted = (write: () => void) => {
    try {
      write();
    } catch (err) {
      if (!(err instanceof TypeError)) throw err;
    }
  };
  return {
    send: (frame) => unlessAborted(() => controller.enqueue(new TextEncoder().encode(frame))),
    end: () => unlessAborted(() => controller.close()),
  };
}

const BACKUP_ANSWER: ProviderResponse = {
  text: "backup",
  toolCalls: [],
  stopReason: "end_turn",
  usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
};

/** The adapter under test ahead of a backup, so an abort is visible as a failover. */
function chainOf(primary: IAIProvider) {
  const backupChat = vi.fn(async () => BACKUP_ANSWER);
  const onModelUnresponsive = vi.fn();
  const backup = { name: "backup", capabilities: primary.capabilities, chat: backupChat } as IAIProvider;
  const chain = new FallbackChainProvider([primary, backup], {
    attemptTimeoutMs: BUDGET_MS,
    attemptMeta: [{ provider: primary.name, model: "m" }, { provider: "backup", model: "m" }],
    onModelUnresponsive,
  });
  return { chain: chain as IStreamingProvider, backupChat, onModelUnresponsive };
}

function ask(chain: IStreamingProvider): { chunks: string[]; answer: Promise<ProviderResponse> } {
  const chunks: string[] = [];
  const answer = chain.chatStream("sys", [{ role: "user", content: "hi" }], [], (c) => chunks.push(c));
  answer.catch(() => undefined);
  return { chunks, answer };
}

/** Lets the pending reads run, then moves the clock. */
const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  vi.useFakeTimers();
  mockFetch.mockReset();
  vi.stubGlobal("fetch", mockFetch);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  ProviderHealthRegistry.resetInstance();
});

const claudeEvent = (e: { type: string } & Record<string, unknown>) => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`;
const CLAUDE_START = claudeEvent({
  type: "message_start",
  message: {
    id: "msg_1", type: "message", role: "assistant", model: "claude-sonnet-5",
    content: [], stop_reason: null, usage: { input_tokens: 1, output_tokens: 1 },
  },
});
const claudeStop = (stopReason: string) =>
  claudeEvent({ type: "content_block_stop", index: 0 })
  + claudeEvent({ type: "message_delta", delta: { stop_reason: stopReason }, usage: { output_tokens: 9 } })
  + claudeEvent({ type: "message_stop" });
const delta = (d: Record<string, unknown>) => claudeEvent({ type: "content_block_delta", index: 0, delta: d });
const blockStart = (block: Record<string, unknown>) =>
  claudeEvent({ type: "content_block_start", index: 0, content_block: block });
const TOOL_BLOCK = { type: "tool_use", id: "toolu_1", name: "file_write", input: {} };

describe("Claude streams without visible text are alive", () => {
  it("a tool call whose arguments take longer than the budget is not aborted", async () => {
    const stream = liveStream();
    const { chain, backupChat, onModelUnresponsive } = chainOf(new ClaudeProvider("sk-ant-test"));
    const { chunks, answer } = ask(chain);
    await pass(0);

    stream.send(CLAUDE_START + blockStart(TOOL_BLOCK) + delta({ type: "input_json_delta", partial_json: '{"path":' }));
    await pass(BUDGET_MS * 5);
    stream.send(delta({ type: "input_json_delta", partial_json: '"a.txt"}' }) + claudeStop("tool_use"));
    stream.end();
    await pass(0);

    const response = await answer;
    expect(response.toolCalls).toEqual([{ id: "toolu_1", name: "file_write", input: { path: "a.txt" } }]);
    expect(backupChat).not.toHaveBeenCalled();
    expect(onModelUnresponsive).not.toHaveBeenCalled();
    // Heartbeats only: nothing that could be mistaken for part of the answer.
    expect(chunks.join("")).toBe("");
  });

  it("thinking whose text is withheld is not aborted", async () => {
    const stream = liveStream();
    const { chain, backupChat } = chainOf(new ClaudeProvider("sk-ant-test"));
    const { answer } = ask(chain);
    await pass(0);

    // With the thinking display omitted, the block opens and then says nothing until it signs.
    stream.send(CLAUDE_START + blockStart({ type: "thinking", thinking: "", signature: "" }));
    await pass(BUDGET_MS * 5);
    stream.send(
      delta({ type: "signature_delta", signature: "sig" })
        + claudeEvent({ type: "content_block_stop", index: 0 })
        + claudeEvent({ type: "content_block_start", index: 1, content_block: { type: "text", text: "" } })
        + claudeEvent({ type: "content_block_delta", index: 1, delta: { type: "text_delta", text: "done" } })
        + claudeStop("end_turn"),
    );
    stream.end();
    await pass(0);

    await expect(answer).resolves.toMatchObject({ text: "done" });
    expect(backupChat).not.toHaveBeenCalled();
  });

  it("a stream that never sends an event is still aborted", async () => {
    liveStream();
    const { chain, backupChat, onModelUnresponsive } = chainOf(new ClaudeProvider("sk-ant-test"));
    const { answer } = ask(chain);

    await pass(BUDGET_MS * 2);

    await expect(answer).resolves.toMatchObject({ text: "backup" });
    expect(backupChat).toHaveBeenCalledTimes(1);
    expect(onModelUnresponsive).toHaveBeenCalledTimes(1);
  });

  it("a stream that opens and then only pings is still aborted", async () => {
    const stream = liveStream();
    const { chain, backupChat, onModelUnresponsive } = chainOf(new ClaudeProvider("sk-ant-test"));
    const { answer } = ask(chain);
    await pass(0);

    // The opening event carries no model output: the server accepted the request.
    stream.send(CLAUDE_START);
    for (let i = 0; i < 4; i++) {
      await pass(BUDGET_MS / 2);
      stream.send(claudeEvent({ type: "ping" }));
    }
    await pass(0);

    expect(backupChat).toHaveBeenCalledTimes(1);
    expect(onModelUnresponsive).toHaveBeenCalledTimes(1);
    await expect(answer).resolves.toMatchObject({ text: "backup" });
  });
});

const completionChunk = (delta: Record<string, unknown>, finishReason: string | null = null) =>
  `data: ${JSON.stringify({ choices: [{ delta, finish_reason: finishReason }] })}\n\n`;
const toolDelta = (args: string, head: Record<string, unknown> = {}) =>
  completionChunk({ tool_calls: [{ index: 0, ...head, function: { ...(head["id"] ? { name: "file_write" } : {}), arguments: args } }] });

describe.each([
  ["chat-completions", () => new OpenAIProvider("sk-test")],
  ["Gemini", () => new GeminiProvider("k")],
])("%s streams without visible text are alive", (_label, make) => {
  it("a tool call whose arguments take longer than the budget is not aborted", async () => {
    const stream = liveStream();
    const { chain, backupChat, onModelUnresponsive } = chainOf(make());
    const { chunks, answer } = ask(chain);
    await pass(0);

    stream.send(toolDelta('{"path":', { id: "call_1", type: "function" }));
    await pass(BUDGET_MS * 5);
    stream.send(toolDelta('"a.txt"}') + completionChunk({}, "tool_calls") + "data: [DONE]\n\n");
    stream.end();
    await pass(0);

    const response = await answer;
    expect(response.toolCalls).toMatchObject([{ id: "call_1", name: "file_write", input: { path: "a.txt" } }]);
    expect(backupChat).not.toHaveBeenCalled();
    expect(onModelUnresponsive).not.toHaveBeenCalled();
    expect(chunks.join("")).toBe("");
  });

  it("an opening chunk with an empty tool-call list is not proof of life", async () => {
    const stream = liveStream();
    const { chain, backupChat } = chainOf(make());
    const { answer } = ask(chain);
    await pass(0);

    stream.send(completionChunk({ role: "assistant", content: "", tool_calls: [] }));
    await pass(BUDGET_MS * 2);

    expect(backupChat).toHaveBeenCalledTimes(1);
    await expect(answer).resolves.toMatchObject({ text: "backup" });
  });
});

/**
 * The Claude output cap follows the configured model's catalogue entry. It was a
 * flat 8192 for every model, and `max_tokens` covers thinking and answer
 * together, so a turn that thought and then wrote a large file was cut off.
 * The fetch here is the real SDK transport with a fake network underneath: the
 * SDK refuses, before sending, a non-streaming request whose cap is large.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClaudeProvider } from "./claude.js";

vi.mock("../../utils/logger.js", () => {
  const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => logger, getLoggerSafe: () => logger };
});

const mockFetch = vi.fn();

const MESSAGE = {
  id: "msg_1",
  type: "message",
  role: "assistant",
  model: "claude-sonnet-5",
  content: [{ type: "text", text: "ok" }],
  stop_reason: "end_turn",
  usage: { input_tokens: 1, output_tokens: 1 },
};

function answer(_url: unknown, init: { body: string }): Response {
  if (!(JSON.parse(init.body) as { stream?: boolean }).stream) {
    return new Response(JSON.stringify(MESSAGE), { status: 200, headers: { "content-type": "application/json" } });
  }
  const events: Array<Record<string, unknown>> = [
    { type: "message_start", message: { ...MESSAGE, content: [], stop_reason: null } },
    { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } },
    { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "ok" } },
    { type: "content_block_stop", index: 0 },
    { type: "message_delta", delta: { stop_reason: "end_turn" }, usage: { output_tokens: 1 } },
    { type: "message_stop" },
  ];
  const body = events.map((e) => `event: ${String(e["type"])}\ndata: ${JSON.stringify(e)}\n\n`).join("");
  return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
}

const sentCap = (): number => (JSON.parse(mockFetch.mock.calls[0]![1].body) as { max_tokens: number }).max_tokens;
const messages = [{ role: "user" as const, content: "hi" }];
const provider = (model?: string): ClaudeProvider => new ClaudeProvider("sk-ant-test", model);

beforeEach(() => {
  mockFetch.mockReset().mockImplementation(async (url: unknown, init: { body: string }) => answer(url, init));
  vi.stubGlobal("fetch", mockFetch);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Claude output cap", () => {
  it.each([
    [undefined, 128_000],
    ["claude-opus-5", 128_000],
    ["claude-haiku-4-5", 64_000],
    ["claude-haiku-4-5-20251001", 64_000],
    // Not in the catalogue: the cap every Claude model this code has called accepts.
    ["claude-unlisted-9", 8_192],
  ])("model %s streams with max_tokens %i", async (model, cap) => {
    expect(provider(model).capabilities.maxTokens).toBe(cap);
    await provider(model).chatStream("sys", messages, [], () => {});
    expect(sentCap()).toBe(cap);
  });

  it.each([
    [undefined, 21_333],
    ["claude-haiku-4-5", 21_333],
    ["claude-unlisted-9", 8_192],
  ])("model %s answers without streaming, asking for %i", async (model, cap) => {
    const response = await provider(model).chat("sys", messages, []);
    expect(response.text).toBe("ok");
    expect(sentCap()).toBe(cap);
  });

  it("a caller's smaller cap is still honoured, streaming or not", async () => {
    await provider().chat("sys", messages, [], { maxTokens: 500 });
    expect(sentCap()).toBe(500);
    mockFetch.mockClear();
    await provider().chatStream("sys", messages, [], () => {}, { maxTokens: 500 });
    expect(sentCap()).toBe(500);
  });
});

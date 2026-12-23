import { vi, beforeEach, afterEach } from "vitest";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { OpenAIProvider } from "./openai.js";

vi.mock("../../utils/logger.js", () => ({
  getLogger: () => ({
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  }),
  getLoggerSafe: () => ({
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  }),
}));

const mockFetch = vi.fn();
vi.stubGlobal("fetch", mockFetch);

beforeEach(() => {
  vi.clearAllMocks();
});

describe("OpenAIProvider", () => {
  function createJwt(expSecondsFromNow: number): string {
    const header = Buffer.from(JSON.stringify({ alg: "none", typ: "JWT" })).toString("base64url");
    const payload = Buffer.from(JSON.stringify({
      exp: Math.floor(Date.now() / 1000) + expSecondsFromNow,
    })).toString("base64url");
    return `${header}.${payload}.sig`;
  }

  it("parses a simple text response correctly", async () => {
    mockFetch.mockResolvedValue({
      ok: true,
      json: async () => ({
        choices: [
          {
            message: { content: "Hi", tool_calls: [] },
            finish_reason: "stop",
          },
        ],
        usage: { prompt_tokens: 10, completion_tokens: 20 },
      }),
      text: async () => "",
    });

    const provider = new OpenAIProvider("sk-test");
    const result = await provider.chat("system", [{ role: "user", content: "Hello" }], []);

    expect(result.text).toBe("Hi");
    expect(result.toolCalls).toEqual([]);
    expect(result.stopReason).toBe("end_turn");
    expect(result.usage).toEqual({ inputTokens: 10, outputTokens: 20, totalTokens: 30 });
  });

  it("parses tool call response with JSON arguments", async () => {
    mockFetch.mockResolvedValue({
      ok: true,
      json: async () => ({
        choices: [
          {
            message: {
              content: null,
              tool_calls: [
                {
                  id: "call_abc",
                  type: "function",
                  function: {
                    name: "file_read",
                    arguments: '{"path":"Assets/test.cs"}',
                  },
                },
              ],
            },
            finish_reason: "tool_calls",
          },
        ],
        usage: { prompt_tokens: 50, completion_tokens: 30 },
      }),
      text: async () => "",
    });

    const provider = new OpenAIProvider("sk-test");
    const result = await provider.chat(
      "system",
      [{ role: "user", content: "Read file" }],
      [{ name: "file_read", description: "Read a file", input_schema: { type: "object" } }],
    );

    expect(result.toolCalls).toHaveLength(1);
    expect(result.toolCalls[0]).toEqual({
      id: "call_abc",
      name: "file_read",
      input: { path: "Assets/test.cs" },
    });
    expect(result.stopReason).toBe("tool_use");
  });

  it("falls back to _rawArguments when JSON arguments are malformed", async () => {
    mockFetch.mockResolvedValue({
      ok: true,
      json: async () => ({
        choices: [
          {
            message: {
              content: null,
              tool_calls: [
                {
                  id: "call_bad",
                  type: "function",
                  function: {
                    name: "file_read",
                    arguments: "not valid json {{{",
                  },
                },
              ],
            },
            finish_reason: "tool_calls",
          },
        ],
        usage: { prompt_tokens: 50, completion_tokens: 30 },
      }),
      text: async () => "",
    });

    const provider = new OpenAIProvider("sk-test");
    const result = await provider.chat(
      "system",
      [{ role: "user", content: "Read file" }],
      [{ name: "file_read", description: "Read a file", input_schema: { type: "object" } }],
    );

    expect(result.toolCalls).toHaveLength(1);
    expect(result.toolCalls[0]!.input).toEqual({
      _rawArguments: "not valid json {{{",
    });
  });

  it("throws an error with the status code on non-retryable API failure", async () => {
    mockFetch.mockResolvedValue({
      ok: false,
      status: 400,
      text: async () => "Bad Request",
      headers: new Headers(),
    });

    const provider = new OpenAIProvider("sk-test");
    await expect(provider.chat("system", [{ role: "user", content: "Hi" }], [])).rejects.toThrow(
      "OpenAI API error 400",
    );
  });

  it("retries on 429 and eventually throws after max retries", async () => {
    mockFetch.mockResolvedValue({
      ok: false,
      status: 429,
      text: async () => "Rate limit exceeded",
      headers: new Headers({ "retry-after": "0" }),
    });

    const provider = new OpenAIProvider("sk-test");
    // Honest classification: an exhausted 429 is reported as rate-limited, not a
    // generic API error (so upstream can distinguish throttling from a hard failure).
    await expect(provider.chat("system", [{ role: "user", content: "Hi" }], [])).rejects.toThrow(
      "OpenAI rate-limited (HTTP 429)",
    );
    // Initial attempt + 3 retries = 4 calls
    expect(mockFetch).toHaveBeenCalledTimes(4);
  });

  it("maps stop reasons: tool_calls->tool_use, length->max_tokens, stop->end_turn", async () => {
    const cases = [
      { finishReason: "tool_calls", expected: "tool_use" },
      { finishReason: "length", expected: "max_tokens" },
      { finishReason: "stop", expected: "end_turn" },
    ];

    for (const { finishReason, expected } of cases) {
      mockFetch.mockResolvedValue({
        ok: true,
        json: async () => ({
          choices: [
            {
              message: { content: "test", tool_calls: [] },
              finish_reason: finishReason,
            },
          ],
          usage: { prompt_tokens: 10, completion_tokens: 10 },
        }),
        text: async () => "",
      });

      const provider = new OpenAIProvider("sk-test");
      const result = await provider.chat("system", [{ role: "user", content: "x" }], []);

      expect(result.stopReason).toBe(expected);
    }
  });

  it("a per-call maxTokens caps the request below the provider's configured maximum (never above it)", async () => {
    mockFetch.mockResolvedValue({
      ok: true,
      json: async () => ({
        choices: [{ message: { content: "Hi", tool_calls: [] }, finish_reason: "stop" }],
        usage: { prompt_tokens: 10, completion_tokens: 20 },
      }),
      text: async () => "",
    });
    const provider = new OpenAIProvider("sk-test");
    const configured = provider.capabilities.maxTokens;
    // The official endpoint takes the cap as max_completion_tokens (PRV-6).
    await provider.chat("system", [{ role: "user", content: "Hello" }], [], { maxTokens: Math.floor(configured / 2) });
    expect(JSON.parse(mockFetch.mock.calls[0]![1].body).max_completion_tokens).toBe(Math.floor(configured / 2));
    await provider.chat("system", [{ role: "user", content: "Hello" }], [], { maxTokens: configured * 10 });
    expect(JSON.parse(mockFetch.mock.calls[1]![1].body).max_completion_tokens).toBe(configured);
    await provider.chat("system", [{ role: "user", content: "Hello" }], []);
    expect(JSON.parse(mockFetch.mock.calls[2]![1].body).max_completion_tokens).toBe(configured);
  });

  // PRV-6: OpenAI rejects `max_tokens` on reasoning models (o-series, GPT-5.x,
  // the default here) and accepts max_completion_tokens for every model.
  describe("output-token cap parameter name", () => {
    const okResponse = {
      ok: true,
      json: async () => ({
        choices: [{ message: { content: "Hi", tool_calls: [] }, finish_reason: "stop" }],
        usage: { prompt_tokens: 1, completion_tokens: 1 },
      }),
      text: async () => "",
      headers: new Headers(),
    };
    const sentBody = (call: number): Record<string, unknown> =>
      JSON.parse(mockFetch.mock.calls[call]![1].body) as Record<string, unknown>;

    it("sends max_completion_tokens, never max_tokens, to the official endpoint's default GPT-5 model", async () => {
      mockFetch.mockResolvedValue(okResponse);
      const provider = new OpenAIProvider("sk-test");
      await provider.chat("system", [{ role: "user", content: "Hi" }], []);
      await provider.chatStream("system", [{ role: "user", content: "Hi" }], [], () => {}).catch(() => undefined);
      for (const call of [0, 1]) {
        expect(sentBody(call)).toHaveProperty("max_completion_tokens", provider.capabilities.maxTokens);
        expect(sentBody(call)).not.toHaveProperty("max_tokens");
      }
    });

    it("gives a reasoning model on the official endpoint room to reason, and nothing else more than before (PRV-6)", async () => {
      mockFetch.mockResolvedValue(okResponse);
      // GPT-5.x spends reasoning tokens out of this cap before answering.
      const reasoning = new OpenAIProvider("sk-test", "gpt-5.2");
      expect(reasoning.capabilities.maxTokens).toBe(32_768);
      await reasoning.chat("system", [{ role: "user", content: "Hi" }], []);
      expect(sentBody(0)).toHaveProperty("max_completion_tokens", 32_768);
      expect(new OpenAIProvider("sk-test", "o4-mini").capabilities.maxTokens).toBe(32_768);

      // gpt-4o rejects a cap above 16,384; compatible endpoints may reject any larger cap.
      expect(new OpenAIProvider("sk-test", "gpt-4o").capabilities.maxTokens).toBe(4096);
      expect(new OpenAIProvider("sk-test", "gpt-5.2", "https://compat.example.test/v1").capabilities.maxTokens).toBe(4096);
      // The subscription path sends no cap at all.
      expect(new OpenAIProvider({ mode: "chatgpt-subscription", accessToken: "t", accountId: "a" }, "gpt-5.2")
        .capabilities.maxTokens).toBe(4096);
    });

    it("keeps max_tokens for an OpenAI-compatible endpoint", async () => {
      mockFetch.mockResolvedValue(okResponse);
      const provider = new OpenAIProvider("sk-test", "some-model", "https://compat.example.test/v1");
      await provider.chat("system", [{ role: "user", content: "Hi" }], []);
      expect(sentBody(0)).toHaveProperty("max_tokens");
      expect(sentBody(0)).not.toHaveProperty("max_completion_tokens");
    });

    it("switches once when a compatible endpoint names max_completion_tokens as the replacement", async () => {
      mockFetch
        .mockResolvedValueOnce({
          ok: false,
          status: 400,
          text: async () => JSON.stringify({ error: {
            message: "Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.",
            type: "invalid_request_error", param: "max_tokens", code: "unsupported_parameter",
          } }),
          headers: new Headers(),
        })
        .mockResolvedValue(okResponse);
      const provider = new OpenAIProvider("sk-test", "o4-mini", "https://my-resource.openai.azure.example/openai/v1");

      await expect(provider.chat("system", [{ role: "user", content: "Hi" }], [])).resolves.toMatchObject({ text: "Hi" });
      expect(sentBody(0)).toHaveProperty("max_tokens");
      expect(sentBody(1)).toHaveProperty("max_completion_tokens");
      expect(sentBody(1)).not.toHaveProperty("max_tokens");
      // Remembered: the next call goes straight to the accepted name.
      await provider.chat("system", [{ role: "user", content: "Hi" }], []);
      expect(mockFetch).toHaveBeenCalledTimes(3);
      expect(sentBody(2)).toHaveProperty("max_completion_tokens");
    });
  });

  it("does not include tools in the request body when tools array is empty", async () => {
    mockFetch.mockResolvedValue({
      ok: true,
      json: async () => ({
        choices: [
          {
            message: { content: "Hi", tool_calls: [] },
            finish_reason: "stop",
          },
        ],
        usage: { prompt_tokens: 10, completion_tokens: 20 },
      }),
      text: async () => "",
    });

    const provider = new OpenAIProvider("sk-test");
    await provider.chat("system", [{ role: "user", content: "Hello" }], []);

    const body = JSON.parse(mockFetch.mock.calls[0]![1].body);
    expect(body.tools).toBeUndefined();
  });

  it("supports ChatGPT/Codex subscription auth for streaming responses", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            'event: response.output_text.delta',
            'data: {"delta":"pong"}',
            "",
            'event: response.completed',
            'data: {"response":{"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4},"output":[{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"pong"}]}]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });

    mockFetch.mockResolvedValue({
      ok: true,
      body: stream,
      text: async () => "",
      headers: new Headers(),
    });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });

    const result = await provider.chat("system", [{ role: "user", content: "ping" }], []);

    expect(mockFetch).toHaveBeenCalledWith(
      "https://chatgpt.com/backend-api/codex/responses",
      expect.objectContaining({
        method: "POST",
        headers: expect.objectContaining({
          Authorization: "Bearer access-token",
          "ChatGPT-Account-Id": "account-id",
        }),
      }),
    );
    const body = JSON.parse(mockFetch.mock.calls[0]![1].body);
    expect(body.input).toEqual([
      {
        role: "user",
        content: [{ type: "input_text", text: "ping" }],
      },
    ]);
    expect(result.text).toBe("pong");
    expect(result.toolCalls).toEqual([]);
    expect(result.stopReason).toBe("end_turn");
    expect(result.usage).toEqual({ inputTokens: 3, outputTokens: 1, totalTokens: 4 });
  });

  // Regression: the Codex/ChatGPT subscription backend emits `keepalive` heartbeat
  // frames (~every 30s) during long silent reasoning phases (gpt-5.x models think
  // for tens of seconds to minutes producing no output_text). These prove the
  // connection is alive and must be surfaced as stream progress (an empty onChunk)
  // so the orchestrator's stall-timeout watchdog does not abort a model that is
  // still reasoning. Without this the whole provider chain fails ("This operation
  // was aborted"). Mirrors the reasoning_content progress signal in the
  // OpenAI-compatible streaming path.
  it("treats subscription keepalive heartbeats as stream progress", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            "event: keepalive",
            'data: {"type":"keepalive","sequence_number":3}',
            "",
            "event: response.output_text.delta",
            'data: {"delta":"hi"}',
            "",
            "event: response.completed",
            'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"hi"}]}]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });
    mockFetch.mockResolvedValue({ ok: true, body: stream, text: async () => "", headers: new Headers() });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });

    const chunks: string[] = [];
    const result = await provider.chatStream(
      "system",
      [{ role: "user", content: "ping" }],
      [],
      (c) => chunks.push(c),
    );

    // The keepalive must produce a progress signal (an empty-string chunk) so the
    // stall watchdog's markProgress fires; visible text must still stream too.
    expect(chunks).toContain("");
    expect(chunks).toContain("hi");
    expect(result.text).toBe("hi");
  });

  // Request a reasoning summary so gpt-5.x models stream their thinking — a dense
  // liveness heartbeat on top of keepalive. The summary deltas must surface as
  // empty progress chunks, NOT as visible answer text.
  it("requests reasoning summaries and treats summary deltas as progress (not answer text)", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            "event: response.reasoning_summary_text.delta",
            'data: {"delta":"thinking about it"}',
            "",
            "event: response.output_text.delta",
            'data: {"delta":"answer"}',
            "",
            "event: response.completed",
            'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });
    mockFetch.mockResolvedValue({ ok: true, body: stream, text: async () => "", headers: new Headers() });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });
    const chunks: string[] = [];
    const result = await provider.chatStream("system", [{ role: "user", content: "ping" }], [], (c) => chunks.push(c));

    const body = JSON.parse(mockFetch.mock.calls[0]![1].body);
    expect(body.reasoning).toEqual({ summary: "auto" });
    expect(body.reasoning.effort).toBeUndefined(); // default reasoning depth preserved
    expect(chunks).toContain(""); // reasoning summary surfaced as progress heartbeat
    expect(result.text).toBe("answer"); // reasoning text NOT leaked into the answer
  });

  // A tool-call-only turn (no output_text) must still emit progress so the stall
  // watchdog sees the model is alive while tool-call arguments stream.
  it("treats subscription function-call argument streaming as stream progress", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            'event: response.output_item.added',
            'data: {"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"do_thing","arguments":""}}',
            "",
            "event: response.function_call_arguments.delta",
            'data: {"item_id":"fc_1","delta":"{\\"x\\":1}"}',
            "",
            'event: response.output_item.done',
            'data: {"item":{"id":"fc_1","type":"function_call","call_id":"call_1","name":"do_thing","arguments":"{\\"x\\":1}"}}',
            "",
            "event: response.completed",
            'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });
    mockFetch.mockResolvedValue({ ok: true, body: stream, text: async () => "", headers: new Headers() });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });
    const chunks: string[] = [];
    const result = await provider.chatStream("system", [{ role: "user", content: "ping" }], [], (c) => chunks.push(c));

    expect(chunks).toContain(""); // function-call activity surfaced as progress
    expect(result.toolCalls).toHaveLength(1);
    expect(result.toolCalls[0]!.name).toBe("do_thing");
    expect(result.toolCalls[0]!.input).toEqual({ x: 1 });
  });

  // Regression (M2): the subscription /responses path must forward the caller's
  // AbortSignal so user/task cancel and the orchestrator stall-timeout can stop
  // the in-flight request instead of leaking the socket.
  it("forwards the AbortSignal to the subscription /responses fetch", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            'event: response.completed',
            'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });
    mockFetch.mockResolvedValue({ ok: true, body: stream, text: async () => "", headers: new Headers() });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });
    const ac = new AbortController();

    await provider.chatStream("system", [{ role: "user", content: "ping" }], [], () => {}, { signal: ac.signal });

    expect(mockFetch).toHaveBeenCalledWith(
      "https://chatgpt.com/backend-api/codex/responses",
      expect.objectContaining({ signal: ac.signal }),
    );
  });

  it("rejects the subscription stream when the AbortSignal is already aborted", async () => {
    const stream = new ReadableStream<Uint8Array>({ start(controller) { controller.close(); } });
    mockFetch.mockResolvedValue({ ok: true, body: stream, text: async () => "", headers: new Headers() });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });
    const ac = new AbortController();
    ac.abort();

    await expect(
      provider.chatStream("system", [{ role: "user", content: "ping" }], [], () => {}, { signal: ac.signal }),
    ).rejects.toThrow(/aborted/i);
  });

  it("uses output_text for assistant replay on the subscription responses endpoint", async () => {
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(
          [
            'event: response.completed',
            'data: {"response":{"usage":{"input_tokens":3,"output_tokens":1,"total_tokens":4},"output":[{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}]}}',
            "",
          ].join("\n"),
        ));
        controller.close();
      },
    });

    mockFetch.mockResolvedValue({
      ok: true,
      body: stream,
      text: async () => "",
      headers: new Headers(),
    });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });

    await provider.chat(
      "system",
      [
        { role: "user", content: "start" },
        // The output answers the call before it: the Responses API rejects an
        // output with no call, and the PRV-8 repair folds such an orphan into text.
        { role: "assistant", content: "previous answer", tool_calls: [{ id: "call_1", name: "probe", input: {} }] },
        {
          role: "user",
          content: [{
            type: "tool_result",
            tool_use_id: "call_1",
            content: { ok: true },
          }],
        },
      ],
      [],
    );

    const body = JSON.parse(mockFetch.mock.calls[0]![1].body);
    expect(body.input).toEqual([
      {
        role: "user",
        content: [{ type: "input_text", text: "start" }],
      },
      {
        role: "assistant",
        content: [{ type: "output_text", text: "previous answer" }],
      },
      {
        type: "function_call",
        call_id: "call_1",
        name: "probe",
        arguments: "{}",
      },
      {
        type: "function_call_output",
        call_id: "call_1",
        output: '{"ok":true}',
      },
    ]);
  });

  it("performs a real subscription health probe against the responses endpoint", async () => {
    const cancel = vi.fn(async () => undefined);
    mockFetch.mockResolvedValue({
      ok: true,
      body: { cancel },
      headers: new Headers(),
    });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "access-token",
      accountId: "account-id",
    });

    await expect(provider.healthCheck()).resolves.toBe(true);
    expect(mockFetch).toHaveBeenCalledWith(
      "https://chatgpt.com/backend-api/codex/responses",
      expect.objectContaining({
        method: "POST",
        headers: expect.objectContaining({
          Authorization: "Bearer access-token",
          "ChatGPT-Account-Id": "account-id",
        }),
        signal: expect.any(AbortSignal),
      }),
    );

    const body = JSON.parse(mockFetch.mock.calls[0]![1].body);
    expect(body).toMatchObject({
      model: "gpt-5.2",
      store: false,
      stream: true,
    });
    expect(body.max_output_tokens).toBeUndefined();
    expect(cancel).toHaveBeenCalled();
  });

  it("fails subscription health check when the responses endpoint rejects the probe", async () => {
    mockFetch.mockResolvedValue({
      ok: false,
      status: 401,
      text: async () => "Unauthorized",
      headers: new Headers(),
    });

    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: "bad-token",
      accountId: "account-id",
    });

    await expect(provider.healthCheck()).resolves.toBe(false);
  });

  it("surfaces a model-rejection reason (HTTP 400) instead of a sign-in prompt", async () => {
    mockFetch.mockResolvedValue({
      ok: false,
      status: 400,
      text: async () => JSON.stringify({
        detail: "The 'gpt-4.1-mini' model is not supported when using Codex with a ChatGPT account.",
      }),
      headers: new Headers(),
    });

    const provider = new OpenAIProvider(
      { mode: "chatgpt-subscription", accessToken: "valid-non-jwt-token", accountId: "account-id" },
      "gpt-4.1-mini",
    );

    await expect(provider.healthCheck()).resolves.toBe(false);
    const detail = provider.getLastHealthDetail();
    expect(detail).toContain("gpt-4.1-mini");
    expect(detail).toMatch(/not supported|not accepted/i);
    expect(detail).not.toMatch(/sign in again/i);
  });

  it("fails subscription health check locally when the token is already expired", async () => {
    const provider = new OpenAIProvider({
      mode: "chatgpt-subscription",
      accessToken: createJwt(-300),
      accountId: "account-id",
    });

    await expect(provider.healthCheck()).resolves.toBe(false);
    expect(mockFetch).not.toHaveBeenCalled();
  });

  describe("subscription listModels() reads the Codex models cache", () => {
    let dir: string;

    beforeEach(() => {
      dir = mkdtempSync(join(tmpdir(), "codex-models-"));
    });

    function provider(authFile: string): OpenAIProvider {
      return new OpenAIProvider(
        { mode: "chatgpt-subscription", accessToken: "tok", accountId: "acct", authFile },
        "gpt-5.4",
      );
    }

    it("returns the slugs from the sibling models_cache.json (incl. this.model, deduped)", async () => {
      const authFile = join(dir, "auth.json");
      writeFileSync(
        join(dir, "models_cache.json"),
        JSON.stringify({
          fetched_at: "now",
          models: [
            { slug: "gpt-5.5", display_name: "GPT 5.5" },
            { slug: "gpt-5.4", display_name: "GPT 5.4" },
            { slug: "gpt-5.4-mini", display_name: "GPT 5.4 mini" },
            { slug: "gpt-5.3-codex-spark" },
          ],
        }),
      );

      const models = await provider(authFile).listModels();

      expect(models).toContain("gpt-5.5");
      expect(models).toContain("gpt-5.4-mini");
      expect(models).toContain("gpt-5.3-codex-spark");
      // this.model ("gpt-5.4") is present exactly once (deduped).
      expect(models.filter((m) => m === "gpt-5.4")).toHaveLength(1);
      // Did NOT hit the live /models endpoint.
      expect(mockFetch).not.toHaveBeenCalled();
    });

    it("falls back to [this.model] when the cache file is missing", async () => {
      const models = await provider(join(dir, "auth.json")).listModels();
      expect(models).toEqual(["gpt-5.4"]);
    });

    it("falls back to [this.model] when the cache file is unparseable", async () => {
      const authFile = join(dir, "auth.json");
      writeFileSync(join(dir, "models_cache.json"), "{ not json");
      const models = await provider(authFile).listModels();
      expect(models).toEqual(["gpt-5.4"]);
    });

    afterEach(() => {
      rmSync(dir, { recursive: true, force: true });
    });
  });

  // The Codex backend gates the consumer ChatGPT/Codex subscription token on the
  // client-identity headers the official codex CLI sends (chiefly `originator`,
  // a codex-shaped User-Agent, OpenAI-Beta and a session_id). Omitting them gets
  // the SAME valid token rejected with HTTP 401. These tests pin the enriched
  // header set and guard against it leaking into api-key mode. No network, no real
  // tokens — headers are captured off the mocked fetch (same approach as above).
  describe("subscription requests carry codex client-identity headers", () => {
    function okStream(): ReadableStream<Uint8Array> {
      return new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(new TextEncoder().encode(
            [
              "event: response.output_text.delta",
              'data: {"delta":"ok"}',
              "",
              "event: response.completed",
              'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}}',
              "",
            ].join("\n"),
          ));
          controller.close();
        },
      });
    }

    function headersFromLastCall(): Record<string, string> {
      return mockFetch.mock.calls.at(-1)![1].headers as Record<string, string>;
    }

    it("adds originator, codex User-Agent, OpenAI-Beta, a uuid session_id and the bearer token", async () => {
      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });

      const provider = new OpenAIProvider({
        mode: "chatgpt-subscription",
        accessToken: "access-token",
        accountId: "account-id",
      });
      await provider.chat("system", [{ role: "user", content: "ping" }], []);

      const headers = headersFromLastCall();
      expect(headers["originator"]).toBe("codex_cli_rs");
      expect(headers["User-Agent"]).toMatch(/^codex_cli_rs\/.+/);
      expect(headers["OpenAI-Beta"]).toBe("responses=experimental");
      expect(headers["session_id"]).toMatch(
        /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i,
      );
      // The only credential is attached exactly as before, plus both account-id casings.
      expect(headers["Authorization"]).toBe("Bearer access-token");
      expect(headers["ChatGPT-Account-Id"]).toBe("account-id");
      expect(headers["chatgpt-account-id"]).toBe("account-id");
    });

    it("keeps session_id stable across turns on one instance and distinct across instances", async () => {
      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });

      const provider = new OpenAIProvider({
        mode: "chatgpt-subscription",
        accessToken: "access-token",
        accountId: "account-id",
      });
      await provider.chat("system", [{ role: "user", content: "one" }], []);
      const first = headersFromLastCall()["session_id"];

      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });
      await provider.chat("system", [{ role: "user", content: "two" }], []);
      const second = headersFromLastCall()["session_id"];

      expect(second).toBe(first); // stable across this conversation's turns

      const other = new OpenAIProvider({
        mode: "chatgpt-subscription",
        accessToken: "access-token",
        accountId: "account-id",
      });
      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });
      await other.chat("system", [{ role: "user", content: "ping" }], []);
      expect(headersFromLastCall()["session_id"]).not.toBe(first); // distinct per instance
    });

    it("does NOT leak codex identity headers into api-key mode (regression guard)", async () => {
      mockFetch.mockResolvedValue({
        ok: true,
        json: async () => ({
          choices: [{ message: { content: "Hi", tool_calls: [] }, finish_reason: "stop" }],
          usage: { prompt_tokens: 1, completion_tokens: 1 },
        }),
        text: async () => "",
      });

      const provider = new OpenAIProvider("sk-test");
      await provider.chat("system", [{ role: "user", content: "Hello" }], []);

      const [url, init] = mockFetch.mock.calls.at(-1)!;
      expect(String(url)).toContain("api.openai.com");
      const headers = init.headers as Record<string, string>;
      expect(headers["Authorization"]).toBe("Bearer sk-test");
      expect(headers["originator"]).toBeUndefined();
      expect(headers["User-Agent"]).toBeUndefined();
      expect(headers["OpenAI-Beta"]).toBeUndefined();
      expect(headers["session_id"]).toBeUndefined();
      expect(headers["ChatGPT-Account-Id"]).toBeUndefined();
    });
  });

  // A consumer ChatGPT/Codex subscription only serves a fixed set of Codex models and
  // rejects anything else with HTTP 400 ("The 'X' model is not supported when using
  // Codex with a ChatGPT account."). Strada routes by per-chat/delegation preference,
  // which can construct a fresh OpenAIProvider with an arbitrary model override (e.g.
  // the global gpt-5.2 fallback) even though the subscription booted ready on a
  // different Codex model (e.g. gpt-5.4). The subscription /responses request must use
  // the user-configured Codex model (OPENAI_MODEL), NOT the churned override.
  describe("subscription pins the /responses model to the configured Codex model", () => {
    function okStream(): ReadableStream<Uint8Array> {
      return new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(new TextEncoder().encode(
            [
              "event: response.output_text.delta",
              'data: {"delta":"ok"}',
              "",
              "event: response.completed",
              'data: {"response":{"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}}',
              "",
            ].join("\n"),
          ));
          controller.close();
        },
      });
    }

    const savedModel = process.env["OPENAI_MODEL"];
    afterEach(() => {
      if (savedModel === undefined) delete process.env["OPENAI_MODEL"];
      else process.env["OPENAI_MODEL"] = savedModel;
    });

    it("sends the configured OPENAI_MODEL, ignoring a churned per-call override the subscription can't serve", async () => {
      process.env["OPENAI_MODEL"] = "gpt-5.4";
      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });

      // The constructor model is the churned override the chain handed this instance
      // (the global gpt-5.2 default), but the subscription only supports gpt-5.4.
      const provider = new OpenAIProvider(
        { mode: "chatgpt-subscription", accessToken: "access-token", accountId: "account-id" },
        "gpt-5.2",
      );
      await provider.chat("system", [{ role: "user", content: "ping" }], []);

      const body = JSON.parse(mockFetch.mock.calls.at(-1)![1].body);
      // The request carries the configured Codex model, NOT the gpt-5.2 override.
      expect(body.model).toBe("gpt-5.4");
    });

    it("sends the constructor model when the chooser picked it from the account's list", async () => {
      process.env["OPENAI_MODEL"] = "gpt-5.4";
      mockFetch.mockResolvedValue({ ok: true, body: okStream(), text: async () => "", headers: new Headers() });

      const provider = new OpenAIProvider(
        { mode: "chatgpt-subscription", accessToken: "access-token", accountId: "account-id", accountListedModel: true },
        "gpt-5.6",
      );
      await provider.chat("system", [{ role: "user", content: "ping" }], []);

      expect(JSON.parse(mockFetch.mock.calls.at(-1)![1].body).model).toBe("gpt-5.6");
    });

    it("does NOT clamp the model in api-key mode — a per-call/override model is honored (regression guard)", async () => {
      process.env["OPENAI_MODEL"] = "gpt-5.4";
      mockFetch.mockResolvedValue({
        ok: true,
        json: async () => ({
          choices: [{ message: { content: "Hi", tool_calls: [] }, finish_reason: "stop" }],
          usage: { prompt_tokens: 1, completion_tokens: 1 },
        }),
        text: async () => "",
      });

      // api-key mode: the constructor/override model must reach the request verbatim;
      // the subscription-only env pin must NOT leak into this path.
      const provider = new OpenAIProvider("sk-test", "gpt-5.2");
      await provider.chat("system", [{ role: "user", content: "Hello" }], []);

      const [url, init] = mockFetch.mock.calls.at(-1)!;
      expect(String(url)).toContain("chat/completions");
      const body = JSON.parse(init.body);
      expect(body.model).toBe("gpt-5.2");
    });

    it("surfaces a clear, actionable message on a 400 model-unsupported and does not loop", async () => {
      mockFetch.mockResolvedValue({
        ok: false,
        status: 400,
        text: async () => JSON.stringify({
          detail: "The 'gpt-5.2' model is not supported when using Codex with a ChatGPT account.",
        }),
        headers: new Headers(),
        body: { cancel: vi.fn(async () => undefined) },
      });

      const provider = new OpenAIProvider(
        { mode: "chatgpt-subscription", accessToken: "access-token", accountId: "account-id" },
        "gpt-5.2",
      );

      await expect(
        provider.chat("system", [{ role: "user", content: "ping" }], []),
      ).rejects.toThrow(/not accepted by the ChatGPT\/Codex subscription endpoint/i);

      // Exactly one /responses attempt — the safety net never loops (there is one
      // pinned model and it was already tried). A 400 is not a 401/403, so no
      // refresh-and-retry fires either.
      expect(mockFetch).toHaveBeenCalledTimes(1);

      // The message names a Codex-supported model and the API-key alternative.
      try {
        await provider.chat("system", [{ role: "user", content: "ping" }], []);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        expect(msg).toMatch(/gpt-5\.4/);
        expect(msg).toMatch(/API-key mode/i);
        expect(msg).not.toMatch(/sign in again/i);
      }
    });
  });
});

// PRV-9: failure and truncation events were ignored, so a failed or cut-off
// stream came back as a successful end_turn with whatever partial text arrived.
describe("OpenAIProvider stream failure and truncation events", () => {
  function sse(text: string): { ok: true; body: ReadableStream<Uint8Array>; text: () => Promise<string>; headers: Headers } {
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(text));
        controller.close();
      },
    });
    return { ok: true, body, text: async () => "", headers: new Headers() };
  }
  const subscription = () => new OpenAIProvider({ mode: "chatgpt-subscription", accessToken: "t", accountId: "a" });
  const ask = (p: OpenAIProvider) => p.chatStream("system", [{ role: "user", content: "ping" }], [], () => {});

  it("rejects a subscription stream that ends in response.failed", async () => {
    mockFetch.mockResolvedValue(sse([
      "event: response.output_text.delta",
      'data: {"delta":"partial"}',
      "",
      "event: response.failed",
      'data: {"response":{"status":"failed","error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}}',
      "",
    ].join("\n")));
    await expect(ask(subscription())).rejects.toThrow(/stream failed: context_length_exceeded/u);
  });

  it("rejects a subscription stream that carries a top-level error event", async () => {
    mockFetch.mockResolvedValue(sse([
      "event: error",
      'data: {"type":"error","code":"server_error","message":"The server had an error"}',
      "",
    ].join("\n")));
    await expect(ask(subscription())).rejects.toThrow(/stream failed: server_error/u);
  });

  it("reports response.incomplete at max_output_tokens as truncated, with its usage", async () => {
    mockFetch.mockResolvedValue(sse([
      "event: response.output_text.delta",
      'data: {"delta":"half an ans"}',
      "",
      "event: response.incomplete",
      'data: {"response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{"input_tokens":7,"output_tokens":9,"total_tokens":16},"output":[]}}',
      "",
    ].join("\n")));
    const result = await ask(subscription());
    expect(result.text).toBe("half an ans");
    expect(result.stopReason).toBe("max_tokens");
    expect(result.usage).toMatchObject({ inputTokens: 7, outputTokens: 9, totalTokens: 16 });
  });

  // A miss used to leave no field, so the hit-rate report could not tell a run
  // of misses from a provider that reports nothing (2026-11-06).
  it("keeps a cached share the subscription stream reports as 0; no field, no share", async () => {
    const completed = (usage: string) => sse([
      "event: response.completed",
      `data: {"response":{"usage":${usage},"output":[{"id":"m","type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}}`,
      "",
    ].join("\n"));
    mockFetch.mockResolvedValueOnce(completed('{"input_tokens":7,"output_tokens":1,"total_tokens":8,"input_tokens_details":{"cached_tokens":0}}'));
    expect((await ask(subscription())).usage).toEqual({ inputTokens: 7, outputTokens: 1, totalTokens: 8, cacheReadInputTokens: 0 });
    mockFetch.mockResolvedValueOnce(completed('{"input_tokens":7,"output_tokens":1,"total_tokens":8}'));
    expect((await ask(subscription())).usage).toEqual({ inputTokens: 7, outputTokens: 1, totalTokens: 8 });
  });

  it("rejects a chat-completions stream chunk that carries an upstream error", async () => {
    mockFetch.mockResolvedValue(sse([
      'data: {"choices":[{"delta":{"content":"partial"}}]}',
      'data: {"error":{"code":502,"message":"Upstream provider disconnected"},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}',
      "data: [DONE]",
      "",
    ].join("\n")));
    await expect(ask(new OpenAIProvider("sk-test"))).rejects.toThrow(/stream failed: 502 Upstream provider disconnected/u);
  });
});

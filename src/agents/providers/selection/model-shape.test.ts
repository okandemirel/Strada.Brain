/**
 * The facts of a model narrow the request a provider sends for it (design
 * section 3). Providers are built BEFORE the service loads its feeds, the order
 * boot runs in, and the assertions read the request bodies a fake network got.
 */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelIntelligenceService } from "../model-intelligence.js";
import { buildProviderChain, createProvider } from "../provider-registry.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { shapeCapabilities } from "./model-shape.js";

vi.mock("../../../utils/logger.js", () => {
  const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => logger, getLoggerSafe: () => logger };
});

const MODELS_DEV = {
  anthropic: {
    models: {
      "seed-claude-next": { id: "seed-claude-next", limit: { context: 200_000, output: 64_000 } },
      "claude-haiku-4-5": { id: "claude-haiku-4-5", limit: { context: 200_000, output: 999_000 } },
      "claude-opus-5": { id: "claude-opus-5", limit: { context: 1_000_000, output: 32_000 } },
    },
  },
  opencode: {
    models: {
      "seed-mini": {
        id: "seed-mini",
        limit: { context: 64_000, output: 4_000 },
        modalities: { input: ["text"] },
        reasoning: true,
        reasoning_options: [{ type: "effort", values: ["high"] }],
        structured_output: true,
      },
      "seed-toggle": { id: "seed-toggle", reasoning: true, reasoning_options: [{ type: "toggle" }] },
      "seed-huge": {
        id: "seed-huge",
        limit: { context: 2_000_000, output: 500_000 },
        modalities: { input: ["text", "image"] },
        reasoning: true,
        structured_output: true,
      },
    },
  },
};

const OPENAI_REPLY = {
  choices: [{ message: { role: "assistant", content: "ok" }, finish_reason: "stop" }],
  usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
};
const CLAUDE_REPLY = {
  id: "msg_1", type: "message", role: "assistant", model: "seed-claude-next",
  content: [{ type: "text", text: "ok" }], stop_reason: "end_turn", usage: { input_tokens: 1, output_tokens: 1 },
};
const SCHEMA = { name: "answer", schema: { type: "object", properties: {}, required: [], additionalProperties: false } };
const MESSAGES = [{ role: "user" as const, content: "Name a flowering month." }];

const json = (body: unknown): Response =>
  new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });

let dir: string;
let sent: Array<Record<string, unknown>>;
let service: ModelIntelligenceService;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "strada-shape-"));
  sent = [];
  vi.stubGlobal("fetch", vi.fn(async (url: unknown, init?: { body?: string }) => {
    const address = String(url instanceof Request ? url.url : url);
    if (address.includes("models.dev")) return json(MODELS_DEV);
    if (address.includes("litellm")) throw new Error("offline");
    sent.push(JSON.parse(init!.body!) as Record<string, unknown>);
    return json(address.includes("anthropic") ? CLAUDE_REPLY : OPENAI_REPLY);
  }));
  service = new ModelIntelligenceService({ providerSourcesPath: join(dir, "no-sources.json") });
});

afterEach(() => {
  service.shutdown();
  vi.unstubAllGlobals();
  rmSync(dir, { recursive: true, force: true });
});

const boot = (): Promise<void> => service.initialize(join(dir, "models.db"));
const opencode = (model: string) => createProvider({ name: "opencode", apiKey: fakeKey("sk-", "model-shape"), model });

describe("a provider's request shape follows the model's facts", () => {
  it("narrows what an OpenCode seat sends, and never adds a field from a feed row", async () => {
    const provider = opencode("opencode/seed-mini");
    const before = provider.capabilities;
    expect(before).toMatchObject({ vision: true, reasoningEffort: "low" });

    await boot();
    await provider.chat("sys", MESSAGES, [], { responseSchema: SCHEMA });

    expect(provider.capabilities).toMatchObject({ maxTokens: 4_000, contextWindow: 64_000, vision: false });
    expect(sent[0]).toMatchObject({ model: "seed-mini", max_tokens: 4_000 });
    expect(Object.keys(sent[0]!)).not.toContain("response_format");
    expect(Object.keys(sent[0]!)).not.toContain("reasoning_effort");
  });

  it("raises none of an OpenCode seat's measured limits, and leaves an unlisted model alone", async () => {
    const huge = opencode("seed-huge");
    const unlisted = opencode("seed-nowhere");
    const declared = { ...unlisted.capabilities };

    await boot();

    expect(huge.capabilities).toEqual(declared);
    expect(unlisted.capabilities).toEqual(declared);
  });

  it("gives a Claude model the catalogue does not list its stated output cap", async () => {
    const provider = createProvider({ name: "claude", apiKey: fakeKey("sk-ant-", "model-shape"), model: "seed-claude-next" });
    expect(provider.capabilities.maxTokens).toBe(8_192);

    await boot();
    await provider.chat("sys", MESSAGES, []);

    expect(provider.capabilities).toMatchObject({ maxTokens: 64_000, contextWindow: 200_000 });
    expect(sent[0]).toMatchObject({ model: "seed-claude-next" });
    // The SDK's non-streaming ceiling is below the model's 64,000.
    expect(sent[0]!["max_tokens"]).toBeGreaterThan(8_192);
  });

  it("keeps the effort a seat sends when the listing names no effort values", async () => {
    const provider = opencode("seed-toggle");

    await boot();

    expect(provider.capabilities.reasoningEffort).toBe("low");
  });

  it("only lowers the cap of a Claude model the catalogue lists", async () => {
    const claude = (model: string) => createProvider({ name: "claude", apiKey: fakeKey("sk-ant-", "model-shape"), model });
    const haiku = claude("claude-haiku-4-5");
    const opus = claude("claude-opus-5");

    await boot();

    expect(haiku.capabilities.maxTokens).toBe(64_000);
    expect(opus.capabilities.maxTokens).toBe(32_000);
  });

  it("a chain built before the feeds reports its members' narrowed limits", async () => {
    const chain = buildProviderChain(["opencode"], { opencode: { apiKey: fakeKey("sk-", "model-shape") } }, {
      models: { opencode: "seed-mini" },
    });

    await boot();

    expect(chain.capabilities).toMatchObject({ maxTokens: 4_000, contextWindow: 64_000, vision: false });
  });

  it("a fact can switch structured output off and cannot switch it on", () => {
    const base = opencode("seed-nowhere").capabilities;

    expect(shapeCapabilities(base, { structuredOutput: true }, false).structuredOutput).toBeFalsy();
    expect(shapeCapabilities({ ...base, structuredOutput: true }, { structuredOutput: false }, false).structuredOutput).toBe(false);
    expect(shapeCapabilities({ ...base, vision: false }, { supportsVision: true }, false).vision).toBe(false);
  });
});

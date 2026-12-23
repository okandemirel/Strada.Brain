/** A chain's reply names the model that served it, configured or not. */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { fakeKey } from "../../tests/helpers/fake-key.js";
import { createLogger } from "../../utils/logger.js";
import { ClaudeProvider, DEFAULT_CLAUDE_MODEL } from "./claude.js";
import { OllamaProvider } from "./ollama.js";
import { buildProviderChain } from "./provider-registry.js";

const dir = mkdtempSync(join(tmpdir(), "chain-served-model-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => {
  vi.restoreAllMocks();
  rmSync(dir, { recursive: true, force: true });
});

const reply = { text: "ok", toolCalls: [], stopReason: "end_turn" as const, usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };

describe("who a chain says served", () => {
  it.each([
    ["claude", ClaudeProvider, DEFAULT_CLAUDE_MODEL],
    ["ollama", OllamaProvider, "llama3.3"],
  ] as const)("a %s member with no configured model names the model it runs", async (seat, type, model) => {
    vi.spyOn(type.prototype, "chat").mockResolvedValue({ ...reply });
    const chain = buildProviderChain([seat], { claude: { apiKey: fakeKey("sk-ant-", "chain-served-model") } });

    const response = await chain.chat("s", [{ role: "user", content: "hi" }], []);

    expect(response.servedBy).toEqual({ provider: seat, model });
  });
});

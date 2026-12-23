/**
 * Model Intelligence Service Tests
 *
 * Tests the hardcoded model registry, ModelInfo types, and the full
 * ModelIntelligenceService lifecycle: initialize, query, refresh, shutdown.
 */

import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { writeFileSync, unlinkSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

vi.mock("../../utils/logger.js", () => ({
  getLoggerSafe: () => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }),
  getLogger: () => ({
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  }),
}));

vi.mock("../../memory/unified/sqlite-pragmas.js", () => ({
  configureSqlitePragmas: vi.fn(),
}));

const mockFetch = vi.fn();
vi.stubGlobal("fetch", mockFetch);

import {
  HARDCODED_MODELS,
  ModelIntelligenceService,
  type ModelInfo,
  type RefreshResult,
} from "./model-intelligence.js";
import { PROVIDER_MODEL_OPTIONS } from "../../config/presets.js";

// ============================================================================
// 1. HARDCODED_MODELS — static model registry
// ============================================================================

describe("HARDCODED_MODELS", () => {
  const expectedModels = [
    // Anthropic ids are complete as published — the previously-listed
    // `claude-sonnet-4-6-20250514` / `claude-opus-4-6-20250514` appended Claude
    // Opus 4's release date to a 4.6 alias and 404'd on every call.
    "claude-opus-5",
    "claude-sonnet-5",
    "claude-opus-4-8",
    "claude-sonnet-4-6",
    "claude-opus-4-6",
    "claude-haiku-4-5",
    "gpt-5.4",
    "gpt-5.2",
    "gemini-3.1-pro-preview",
    "gemini-3-flash-preview",
    "deepseek-chat",
    "kimi-for-coding",
    "MiniMax-M2.7",
    "MiniMax-M2.7-highspeed",
    "MiniMax-M2.5",
    "MiniMax-M2.5-highspeed",
    "qwen3.5-plus",
    "mistral-large-3",
    "llama3.3",
    "qwen3.6-plus",
    "opencode/gpt-5.5",
    "opencode/claude-sonnet-4-6",
    "opencode/deepseek-v4-flash",
    "opencode/glm-5.1",
    "opencode/kimi-k2.6",
  ];

  it("has all 25 default model entries", () => {
    expect(HARDCODED_MODELS.size).toBe(25);
    for (const model of expectedModels) {
      expect(HARDCODED_MODELS.has(model), `missing: ${model}`).toBe(true);
    }
  });

  it("every entry has valid contextWindow > 0 and maxOutputTokens > 0", () => {
    for (const [id, info] of HARDCODED_MODELS) {
      expect(info.contextWindow, `${id} contextWindow`).toBeGreaterThan(0);
      expect(info.maxOutputTokens, `${id} maxOutputTokens`).toBeGreaterThan(0);
    }
  });

  it("each entry has the expected provider name", () => {
    const providerMap: Record<string, string> = {
      "claude-opus-5": "claude",
      "claude-sonnet-5": "claude",
      "claude-opus-4-8": "claude",
      "claude-sonnet-4-6": "claude",
      "claude-opus-4-6": "claude",
      "claude-haiku-4-5": "claude",
      "gpt-5.4": "openai",
      "gpt-5.2": "openai",
      "gemini-3.1-pro-preview": "gemini",
      "gemini-3-flash-preview": "gemini",
      "deepseek-chat": "deepseek",
      "kimi-for-coding": "kimi",
      "MiniMax-M2.7": "minimax",
      "MiniMax-M2.7-highspeed": "minimax",
      "MiniMax-M2.5": "minimax",
      "MiniMax-M2.5-highspeed": "minimax",
      "qwen3.5-plus": "qwen",
      "mistral-large-3": "mistral",
      "llama3.3": "ollama",
      "qwen3.6-plus": "opencode",
      "opencode/gpt-5.5": "opencode",
      "opencode/claude-sonnet-4-6": "opencode",
      "opencode/deepseek-v4-flash": "opencode",
      "opencode/glm-5.1": "opencode",
      "opencode/kimi-k2.6": "opencode",
    };

    for (const [id, expectedProvider] of Object.entries(providerMap)) {
      const info = HARDCODED_MODELS.get(id);
      expect(info?.provider, `provider for ${id}`).toBe(expectedProvider);
    }
  });
});

// ============================================================================
// 2. ModelInfo and RefreshResult type structure
// ============================================================================

describe("ModelInfo and RefreshResult types", () => {
  it("ModelInfo from HARDCODED_MODELS has all required fields", () => {
    const info = HARDCODED_MODELS.get("gpt-5.4")!;
    expect(info).toBeDefined();

    expect(typeof info.id).toBe("string");
    expect(typeof info.provider).toBe("string");
    expect(typeof info.contextWindow).toBe("number");
    expect(typeof info.maxOutputTokens).toBe("number");
    expect(typeof info.inputPricePerMillion).toBe("number");
    expect(typeof info.outputPricePerMillion).toBe("number");
    expect(typeof info.supportsVision).toBe("boolean");
    expect(typeof info.supportsThinking).toBe("boolean");
    expect(typeof info.supportsToolCalling).toBe("boolean");
    expect(typeof info.supportsStreaming).toBe("boolean");
    expect(typeof info.lastUpdated).toBe("number");
  });

  it("RefreshResult has expected shape", async () => {
    mockFetch.mockRejectedValue(new Error("network down"));

    const service = new ModelIntelligenceService();
    const result: RefreshResult = await service.refresh();

    expect(typeof result.modelsUpdated).toBe("number");
    expect(typeof result.source).toBe("string");
    expect(Array.isArray(result.errors)).toBe(true);
    expect(["litellm", "models.dev", "cache", "hardcoded"]).toContain(result.source);

    service.shutdown();
  });
});

// ============================================================================
// 3. ModelIntelligenceService
// ============================================================================

describe("ModelIntelligenceService", () => {
  let service: ModelIntelligenceService;
  let tempRegistryPath: string | undefined;

  beforeEach(() => {
    vi.clearAllMocks();
    tempRegistryPath = undefined;
    service = new ModelIntelligenceService({
      providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
    });
  });

  afterEach(() => {
    service.shutdown();
    if (tempRegistryPath) {
      try {
        unlinkSync(tempRegistryPath);
      } catch {
        // ignore temp cleanup failures
      }
    }
  });

  it("initialize creates DB tables without error", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await expect(service.initialize(":memory:")).resolves.not.toThrow();
  });

  it("getModelInfo returns undefined for unknown model", () => {
    expect(service.getModelInfo("nonexistent-model-xyz")).toBeUndefined();
  });

  it("getModelInfo returns hardcoded fallback for known models", () => {
    // Before initialize, models map is empty, but getModelInfo falls back to HARDCODED_MODELS
    const info = service.getModelInfo("claude-sonnet-5");
    expect(info).toBeDefined();
    expect(info!.id).toBe("claude-sonnet-5");
    expect(info!.provider).toBe("claude");
    expect(info!.contextWindow).toBe(1_000_000);
  });

  it("getModelInfo resolves slash-prefixed preset ids via prefix-stripped catalog key", async () => {
    // LiteLLM stores models under the prefix-stripped id. A preset default like
    // "openai/gpt-oss-120b" must still resolve against the "gpt-oss-120b" catalog key.
    const litellmData = {
      "gpt-oss-120b": {
        max_input_tokens: 128000,
        max_output_tokens: 8192,
        input_cost_per_token: 0.00000015,
        output_cost_per_token: 0.0000006,
        supports_function_calling: true,
      },
    };
    mockFetch
      .mockResolvedValueOnce({ ok: true, json: async () => litellmData })
      .mockRejectedValueOnce(new Error("models.dev offline"));

    await service.refresh();

    const direct = service.getModelInfo("gpt-oss-120b");
    expect(direct).toBeDefined();
    const prefixed = service.getModelInfo("openai/gpt-oss-120b");
    expect(prefixed).toBeDefined();
    expect(prefixed!.id).toBe("gpt-oss-120b");
    expect(prefixed!.contextWindow).toBe(128000);
  });

  it("getModelInfo resolves multi-segment slash-prefixed ids via last-segment key", () => {
    // Opencode entries are now keyed with bare ids; a bare query resolves directly.
    const bare = service.getModelInfo("qwen3.6-plus");
    expect(bare).toBeDefined();
    expect(bare!.id).toBe("qwen3.6-plus");
    expect(bare!.provider).toBe("opencode");
    // A namespaced query "opencode/qwen3.6-plus" resolves via last-segment strip
    // (getModelInfo strips after the last "/" and retries with "qwen3.6-plus").
    const slashed = service.getModelInfo("opencode/qwen3.6-plus");
    expect(slashed).toBeDefined();
    expect(slashed!.id).toBe("qwen3.6-plus");
    // An unknown multi-segment path with no matching bare tail is still undefined.
    const tail = service.getModelInfo("accounts/fireworks/models/gpt-oss-120b");
    expect(tail).toBeUndefined();
  });

  it("getProviderModels returns correct models for claude after initialize", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(":memory:");
    const models = service.getProviderModels("claude");
    expect(models.length).toBeGreaterThanOrEqual(3);
    for (const m of models) {
      expect(m.provider).toBe("claude");
    }
  });

  it("getProviderModels returns empty array for unknown provider", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(":memory:");
    const models = service.getProviderModels("nonexistent-provider");
    expect(models).toEqual([]);
  });

  it("isStale returns true before any refresh", () => {
    expect(service.isStale()).toBe(true);
  });

  it("refresh handles fetch failure gracefully", async () => {
    mockFetch.mockRejectedValue(new Error("network down"));

    const result = await service.refresh();
    expect(result.source).toBe("hardcoded");
    expect(result.modelsUpdated).toBe(HARDCODED_MODELS.size);
    expect(Array.isArray(result.errors)).toBe(true);
  });

  it("refresh returns hardcoded fallback when all fetches fail", async () => {
    mockFetch.mockRejectedValue(new Error("timeout"));

    const result = await service.refresh();
    expect(result.source).toBe("hardcoded");
    expect(result.modelsUpdated).toBe(HARDCODED_MODELS.size);
  });

  it("shutdown can be called multiple times safely", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(":memory:");
    service.shutdown();
    service.shutdown();
    service.shutdown();
    // No error thrown
  });

  it("refresh integrates LiteLLM data when fetch succeeds", async () => {
    const litellmData = {
      "test-model-abc": {
        max_tokens: 4096,
        max_input_tokens: 32000,
        max_output_tokens: 4096,
        input_cost_per_token: 0.000001,
        output_cost_per_token: 0.000002,
        supports_vision: true,
        supports_function_calling: true,
      },
    };

    mockFetch
      .mockResolvedValueOnce({
        ok: true,
        json: async () => litellmData,
      })
      .mockRejectedValueOnce(new Error("models.dev offline"));

    const result = await service.refresh();
    expect(result.source).toBe("litellm");
    expect(result.modelsUpdated).toBeGreaterThan(0);

    const info = service.getModelInfo("test-model-abc");
    expect(info).toBeDefined();
    expect(info!.contextWindow).toBe(32000);
  });

  it("refresh integrates models.dev data when LiteLLM fails", async () => {
    // models.dev's real shape: provider -> models (PRV-15).
    const modelsDevData = {
      testprovider: {
        name: "Test Provider",
        models: {
          "exotic-model-xyz": {
            id: "exotic-model-xyz",
            limit: { context: 16384, output: 4096 },
            modalities: { input: ["text", "image"] },
          },
        },
      },
    };

    mockFetch
      .mockResolvedValueOnce({ ok: false, status: 503 }) // LiteLLM fails
      .mockResolvedValueOnce({
        ok: true,
        json: async () => modelsDevData,
      });

    const result = await service.refresh();
    expect(result.source).toBe("models.dev");
    expect(result.modelsUpdated).toBeGreaterThan(0);
    expect(service.getModelInfo("exotic-model-xyz")).toMatchObject({
      provider: "testprovider",
      contextWindow: 16384,
      supportsVision: true,
    });
  });

  it("LiteLLM data fills a model the static catalog does not declare", async () => {
    const litellmData = {
      "claude-sonnet-4-6-20250514": {
        max_tokens: 64000,
        max_input_tokens: 2_000_000,
        max_output_tokens: 64000,
        input_cost_per_token: 0.000004,
        output_cost_per_token: 0.00002,
        supports_vision: true,
        supports_function_calling: true,
      },
    };

    mockFetch
      .mockResolvedValueOnce({ ok: true, json: async () => litellmData })
      .mockRejectedValueOnce(new Error("models.dev offline"));

    await service.refresh();
    const info = service.getModelInfo("claude-sonnet-4-6-20250514");
    expect(info).toBeDefined();
    // LiteLLM value should be used
    expect(info!.contextWindow).toBe(2_000_000);
    expect(info!.inputPricePerMillion).toBe(4);
  });

  it("context window values are reasonable for all known models", () => {
    for (const [id, info] of HARDCODED_MODELS) {
      expect(info.contextWindow, `${id}`).toBeGreaterThanOrEqual(4000);
      expect(info.contextWindow, `${id}`).toBeLessThanOrEqual(2_000_000);
    }
  });

  it("provider filtering works correctly across multiple providers", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(":memory:");

    const claudeModels = service.getProviderModels("claude");
    const openaiModels = service.getProviderModels("openai");
    const geminiModels = service.getProviderModels("gemini");

    expect(claudeModels.length).toBe(6);
    expect(openaiModels.length).toBe(2);
    expect(geminiModels.length).toBe(2);
    // Every returned entry really belongs to the requested provider — the
    // count alone would still pass if filtering were broken in both directions.
    expect(claudeModels.every((m) => m.provider === "claude")).toBe(true);
  });

  it("handles LiteLLM returning non-object JSON gracefully", async () => {
    mockFetch
      .mockResolvedValueOnce({ ok: true, json: async () => "not an object" })
      .mockRejectedValueOnce(new Error("offline"));

    // Should not throw
    const result = await service.refresh();
    expect(result).toBeDefined();
  });

  it("ignores a models.dev feed that is not keyed by provider", async () => {
    // models.dev is { [provider]: { models } }. An array or a flat list of
    // models is not that feed, and must not enter the registry as models.
    const arrayData = [
      { name: "array-model-1", context_length: 8192, max_output: 2048 },
      { name: "array-model-2", context_length: 16384, max_output: 4096 },
    ];

    mockFetch
      .mockResolvedValueOnce({ ok: false, status: 500 }) // LiteLLM fails
      .mockResolvedValueOnce({ ok: true, json: async () => arrayData });

    const result = await service.refresh();
    expect(result.source).toBe("hardcoded");
    expect(service.getModelInfo("array-model-1")).toBeUndefined();
  });

  it("reports HTTP errors with status code", async () => {
    mockFetch
      .mockResolvedValueOnce({ ok: false, status: 503 })
      .mockResolvedValueOnce({ ok: false, status: 429 });

    const result = await service.refresh();
    expect(result.source).toBe("hardcoded");
  });

  it("size property returns model count", async () => {
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(":memory:");
    expect(service.size).toBeGreaterThanOrEqual(12);
  });

  it("extracts official provider signals from configured official sources", async () => {
    tempRegistryPath = join(process.cwd(), ".tmp-provider-sources.test.json");
    writeFileSync(tempRegistryPath, JSON.stringify({
      version: 1,
      providers: {
        gemini: [
          {
            url: "https://official.example/gemini",
            label: "Gemini official docs",
            kind: "html",
          },
        ],
      },
    }));

    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });

    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("official.example/gemini")) {
        return {
          ok: true,
          text: async () => "<h1>/plan</h1><p>Grounding and tool calling support for coding workflows.</p><p>kimi-for-coding</p>",
          headers: { get: () => null },
        };
      }
      return {
        ok: false,
        status: 503,
        headers: { get: () => null },
        json: async () => ({}),
      };
    });

    await service.refresh();

    const snapshot = service.getProviderOfficialSnapshot("gemini");
    expect(snapshot).toBeDefined();
    expect(snapshot?.sourceUrls).toEqual(["https://official.example/gemini"]);
    expect(snapshot?.featureTags).toContain("tool-calling");
    expect(snapshot?.featureTags).toContain("search");
    expect(snapshot?.signals.some((signal) => signal.kind === "command" && signal.value === "/plan")).toBe(true);
    expect(snapshot?.signals.some((signal) => signal.value === "kimi-for-coding")).toBe(false);
  });

  it("persists official provider snapshots across initialize calls", async () => {
    tempRegistryPath = join(process.cwd(), ".tmp-provider-sources-persist.test.json");
    const tempDbPath = join(process.cwd(), ".tmp-model-intelligence-persist.test.db");
    writeFileSync(tempRegistryPath, JSON.stringify({
      version: 1,
      providers: {
        claude: [
          {
            url: "https://official.example/claude",
            label: "Claude official docs",
            kind: "html",
          },
        ],
      },
    }));

    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });

    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("official.example/claude")) {
        return {
          ok: true,
          text: async () => "<p>/loop</p><p>Hooks and plan support.</p>",
          headers: { get: () => null },
        };
      }
      throw new Error("offline");
    });

    await service.initialize(tempDbPath);
    await service.refresh();
    service.shutdown();

    const reloaded = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });
    await reloaded.initialize(tempDbPath);
    const snapshot = reloaded.getProviderOfficialSnapshot("claude");
    expect(snapshot).toBeDefined();
    expect(snapshot?.signals.some((signal) => signal.value === "/loop")).toBe(true);
    reloaded.shutdown();
    try {
      unlinkSync(tempDbPath);
    } catch {
      // ignore temp cleanup failures
    }
  });

  it("deferred initialize refreshes official snapshots even when model cache is fresh", async () => {
    tempRegistryPath = join(process.cwd(), ".tmp-provider-sources-deferred.test.json");
    writeFileSync(tempRegistryPath, JSON.stringify({
      version: 1,
      providers: {
        gemini: [
          {
            url: "https://official.example/gemini-deferred",
            label: "Gemini deferred docs",
            kind: "html",
          },
        ],
      },
    }));

    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });

    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("official.example/gemini-deferred")) {
        return {
          ok: true,
          text: async () => "<p>/loop</p><p>Agent, grounding, and tool calling updates.</p>",
          headers: { get: () => null },
        };
      }
      throw new Error("offline");
    });

    await service.initialize(":memory:", { refreshOnInitialize: false });
    await new Promise((resolve) => setTimeout(resolve, 20));

    const snapshot = service.getProviderOfficialSnapshot("gemini");
    expect(snapshot).toBeDefined();
    expect(snapshot?.signals.some((signal) => signal.value === "/loop")).toBe(true);
  });

  it("reports provider catalog health with snapshot age and staleness", async () => {
    tempRegistryPath = join(process.cwd(), ".tmp-provider-sources-health.test.json");
    writeFileSync(tempRegistryPath, JSON.stringify({
      version: 1,
      providers: {
        gemini: [
          {
            url: "https://official.example/gemini-health",
            label: "Gemini health docs",
            kind: "html",
          },
        ],
      },
    }));

    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
      refreshHours: 1,
    });

    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("official.example/gemini-health")) {
        return {
          ok: true,
          text: async () => "<p>/plan</p><p>Grounding and tool calling support.</p>",
          headers: { get: () => null },
        };
      }
      throw new Error("offline");
    });

    await service.refresh();

    const health = service.getCatalogHealth("gemini");
    expect(health).toBeDefined();
    expect(health?.refreshIntervalMs).toBe(60 * 60 * 1000);
    expect(health?.snapshotAgeMs).toBeGreaterThanOrEqual(0);
    expect(health?.stale).toBe(false);
  });

  it("no deprecated opencode ids remain in HARDCODED_MODELS or PROVIDER_MODEL_OPTIONS", () => {
    const bare = (id: string) => (id.includes("/") ? id.slice(id.lastIndexOf("/") + 1) : id);
    const deprecated = new Set(["qwen-3-coder-480b", "deepseek-v4-pro"]);

    for (const [id] of HARDCODED_MODELS) {
      expect(
        deprecated.has(bare(id)),
        `HARDCODED_MODELS key "${id}" must not resolve to a deprecated opencode id`,
      ).toBe(false);
    }

    for (const option of PROVIDER_MODEL_OPTIONS["opencode"] ?? []) {
      expect(
        deprecated.has(bare(option.model)),
        `PROVIDER_MODEL_OPTIONS opencode entry "${option.model}" must not resolve to a deprecated opencode id`,
      ).toBe(false);
    }
  });

  it("skips an unparseable provider-snapshot row and still loads the rest", async () => {
    const tempDbPath = join(process.cwd(), ".tmp-model-intelligence-corrupt-snapshot.test.db");

    // Initialise the service so it creates the schema and prepared statements
    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
    });
    mockFetch.mockRejectedValue(new Error("offline"));
    await service.initialize(tempDbPath);
    service.shutdown();

    // Directly seed a valid row and a corrupt row into the DB
    const Database = (await import("better-sqlite3")).default;
    const db = new Database(tempDbPath);
    const insert = db.prepare(
      "INSERT OR REPLACE INTO provider_official_snapshot (provider, last_updated, source_urls_json, signals_json, feature_tags_json) VALUES (?, ?, ?, ?, ?)",
    );
    insert.run("valid-provider", Date.now(), '["https://example.com"]', '[]', '["tool-calling"]');
    insert.run("corrupt-provider", Date.now(), '["https://example.com"]', "{not json", '[]');
    db.close();

    // Re-open via a new service instance — loadFromDb is called during initialize
    const reloaded = new ModelIntelligenceService({
      providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
    });
    await expect(reloaded.initialize(tempDbPath)).resolves.not.toThrow();

    expect(reloaded.getProviderOfficialSnapshot("valid-provider")).toBeDefined();
    expect(reloaded.getProviderOfficialSnapshot("corrupt-provider")).toBeUndefined();

    reloaded.shutdown();
    try {
      unlinkSync(tempDbPath);
    } catch {
      // ignore temp cleanup failures
    }
  });

  it("clears stale official snapshots when a later successful refresh yields no relevant signals", async () => {
    tempRegistryPath = join(process.cwd(), ".tmp-provider-sources-clear.test.json");
    const tempDbPath = join(process.cwd(), ".tmp-model-intelligence-clear.test.db");
    writeFileSync(tempRegistryPath, JSON.stringify({
      version: 1,
      providers: {
        gemini: [
          {
            url: "https://official.example/gemini-clear",
            label: "Gemini clear docs",
            kind: "html",
          },
        ],
      },
    }));

    let phase: "seed" | "clear" = "seed";

    service.shutdown();
    service = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });

    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (!url.includes("official.example/gemini-clear")) {
        throw new Error("offline");
      }
      return {
        ok: true,
        text: async () => phase === "seed"
          ? "<p>/plan</p><p>Grounding and tool calling support.</p>"
          : "{\"object\":\"list\",\"data\":[{\"id\":\"kimi-for-coding\"}]}",
        headers: { get: () => null },
      };
    });

    await service.initialize(tempDbPath);
    await service.refresh();
    expect(service.getProviderOfficialSnapshot("gemini")).toBeDefined();

    phase = "clear";
    await service.refresh();
    expect(service.getProviderOfficialSnapshot("gemini")).toBeUndefined();

    service.shutdown();
    const reloaded = new ModelIntelligenceService({
      providerSourcesPath: tempRegistryPath,
    });
    await reloaded.initialize(tempDbPath);
    expect(reloaded.getProviderOfficialSnapshot("gemini")).toBeUndefined();
    reloaded.shutdown();

    try {
      unlinkSync(tempDbPath);
    } catch {
      // ignore temp cleanup failures
    }
  });
});

// ============================================================================
// 4. Static catalog precedence and remote keying (PRV-15)
// ============================================================================

describe("ModelIntelligenceService — static catalog precedence and feed keying (PRV-15)", () => {
  let service: ModelIntelligenceService;

  beforeEach(() => {
    vi.clearAllMocks();
    service = new ModelIntelligenceService({
      providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
    });
  });

  afterEach(() => {
    service.shutdown();
  });

  /** LiteLLM answers with `litellm`, models.dev with `modelsDev` (or is offline). */
  function feeds(litellm: unknown, modelsDev?: unknown): void {
    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("litellm")) return { ok: true, json: async () => litellm };
      if (url.includes("models.dev") && modelsDev !== undefined) return { ok: true, json: async () => modelsDev };
      throw new Error("offline");
    });
  }

  it("another provider's row never changes a model the static catalog declares", async () => {
    const declared = HARDCODED_MODELS.get("claude-sonnet-5")!;
    feeds({
      "claude-sonnet-5": {
        max_input_tokens: 2_000_000,
        max_output_tokens: 1,
        input_cost_per_token: 0.001,
        litellm_provider: "openai",
        mode: "chat",
      },
    });

    await service.refresh();

    expect(service.getModelInfo("claude-sonnet-5")).toEqual(declared);
    expect(service.getAllModels().find((m) => m.id === "claude-sonnet-5")).toEqual(declared);
    expect(service.getProviderModels("claude").map((m) => m.id)).toContain("claude-sonnet-5");
    expect(service.getProviderModels("openai").map((m) => m.id)).not.toContain("claude-sonnet-5");
  });

  it("the declaring provider's price wins over the hand-written one, also after a restart", async () => {
    const dir = mkdtempSync(join(tmpdir(), "strada-mi-"));
    const dbPath = join(dir, "models.db");
    try {
      // The price only: every limit the feed leaves out comes from the static row.
      feeds({
        "claude-sonnet-5": {
          max_input_tokens: 1_000_000,
          input_cost_per_token: 0.000002,
          output_cost_per_token: 0.00001,
          litellm_provider: "anthropic",
          mode: "chat",
        },
      });
      await service.initialize(dbPath);

      const expected = {
        id: "claude-sonnet-5",
        provider: "claude",
        inputPricePerMillion: 2,
        outputPricePerMillion: 10,
        maxOutputTokens: 128_000,
        supportsVision: true,
        supportsToolCalling: true,
      };
      expect(service.getModelInfo("claude-sonnet-5")).toMatchObject(expected);
      service.shutdown();

      mockFetch.mockRejectedValue(new Error("offline"));
      const reloaded = new ModelIntelligenceService({
        providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
      });
      await reloaded.initialize(dbPath);
      expect(reloaded.getModelInfo("claude-sonnet-5")).toMatchObject(expected);
      reloaded.shutdown();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("models.dev is believed before LiteLLM, and a listed model without a price has an unknown price", async () => {
    feeds(
      {
        "claude-sonnet-5": { max_input_tokens: 1_000_000, input_cost_per_token: 0.000003, output_cost_per_token: 0.000015, litellm_provider: "anthropic", mode: "chat" },
        "claude-opus-5": { max_input_tokens: 1_000_000, litellm_provider: "anthropic", mode: "chat" },
      },
      { anthropic: { models: { "claude-sonnet-5": { id: "claude-sonnet-5", cost: { input: 2, output: 10 } } } } },
    );

    await service.refresh();

    expect(service.getModelInfo("claude-sonnet-5")).toMatchObject({ inputPricePerMillion: 2, outputPricePerMillion: 10 });
    expect(service.getModelInfo("claude-opus-5")!.inputPricePerMillion).toBeUndefined();
  });

  it("a feed that is down keeps the facts it last stated", async () => {
    const lite = { "seed-gap": { max_input_tokens: 32_000, litellm_provider: "openai", mode: "chat" } };
    const zen = { opencode: { models: { "qwen3.6-plus": { id: "qwen3.6-plus", cost: { input: 0.4, output: 1.6 } } } } };
    feeds(lite, zen);
    await service.refresh();
    feeds(lite);
    await service.refresh();

    expect(service.getModelInfo("qwen3.6-plus")).toMatchObject({ inputPricePerMillion: 0.4, outputPricePerMillion: 1.6 });
  });

  it("a cache written by an older build cannot override the static catalog either", async () => {
    const dir = mkdtempSync(join(tmpdir(), "strada-mi-"));
    const dbPath = join(dir, "models.db");
    try {
      mockFetch.mockRejectedValue(new Error("offline"));
      await service.initialize(dbPath, { refreshOnInitialize: false });
      service.shutdown();

      const Database = (await import("better-sqlite3")).default;
      const db = new Database(dbPath);
      const insert = db.prepare(
        "INSERT OR REPLACE INTO model_info (id, provider, context_window, max_output_tokens, input_price_per_million, output_price_per_million, supports_vision, supports_thinking, supports_tool_calling, supports_streaming, last_updated) VALUES (?, ?, ?, ?, ?, ?, 0, 0, 0, 1, ?)",
      );
      insert.run("claude-sonnet-5", "anthropic", 5, 5, 0, 0, Date.now());
      insert.run("claude-legacy-gap", "anthropic", 100_000, 4096, 1, 2, Date.now());
      db.close();

      const reloaded = new ModelIntelligenceService({
        providerSourcesPath: "/tmp/strada-test-missing-provider-sources.json",
      });
      await reloaded.initialize(dbPath, { refreshOnInitialize: false });
      expect(reloaded.getModelInfo("claude-sonnet-5")!.contextWindow).toBe(1_000_000);
      // A gap row is kept, and read under Strada's provider key.
      expect(reloaded.getProviderModels("claude").map((m) => m.id)).toContain("claude-legacy-gap");
      reloaded.shutdown();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("files LiteLLM rows under Strada's provider names", async () => {
    feeds({
      "claude-gap-1": { max_input_tokens: 200_000, litellm_provider: "anthropic", mode: "chat" },
      "together_ai/meta-llama/Llama-gap": { max_input_tokens: 128_000, litellm_provider: "together_ai", mode: "chat" },
      "fireworks_ai/accounts/fireworks/models/gap": { max_input_tokens: 128_000, litellm_provider: "fireworks_ai", mode: "chat" },
      "moonshot/kimi-gap": { max_input_tokens: 128_000, litellm_provider: "moonshot", mode: "chat" },
      "dashscope/qwen-gap": { max_input_tokens: 128_000, litellm_provider: "dashscope", mode: "chat" },
    });

    await service.refresh();

    expect(service.getProviderModels("claude").map((m) => m.id)).toContain("claude-gap-1");
    // Any accepted spelling of a provider finds the same rows.
    expect(service.getProviderModels("anthropic").map((m) => m.id)).toContain("claude-gap-1");
    expect(service.getProviderModels("together").map((m) => m.id)).toEqual(["meta-llama/Llama-gap"]);
    expect(service.getProviderModels("fireworks").map((m) => m.id)).toEqual(["accounts/fireworks/models/gap"]);
    expect(service.getProviderModels("kimi").map((m) => m.id)).toContain("kimi-gap");
    expect(service.getProviderModels("qwen").map((m) => m.id)).toContain("qwen-gap");
  });

  it("keeps LiteLLM's non-chat models out of a provider's list", async () => {
    feeds({
      "gpt-gap-chat": { max_input_tokens: 128_000, litellm_provider: "openai", mode: "chat" },
      "text-embedding-gap": { max_input_tokens: 8191, litellm_provider: "openai", mode: "embedding" },
      "tts-gap": { max_input_tokens: 4096, litellm_provider: "openai", mode: "audio_speech" },
    });

    await service.refresh();

    const ids = service.getProviderModels("openai").map((m) => m.id);
    expect(ids).toContain("gpt-gap-chat");
    expect(ids).not.toContain("text-embedding-gap");
    expect(ids).not.toContain("tts-gap");
  });

  it("gives a shared model id to its maker's row, whichever the feed lists first", async () => {
    feeds({
      // LiteLLM lists Vertex's row under the bare id, before Google's own.
      "gemini-gap-pro": { max_input_tokens: 1_000_000, litellm_provider: "vertex_ai-language-models", mode: "chat" },
      "gemini/gemini-gap-pro": { max_input_tokens: 1_048_576, litellm_provider: "gemini", mode: "chat" },
    });

    await service.refresh();

    expect(service.getModelInfo("gemini-gap-pro")).toMatchObject({ provider: "gemini", contextWindow: 1_048_576 });
    expect(service.getProviderModels("gemini").map((m) => m.id)).toContain("gemini-gap-pro");
  });

  it("skips malformed LiteLLM rows instead of casting them in", async () => {
    feeds({
      sample_spec: { max_tokens: "LEGACY parameter", litellm_provider: "one of https://docs.litellm.ai/docs/providers" },
      "negative-gap": { max_input_tokens: -5, litellm_provider: "openai", mode: "chat" },
      "good-gap": { max_input_tokens: 32_000, litellm_provider: "openai", mode: "chat" },
    });

    await service.refresh();

    expect(service.getModelInfo("sample_spec")).toBeUndefined();
    expect(service.getModelInfo("negative-gap")).toBeUndefined();
    expect(service.getModelInfo("good-gap")?.contextWindow).toBe(32_000);
  });

  it("parses models.dev as provider -> models, never as provider-named models", async () => {
    feeds(
      { "seed-gap": { max_input_tokens: 32_000, litellm_provider: "openai", mode: "chat" } },
      {
        anthropic: {
          id: "anthropic",
          name: "Anthropic",
          models: {
            "claude-devgap-1": {
              id: "claude-devgap-1",
              reasoning: true,
              tool_call: true,
              modalities: { input: ["text", "image"], output: ["text"] },
              cost: { input: 3, output: 15 },
              limit: { context: 200_000, output: 64_000 },
            },
          },
        },
        moonshotai: {
          name: "Moonshot AI",
          models: {
            "kimi-devgap": { id: "kimi-devgap", tool_call: true, limit: { context: 262_144, output: 16_384 } },
          },
        },
      },
    );

    await service.refresh();

    expect(service.getModelInfo("anthropic")).toBeUndefined();
    expect(service.getModelInfo("moonshotai")).toBeUndefined();
    expect(service.getModelInfo("claude-devgap-1")).toMatchObject({
      provider: "claude",
      contextWindow: 200_000,
      maxOutputTokens: 64_000,
      inputPricePerMillion: 3,
      outputPricePerMillion: 15,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
    });
    expect(service.getProviderModels("kimi").map((m) => m.id)).toContain("kimi-devgap");
  });
});

// ============================================================================
// 5. An unknown price is unknown, never 0 (model selection, design section 2)
// ============================================================================

describe("ModelIntelligenceService — an unknown price stays unknown", () => {
  const row = { max_input_tokens: 32_000, mode: "chat", litellm_provider: "openai" };
  const litellm = {
    "seed-priceless": row,
    "seed-zero": { ...row, input_cost_per_token: 0, output_cost_per_token: 0 },
    "seed-tiny": { ...row, input_cost_per_token: 0.000000004, output_cost_per_token: 0.000000004 },
    "seed-thing-free": { ...row, input_cost_per_token: 0.000001, output_cost_per_token: 0.000002 },
    "ollama/seed-local": { max_input_tokens: 8_000, mode: "chat", litellm_provider: "ollama" },
  };
  const modelsDev = {
    openai: { models: { "dev-zero": { id: "dev-zero", limit: { context: 8_000 }, cost: { input: 0, output: 0 } } } },
  };
  let service: ModelIntelligenceService;
  let dir: string;

  beforeEach(() => {
    vi.clearAllMocks();
    dir = mkdtempSync(join(tmpdir(), "strada-mi-price-"));
    mockFetch.mockImplementation(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.includes("litellm")) return { ok: true, json: async () => litellm };
      if (url.includes("models.dev")) return { ok: true, json: async () => modelsDev };
      throw new Error("offline");
    });
    service = new ModelIntelligenceService({ providerSourcesPath: join(dir, "no-sources.json") });
  });

  afterEach(() => {
    service.shutdown();
    rmSync(dir, { recursive: true, force: true });
  });

  function expectPrices(from: ModelIntelligenceService): void {
    const price = (id: string) => {
      const info = from.getModelInfo(id)!;
      return [info.inputPricePerMillion, info.outputPricePerMillion];
    };
    expect(price("seed-priceless")).toEqual([undefined, undefined]);
    expect(price("seed-zero")).toEqual([undefined, undefined]);
    expect(price("dev-zero")).toEqual([undefined, undefined]);
    expect(price("seed-tiny")).toEqual([0.004, 0.004]);
    expect(price("seed-thing-free")).toEqual([0, 0]);
    expect(price("seed-local")).toEqual([0, 0]);
  }

  it("reads no price, or 0 for a model that is not free by rule, as unknown — also after a restart", async () => {
    const dbPath = join(dir, "models.db");
    await service.initialize(dbPath);
    expectPrices(service);
    service.shutdown();

    mockFetch.mockRejectedValue(new Error("offline"));
    const reloaded = new ModelIntelligenceService({ providerSourcesPath: join(dir, "no-sources.json") });
    await reloaded.initialize(dbPath);
    expectPrices(reloaded);
    reloaded.shutdown();
  });
});

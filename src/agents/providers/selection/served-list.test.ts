import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { createLogger } from "../../../utils/logger.js";
import { ProviderModelCatalog } from "../provider-model-catalog.js";
import { createProviderModelCatalogStore } from "../provider-model-catalog-store.js";
import { OpenAIProvider } from "../openai.js";
import { ClaudeProvider } from "../claude.js";
import { GeminiProvider } from "../gemini.js";
import { loadServedLists, parseModelList } from "./served-list.js";

const dir = mkdtempSync(join(tmpdir(), "served-list-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));
afterEach(() => vi.unstubAllGlobals());

const ids = (models: ReadonlyArray<{ id: string }>): string[] => models.map((m) => m.id);
const answer = (status: number, body: unknown): void => {
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify(body), { status })));
};

/** A catalog over seats whose lists the test sets; a list that is an Error throws. */
function catalogOver(lists: Record<string, string[] | Error>, now: () => number, dbPath?: string) {
  const asked: string[] = [];
  const catalog = new ProviderModelCatalog({
    now,
    ttlMs: 6 * 3_600_000,
    persist: dbPath ? createProviderModelCatalogStore(dbPath) : undefined,
    load: (isDue) => loadServedLists(Object.keys(lists), (seat) => ({
      listServedModels: async () => {
        asked.push(seat);
        const list = lists[seat]!;
        if (list instanceof Error) throw list;
        return list.map((id) => ({ id }));
      },
    }), isDue),
  });
  return { catalog, asked };
}

describe("the served catalog", () => {
  it("changes nothing for a seat whose list fails or is empty, and drops a model a good list no longer names", async () => {
    const lists: Record<string, string[] | Error> = { alpha: ["a-1", "a-2"], beta: ["b-1", "b-2"], gamma: ["g-1"] };
    const { catalog } = catalogOver(lists, () => 1_000);
    await catalog.refresh();

    lists["alpha"] = new Error("503");
    lists["beta"] = ["b-2"];
    lists["gamma"] = [];
    await catalog.refresh();

    expect(ids(catalog.getProviderModels("alpha"))).toEqual(["a-1", "a-2"]);
    expect(ids(catalog.getProviderModels("beta"))).toEqual(["b-2"]);
    expect(ids(catalog.getProviderModels("gamma"))).toEqual(["g-1"]);
  });

  it("reloads on the tick only the entries older than 6 h, and every one when asked", async () => {
    let now = 0;
    const { catalog, asked } = catalogOver({ alpha: ["a"], beta: ["b"] }, () => now);
    await catalog.refresh();
    asked.length = 0;

    now = 6 * 3_600_000;
    await catalog.refresh({ onlyDue: true });
    expect(asked).toEqual([]);

    now += 1;
    await catalog.refresh({ onlyDue: true });
    expect(asked).toEqual(["alpha", "beta"]);

    asked.length = 0;
    await catalog.refresh();
    expect(asked).toEqual(["alpha", "beta"]);
  });

  it("discards an unmarked snapshot, which mixed in names no account listed", async () => {
    const path = join(dir, "unioned");
    const store = createProviderModelCatalogStore(path);
    await store.save({ providers: { alpha: { models: [{ id: "feed-only" }], fetchedAt: 1 } } });
    const { catalog } = catalogOver({ alpha: ["a"] }, () => 2, path);
    await catalog.init();
    expect(catalog.getProviderModels("alpha")).toEqual([]);
  });

  it("keeps what a list said about a model across a restart", async () => {
    const path = join(dir, "served");
    const entry = { id: "a", type: "image", createdAt: 5_000, contextWindow: 10, maxOutput: 4, status: "deprecated" };
    const first = new ProviderModelCatalog({
      now: () => 1,
      ttlMs: 1,
      persist: createProviderModelCatalogStore(path),
      load: async () => [{ name: "alpha", models: [entry] }],
    });
    await first.refresh();
    const { catalog } = catalogOver({ alpha: ["a"] }, () => 2, path);
    await catalog.init();
    expect(catalog.getProviderModels("alpha")).toEqual([entry]);
  });
});

describe("listServedModels throws where listModels falls back", () => {
  const openai = new OpenAIProvider("test-key", "configured-model", "http://127.0.0.1:9/v1");

  it("answers with exactly what the account lists", async () => {
    answer(200, { data: [{ id: "z", created: 7, context_length: 100 }, { id: "a", type: "speech" }] });
    await expect(openai.listServedModels()).resolves.toMatchObject([
      { id: "z", createdAt: 7_000, contextWindow: 100 },
      { id: "a", type: "speech" },
    ]);
  });

  it.each([
    ["a refused request", 500, { error: "down" }],
    ["a body with no list", 200, { object: "error" }],
    ["entries with no id", 200, { data: [{ name: "x" }] }],
  ])("%s is a failure, never the configured model", async (_label, status, body) => {
    answer(status, body);
    await expect(openai.listServedModels()).rejects.toThrow();
    await expect(openai.listModels()).resolves.toEqual(["configured-model"]);
  });

  it("reads a bare array too", () => {
    expect(ids(parseModelList([{ id: "m" }]))).toEqual(["m"]);
  });

  it.each([
    ["missing", undefined],
    ["broken", "{ not json"],
    ["naming no model", JSON.stringify({ models: [] })],
  ])("a subscription models cache that is %s throws", async (label, content) => {
    const home = mkdtempSync(join(dir, "codex-"));
    if (content !== undefined) writeFileSync(join(home, "models_cache.json"), content);
    const seat = new OpenAIProvider({ mode: "chatgpt-subscription", authFile: join(home, "auth.json") }, "configured-model");
    await expect(seat.listServedModels(), label).rejects.toThrow();
  });

  it("a good subscription cache is the account's list, without the configured model", async () => {
    const home = mkdtempSync(join(dir, "codex-"));
    writeFileSync(join(home, "models_cache.json"), JSON.stringify({ models: [{ slug: "codex-a" }] }));
    const seat = new OpenAIProvider({ mode: "chatgpt-subscription", authFile: join(home, "auth.json") }, "configured-model");
    await expect(seat.listServedModels()).resolves.toEqual([{ id: "codex-a" }]);
  });

  it("reads every page of the Claude list, and treats zeros and the epoch as not stated", async () => {
    const claude = new ClaudeProvider("test-key");
    const second = {
      data: [{ id: "claude-old", created_at: "1970-01-01T00:00:00Z", max_tokens: 0, max_input_tokens: null, lifecycle: "deprecated" }],
      hasNextPage: () => false,
    };
    const first = {
      data: [{ id: "claude-new", created_at: "2026-01-01T00:00:00Z", max_tokens: 64, max_input_tokens: 200, lifecycle: "active" }],
      hasNextPage: () => true,
      getNextPage: async () => second,
    };
    (claude as unknown as { client: unknown }).client = { models: { list: async () => first } };
    await expect(claude.listServedModels()).resolves.toEqual([
      { id: "claude-new", createdAt: Date.parse("2026-01-01T00:00:00Z"), contextWindow: 200, maxOutput: 64 },
      { id: "claude-old", status: "deprecated" },
    ]);
  });

  it("gives Gemini ids without the models/ prefix", async () => {
    answer(200, { data: [{ id: "models/gemini-x" }] });
    await expect(new GeminiProvider("test-key").listServedModels()).resolves.toMatchObject([{ id: "gemini-x" }]);
  });
});

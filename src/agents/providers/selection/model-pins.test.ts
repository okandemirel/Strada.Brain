/**
 * A pinned seat runs its pinned model through every door that builds a
 * provider: what is asserted is the model each request names.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import { ProviderManager } from "../provider-manager.js";
import { buildProviderChain, createProvider } from "../provider-registry.js";
import { installModelPins, pinFor } from "./model-pins.js";

vi.mock("../../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop, getLogRingBuffer: () => [] };
});

const credentials = {
  opencode: { apiKey: fakeKey("sk-", "invented") },
  kimi: { apiKey: fakeKey("sk-", "other") },
};
const baseUrls = { opencode: "http://127.0.0.1:1/v1", kimi: "http://127.0.0.1:2/v1" };

let sent: string[];
let uninstall: () => void;

beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  sent = [];
  vi.stubGlobal("fetch", vi.fn(async (url: unknown, init?: { body?: unknown }) => {
    const { model } = JSON.parse(String(init?.body)) as { model: string };
    sent.push(model);
    if (String(url).startsWith(baseUrls.kimi)) {
      return new Response(JSON.stringify({ error: { message: "usage quota exceeded" } }), { status: 403 });
    }
    return new Response(JSON.stringify({
      choices: [{ index: 0, message: { role: "assistant", content: "ok" }, finish_reason: "stop" }],
      usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
    }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  uninstall = installModelPins([{ seat: "opencode", model: "pinned-model" }]);
});

afterEach(() => {
  uninstall();
  vi.unstubAllGlobals();
});

describe("MODEL_PINS", () => {
  it("is what a provider built for another model on the seat sends", async () => {
    await createProvider({ name: "opencode", apiKey: credentials.opencode.apiKey, baseUrl: baseUrls.opencode, model: "other-model" })
      .chat("s", [{ role: "user", content: "hi" }], []);
    expect(sent).toEqual(["pinned-model"]);
  });

  it("is what the seat sends when a chain falls back to it", async () => {
    const chain = buildProviderChain(["kimi", "opencode"], credentials, {
      baseUrls,
      models: { kimi: "kimi-model", opencode: "configured-model" },
    });
    await chain.chat("s", [{ role: "user", content: "hi" }], []);
    expect(sent).toEqual(["kimi-model", "pinned-model"]);
  });

  it("is what the manager says the seat runs", () => {
    const provider = createProvider({ name: "opencode", apiKey: credentials.opencode.apiKey, baseUrl: baseUrls.opencode });
    const manager = new ProviderManager(provider, credentials, { opencode: "configured-model" }, undefined, ["opencode"], baseUrls);
    expect(manager.getActiveInfo("chat").model).toBe("pinned-model");
  });

  it("keeps a request for one of a seat's pins, and leaves other seats alone", () => {
    uninstall();
    uninstall = installModelPins([{ seat: "opencode", model: "first" }, { seat: "opencode", model: "second" }]);
    expect([pinFor("opencode", "opencode/second"), pinFor("opencode", "third"), pinFor("kimi", "third")])
      .toEqual(["opencode/second", "first", undefined]);
  });
});

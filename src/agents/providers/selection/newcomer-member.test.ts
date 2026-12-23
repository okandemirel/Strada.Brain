import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createMockProvider } from "../../../test-helpers.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { QuotaExhaustedError } from "../../../common/fetch-with-retry.js";
import { FallbackChainProvider } from "../fallback-chain.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import type { IAIProvider } from "../provider.interface.js";
import { buildProviderChain } from "../provider-registry.js";
import { installModelBenches, rosterBenches } from "./chain-model-failure.js";
import { ModelRoster } from "./model-roster.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../../utils/logger.js", () => ({ getLogger: () => log, getLoggerSafe: () => log }));

const SEAT = "opencode";
const HOUR = 60 * 60 * 1000;

let roster: ModelRoster;
let now: number;
let stale: string[];
let uninstall: () => void;

beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  roster = new ModelRoster(":memory:");
  now = Date.now();
  stale = [];
  uninstall = installModelBenches(rosterBenches(roster, () => now, (seat) => stale.push(seat)));
});
afterEach(() => {
  uninstall();
  roster.close();
  vi.unstubAllGlobals();
});

interface Member extends IAIProvider {
  disableThinking?: boolean;
}

function member(chat: () => Promise<unknown>): Member {
  return { ...createMockProvider({ text: "configured answer" }), name: SEAT, chat: vi.fn(chat) } as unknown as Member;
}
const answers = (text: string) => async () => ({ text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } });
const fails = (error: Error) => async () => { throw error; };

/** A newcomer in front of the seat's configured model, on one seat. */
function oneSeat(newcomer: Member, incumbent: Member, options: ConstructorParameters<typeof FallbackChainProvider>[1] = {}) {
  return new FallbackChainProvider([newcomer, incumbent], {
    ...options,
    attemptMeta: [{ provider: SEAT, model: "new-model", newcomer: true }, { provider: SEAT, model: "own-model" }],
  });
}

const health = () => ProviderHealthRegistry.getInstance();
const benched = () => roster.benchedUntil(SEAT, "new-model", now);

describe("a substituted newcomer that fails", () => {
  it.each([
    ["a 403 quota", new Error("API error 403: usage quota exceeded"), 45 * 60 * 1000],
    ["a 429", new Error("API error 429: rate-limited"), 45 * 60 * 1000],
    ["a free-tier cap", new Error("FreeUsageLimitError: free usage limit reached"), 45 * 60 * 1000],
    ["a hard quota stop", new QuotaExhaustedError("opencode", 3 * HOUR, "usage quota exhausted"), 3 * HOUR],
    ["a model-scoped 403", new Error("API error 403: this model is not available on your plan"), 24 * HOUR],
    ["a 400 naming a tool schema", new Error("API error 400: invalid schema for tool file_read"), 24 * HOUR],
    ["an unknown model", new Error("API error 404: model new-model does not exist"), 7 * 24 * HOUR],
  ])("finishes the same call on the configured model after %s", async (_what, error, benchMs) => {
    const newcomer = member(fails(error));
    const incumbent = member(answers("configured answer"));

    const reply = await oneSeat(newcomer, incumbent).chat("sys", [], []);

    expect(reply.text).toBe("configured answer");
    expect(reply.servedBy).toEqual({ provider: SEAT, model: "own-model" });
    expect(health().isAvailable(SEAT)).toBe(true);
    expect(health().getEntry(SEAT)?.status ?? "healthy").toBe("healthy");
    expect(benched()).toBe(now + benchMs);
    await oneSeat(newcomer, incumbent).chat("sys", [], []);
    expect(newcomer.chat).toHaveBeenCalledTimes(1);
  });

  it("has its list read again only when the model is not served", async () => {
    await oneSeat(member(fails(new Error("API error 429: rate-limited"))), member(answers("a"))).chat("sys", [], []);
    expect(stale).toEqual([]);
    now += 2 * HOUR;
    await oneSeat(member(fails(new Error("ModelError: model not supported"))), member(answers("a"))).chat("sys", [], []);
    expect(stale).toEqual([SEAT]);
  });

  it("has the list read again when the seat's own model is not served either", async () => {
    const chain = new FallbackChainProvider([member(fails(new Error("API error 404: model own-model not found")))], {
      attemptMeta: [{ provider: SEAT, model: "own-model" }],
    });
    await expect(chain.chat("sys", [], [])).rejects.toThrow("not found");
    await expect(chain.chat("sys", [], [])).rejects.toThrow("not found");
    expect(stale).toEqual([SEAT]);
    now += HOUR;
    await expect(chain.chat("sys", [], [])).rejects.toThrow("not found");
    expect(stale).toEqual([SEAT, SEAT]);
  });

  it("is benched by the third empty or broken answer in a row, not the first", async () => {
    const incumbent = member(answers("a"));
    const broken = member(fails(new Error("API error 500: upstream")));
    const chain = oneSeat(broken, incumbent);
    await chain.chat("sys", [], []);
    await chain.chat("sys", [], []);
    expect(benched()).toBeUndefined();
    await chain.chat("sys", [], []);
    expect(benched()).toBe(now + HOUR);
    now += HOUR + 1;
    await chain.chat("sys", [], []);
    expect(benched()).toBe(now + 2 * HOUR);
  });

  it("starts its strikes over once it answers", async () => {
    const replies = [fails(new Error("API error 500")), fails(new Error("API error 500")), answers("fine"), fails(new Error("API error 500"))];
    const chain = oneSeat(member(async () => replies.shift()!()), member(answers("a")));
    for (let call = 0; call < 4; call++) await chain.chat("sys", [], []);
    expect(benched()).toBeUndefined();
  });

  it("neither records nor clears the configured model's failures", async () => {
    health().recordFailure(SEAT, "earlier");
    const before = { ...health().getEntry(SEAT)! };
    const responsive = vi.fn();
    const unresponsive = vi.fn();
    const hooks = { onModelResponsive: responsive, onModelUnresponsive: unresponsive };

    await oneSeat(member(answers("new")), member(answers("a")), hooks).chat("sys", [], []);

    expect(health().getEntry(SEAT)).toMatchObject({ consecutiveFailures: before.consecutiveFailures, status: before.status });
    expect(responsive).not.toHaveBeenCalled();
    expect(unresponsive).not.toHaveBeenCalled();
  });

  it("never counts toward demoting the global default when it stays silent", async () => {
    const unresponsive = vi.fn();
    const silent = member(() => new Promise(() => undefined));
    const chain = oneSeat(silent, member(answers("a")), { onModelUnresponsive: unresponsive, attemptTimeoutMs: 5 });
    await chain.chat("sys", [], []);
    expect(unresponsive).not.toHaveBeenCalled();
  });

  it("neither applies nor changes thinking suppression", async () => {
    health().disableThinking(SEAT);
    const newcomer = member(answers("new"));
    newcomer.disableThinking = false;
    for (let call = 0; call < 3; call++) await oneSeat(newcomer, member(answers("a"))).chat("sys", [], []);
    expect(newcomer.disableThinking).toBe(false);
    expect(health().isThinkingDisabled(SEAT)).toBe(true);
  });

  it("tells whoever holds the pick, for itself and for a configured member", async () => {
    const onMemberFailure = vi.fn();
    const down = fails(new Error("API error 500: upstream"));
    await oneSeat(member(down), member(down), { onMemberFailure }).chat("sys", [], []).catch(() => undefined);
    expect(onMemberFailure.mock.calls).toEqual([[SEAT, "new-model"], [SEAT, "own-model"]]);
  });
});

describe("a newcomer on a recovering seat", () => {
  async function recovering() {
    vi.useFakeTimers({ toFake: ["Date"] });
    health().recordOverloadedShort(SEAT, "API error 503");
    vi.setSystemTime(Date.now() + HOUR);
    expect(health().isRecovering(SEAT)).toBe(true);
  }
  afterEach(() => vi.useRealTimers());

  it("is asked only after the seat's configured model answered the probe", async () => {
    await recovering();
    const newcomer = member(answers("new"));
    const incumbent = member(answers("probe ok"));
    const reply = await oneSeat(newcomer, incumbent).chat("sys", [], []);
    expect(reply.text).toBe("new");
    expect(incumbent.chat).toHaveBeenCalledTimes(1);
    expect(newcomer.chat).toHaveBeenCalledTimes(1);
  });

  it("is not asked when the probe fails", async () => {
    await recovering();
    const newcomer = member(answers("new"));
    await expect(oneSeat(newcomer, member(fails(new Error("API error 503")))).chat("sys", [], [])).rejects.toThrow();
    expect(newcomer.chat).not.toHaveBeenCalled();
  });

  it("is not asked at all when the chain holds no configured model of that seat", async () => {
    await recovering();
    const newcomer = member(answers("new"));
    const other = { ...member(answers("other seat")), name: "deepseek" } as Member;
    const chain = new FallbackChainProvider([newcomer, other], {
      attemptMeta: [{ provider: SEAT, model: "new-model", newcomer: true }, { provider: "deepseek", model: "d" }],
    });
    expect((await chain.chat("sys", [], [])).text).toBe("other seat");
    expect(newcomer.chat).not.toHaveBeenCalled();
  });
});

describe("members built by the registry", () => {
  it("sends a subscription's picked model only for the member picked from its list", async () => {
    vi.stubEnv("OPENAI_MODEL", "gpt-pinned");
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init: { body: string }) => {
      asked.push((JSON.parse(init.body) as { model: string }).model);
      return new Response("refused", { status: 400 });
    }));
    const chain = buildProviderChain([], {
      openai: {
        openaiAuthMode: "chatgpt-subscription",
        openaiSubscriptionAccessToken: fakeKey("sk-", "test-subscription"),
        openaiSubscriptionAccountId: "account",
      },
    }, {
      members: [
        { seat: "openai", model: "gpt-listed", newcomer: true, accountListedModel: true },
        { seat: "openai", model: "gpt-own" },
      ],
    });

    await chain.chat("s", [{ role: "user", content: "hi" }], []).catch(() => undefined);

    expect(asked).toEqual(["gpt-listed", "gpt-pinned"]);
    vi.unstubAllEnvs();
  });

  it("asks one seat for two models, and a refused newcomer leaves the call to the configured one", async () => {
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init: { body: string }) => {
      const { model } = JSON.parse(init.body) as { model: string };
      asked.push(model);
      if (model === "new-model") return new Response('{"error":{"message":"usage quota exceeded"}}', { status: 403 });
      return new Response(JSON.stringify({ choices: [{ message: { content: "hi" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1 } }));
    }));
    const chain = buildProviderChain([], { deepseek: { apiKey: fakeKey("sk-", "test-newcomer") } }, {
      members: [{ seat: "deepseek", model: "new-model", newcomer: true }, { seat: "deepseek", model: "own-model" }],
    });

    const reply = await chain.chat("sys", [{ role: "user", content: "hi" }], []);

    expect(reply.text).toBe("hi");
    expect(asked).toEqual(["new-model", "own-model"]);
    expect(roster.benchedUntil("deepseek", "new-model", now)).toBeDefined();
    expect(health().isAvailable("deepseek")).toBe(true);
  });
});

/**
 * A request that carries an image, on a chain whose free head is blind and
 * whose only seeing member is a paid seat (task #125). The owner's decision:
 * the paid vision seat opens only when the request really carries an image,
 * and says so in one log line; text requests stay on the free head; and an
 * image the chain cannot show to the member answering is never dropped
 * silently.
 */
import { describe, it, expect, vi, beforeEach } from "vitest";
import { FallbackChainProvider } from "./fallback-chain.js";
import { createMockProvider } from "../../test-helpers.js";
import { ProviderHealthRegistry } from "./provider-health.js";
import type { IAIProvider, ConversationMessage } from "./provider.interface.js";

const loggerSpies = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../utils/logger.js", () => ({
  getLoggerSafe: () => loggerSpies,
  getLogger: () => loggerSpies,
}));

const REORDER = /^Request carries an image; vision-capable seats go ahead/;
const REMOVED = /^Image removed: the member answering cannot see it/;

function seat(name: string, vision: boolean, text: string): IAIProvider {
  const base = createMockProvider({ text });
  return { ...base, name, capabilities: { ...base.capabilities, vision } };
}

// Invented model ids; "-free" is what cost-model's isFreeSeat reads.
const META = [
  { provider: "opencode", model: "alpha-coder-free" },
  { provider: "opencode2", model: "gamma-pro" },
];

const IMAGE_TURN: ConversationMessage[] = [{
  role: "user",
  content: [
    { type: "text", text: "What is wrong in this screenshot?" },
    { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo=" } },
  ],
}] as ConversationMessage[];

const TEXT_TURN: ConversationMessage[] = [{ role: "user", content: "Make the visual polish pass on the menu." }];

function lines(spy: ReturnType<typeof vi.fn>, re: RegExp): unknown[][] {
  return spy.mock.calls.filter(([m]) => typeof m === "string" && re.test(m));
}

function sentTo(provider: IAIProvider): ConversationMessage[] {
  return (provider.chat as ReturnType<typeof vi.fn>).mock.calls[0]![1] as ConversationMessage[];
}

describe("FallbackChainProvider: an image on a chain where only the paid seat sees", () => {
  beforeEach(() => {
    ProviderHealthRegistry.resetInstance();
    for (const spy of Object.values(loggerSpies)) spy.mockClear();
  });

  it("sends the image to the paid vision seat, past the blind free head, and says so in one line", async () => {
    const free = seat("opencode", false, "blind answer");
    const paid = seat("opencode2", true, "seen answer");
    const chain = new FallbackChainProvider([free, paid], { attemptMeta: META });

    const result = await chain.chat("sys", IMAGE_TURN, []);

    expect(result.text).toBe("seen answer");
    expect(result.servedBy).toEqual({ provider: "opencode2", model: "gamma-pro" });
    expect(free.chat).not.toHaveBeenCalled();
    expect(sentTo(paid)).toBe(IMAGE_TURN);
    const reorder = lines(loggerSpies.info, REORDER);
    expect(reorder).toHaveLength(1);
    expect(reorder[0]![1]).toEqual({
      seeing: [{ provider: "opencode2", model: "gamma-pro", paid: true }],
      skipped: ["opencode"],
    });
    expect(lines(loggerSpies.warn, REMOVED)).toHaveLength(0);
  });

  it("keeps a text request on the free head, even one the matcher would tag 'vision'", async () => {
    const free = seat("opencode", false, "free answer");
    const paid = seat("opencode2", true, "paid answer");
    const chain = new FallbackChainProvider([free, paid], { attemptMeta: META });

    const result = await chain.chat("sys", TEXT_TURN, []);

    expect(result.text).toBe("free answer");
    expect(paid.chat).not.toHaveBeenCalled();
    expect(lines(loggerSpies.info, REORDER)).toHaveLength(0);
  });

  it("writes no reorder line when the head already sees", async () => {
    const seeingHead = seat("opencode", true, "seen answer");
    const blind = seat("opencode2", false, "unused");
    const chain = new FallbackChainProvider([seeingHead, blind], { attemptMeta: META });

    await chain.chat("sys", IMAGE_TURN, []);

    expect(blind.chat).not.toHaveBeenCalled();
    expect(lines(loggerSpies.info, REORDER)).toHaveLength(0);
  });

  it("falls back to the blind seat when the vision seat fails, and warns that the image was removed", async () => {
    const free = seat("opencode", false, "blind answer");
    const paid = seat("opencode2", true, "unused");
    (paid.chat as ReturnType<typeof vi.fn>).mockRejectedValue(new Error("API down"));
    const chain = new FallbackChainProvider([free, paid], { attemptMeta: META });

    const result = await chain.chat("sys", IMAGE_TURN, []);

    expect(result.text).toBe("blind answer");
    expect(sentTo(free)).toEqual([{ role: "user", content: "What is wrong in this screenshot?" }]);
    const removed = lines(loggerSpies.warn, REMOVED);
    expect(removed).toHaveLength(1);
    expect(removed[0]![1]).toEqual({ provider: "opencode", model: "alpha-coder-free", imagesRemoved: 1 });
  });

  it("warns that the image was removed when no member of the chain can see", async () => {
    const a = seat("opencode", false, "blind answer");
    const b = seat("opencode2", false, "unused");
    const chain = new FallbackChainProvider([a, b], { attemptMeta: META });

    await chain.chat("sys", IMAGE_TURN, []);

    expect(lines(loggerSpies.info, REORDER)).toHaveLength(0);
    expect(lines(loggerSpies.warn, REMOVED)).toHaveLength(1);
  });

  it("asks the blind members in their own order once the vision seat is out", async () => {
    const health = ProviderHealthRegistry.getInstance();
    const freeA = seat("opencode", false, "first blind");
    const freeB = seat("opencode3", false, "second blind");
    const paid = seat("opencode2", true, "unused");
    health.recordQuotaExhausted("opencode2", "usage quota exhausted");
    const chain = new FallbackChainProvider([freeA, freeB, paid]);

    const result = await chain.chat("sys", IMAGE_TURN, []);

    expect(result.text).toBe("first blind");
    expect(freeB.chat).not.toHaveBeenCalled();
    expect(paid.chat).not.toHaveBeenCalled();
    expect(lines(loggerSpies.warn, REMOVED)).toHaveLength(1);
    // The benched paid seat is not announced as opened: the loop never asks it.
    expect(lines(loggerSpies.info, REORDER)).toHaveLength(0);
  });
});

import { afterEach, describe, expect, it, vi } from "vitest";
import { fakeKey } from "../../../tests/helpers/fake-key.js";
import { probeSeats } from "./probe-seats.js";

vi.mock("../../../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log };
});

describe("probing a ChatGPT subscription seat", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.unstubAllEnvs();
  });

  it("asks for the model being probed, not the seat's pinned one", async () => {
    vi.stubEnv("OPENAI_MODEL", "gpt-pinned");
    const asked: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (_url: string, init: { body: string }) => {
      asked.push((JSON.parse(init.body) as { model: string }).model);
      return new Response("refused", { status: 400 });
    }));
    const seats = probeSeats(
      { listAvailable: () => [], allowsProvider: () => true },
      {
        openai: {
          openaiAuthMode: "chatgpt-subscription",
          openaiSubscriptionAccessToken: fakeKey("sk-", "test-subscription"),
          openaiSubscriptionAccountId: "account",
        },
      },
      {},
    );

    await seats.create("openai", "gpt-listed")!.chat("s", [{ role: "user", content: "hi" }], []).catch(() => undefined);

    expect(asked[0]).toBe("gpt-listed");
  });
});

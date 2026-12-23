import { beforeAll, describe, expect, it, vi } from "vitest";
import { CommandHandler } from "./command-handler.js";
import { MessageRouter } from "./message-router.js";
import { createLogger } from "../utils/logger.js";

/**
 * Measured 2026-09-02 19:23: with MULTI_AGENT_ENABLED the CLI channel is
 * wired to the multi-agent handler, which never called the router, so
 * "kampanya devam" became an ordinary task. preRoute is the shared front
 * every inbound path must run first.
 */
describe("MessageRouter.preRoute", () => {
  beforeAll(() => {
    createLogger("error", "/tmp/strada-message-router-preroute-test.log");
  });

  function routerWith(campaignHandled: boolean, recovered = false) {
    const router = Object.create(MessageRouter.prototype) as MessageRouter;
    const tryHandleIncoming = vi.fn(async () => campaignHandled);
    (router as unknown as { campaignManager: unknown }).campaignManager = { tryHandleIncoming, followRequester: vi.fn() };
    const tryHandleImplicitRecovery = vi.fn(async () => recovered);
    (router as unknown as { commandHandler: unknown }).commandHandler = { tryHandleImplicitRecovery };
    const route = vi.fn(async () => {});
    (router as unknown as { route: unknown }).route = route;
    return { router, tryHandleIncoming, tryHandleImplicitRecovery, route };
  }

  it("consumes a campaign revive so it never becomes a task", async () => {
    const { router, tryHandleIncoming } = routerWith(true);
    const consumed = await router.preRoute({ chatId: "cli-local", text: "kampanya devam", channelType: "cli", userId: "u" } as never);
    expect(consumed).toBe(true);
    expect(tryHandleIncoming).toHaveBeenCalledTimes(1);
  });

  it("routes slash commands through the router", async () => {
    const { router, route } = routerWith(false);
    const consumed = await router.preRoute({ chatId: "c", text: "/status", channelType: "cli", userId: "u" } as never);
    expect(consumed).toBe(true);
    expect(route).toHaveBeenCalledTimes(1);
  });

  it("resumes a pending checkpoint on a recovery intent instead of letting it become a task", async () => {
    // The multi-agent handler calls only preRoute: "tekrar dene" after a
    // budget stop was never probed and became a new ordinary task there.
    const { router, tryHandleImplicitRecovery, route } = routerWith(false, true);
    const consumed = await router.preRoute({ chatId: "c", text: "tekrar dene", channelType: "cli", userId: "u" } as never);
    expect(consumed).toBe(true);
    expect(tryHandleImplicitRecovery).toHaveBeenCalledWith("c", "tekrar dene", "u", "cli");
    expect(route).not.toHaveBeenCalled();
  });

  it("lets an ordinary message fall through", async () => {
    const { router, route } = routerWith(false);
    const consumed = await router.preRoute({ chatId: "c", text: "add a CSV export to the invoice page", channelType: "cli", userId: "u" } as never);
    expect(consumed).toBe(false);
    expect(route).not.toHaveBeenCalled();
  });

  it("never probes a message with an attachment: it is more than 'go on'", async () => {
    const { router, tryHandleImplicitRecovery } = routerWith(false, true);
    const consumed = await router.preRoute({
      chatId: "c", text: "continue", channelType: "cli", userId: "u",
      attachments: [{ type: "image", name: "mock.png" }],
    } as never);
    expect(consumed).toBe(false);
    expect(tryHandleImplicitRecovery).not.toHaveBeenCalled();
  });
});

// The same through the real router: nothing may be queued beside the task it was meant to stop.
describe("a stop request reaches the running task", () => {
  it.each(["iptal et görevi", "iptal et bunu", "cancel it thanks", "cancel it, thank you"])(
    "%j cancels it and submits nothing",
    async (text) => {
      createLogger("error", "/tmp/strada-message-router-preroute-test.log");
      const cancel = vi.fn(() => true);
      const submit = vi.fn();
      const tasks = {
        listTasks: () => [{ id: "task_live", chatId: "c", status: "executing", userId: "u" }],
        listActiveTasks: () => [],
        cancel,
        submit,
      };
      const channel = { sendText: vi.fn(async () => {}), sendMarkdown: vi.fn(async () => {}) };
      const handler = new CommandHandler(tasks as never, channel as never);
      const router = new MessageRouter(tasks as never, handler, channel as never, [], { burstWindowMs: 1, maxBurstMessages: 1 });

      await router.route({ chatId: "c", text, channelType: "cli", userId: "u" } as never);

      expect(cancel).toHaveBeenCalledWith("task_live", { reason: "user" });
      expect(submit).not.toHaveBeenCalled();
    },
  );
});

/**
 * "Reply here with your answer and the work continues": the reply must carry
 * the request, the question and the answer, not start over knowing none of it.
 */
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";
import { createLogger } from "../utils/logger.js";
import type { BackgroundExecutor } from "./background-executor.js";
import type { CommandHandler } from "./command-handler.js";
import { MessageRouter } from "./message-router.js";
import { QUESTION_NOTICE } from "./pending-question.js";
import { TaskManager } from "./task-manager.js";
import { TaskStorage } from "./task-storage.js";
import { getTaskConversationKey, type Task } from "./types.js";

describe("a reply to a task that asked a question", () => {
  let dir: string;
  let storage: TaskStorage;
  let tasks: TaskManager;
  let router: MessageRouter;

  beforeEach(() => {
    createLogger("error", join(tmpdir(), "strada-message-router-answer.log"));
    dir = mkdtempSync(join(tmpdir(), "router-answer-"));
    storage = new TaskStorage(join(dir, "tasks.db"));
    storage.initialize();
    tasks = new TaskManager(storage, { enqueue: () => {} } as unknown as BackgroundExecutor);
    const commands = { handle: async () => {}, tryHandleImplicitRecovery: async () => false } as unknown as CommandHandler;
    router = new MessageRouter(tasks, commands, undefined, [], { burstWindowMs: 60_000 });
  });

  afterEach(() => {
    router.dispose();
    storage.close();
    rmSync(dir, { recursive: true, force: true });
  });

  /** The task a message from this person submits, once its burst window has closed. */
  async function say(text: string, chatId = "socket-2", who = "profile-1"): Promise<Task> {
    const msg: IncomingMessage = { channelType: "web", chatId, userId: who, conversationId: who, text, timestamp: new Date() };
    let submitted: Task | undefined;
    tasks.once("task:created", (task: Task) => { submitted = task; });
    await router.route(msg);
    await (router as unknown as { flushPendingChat(key: string): Promise<void> }).flushPendingChat(
      getTaskConversationKey(chatId, "web", who),
    );
    return submitted!;
  }

  function running(prompt = "Build the orchard game", campaignId?: string): Task {
    return tasks.submit("socket-1", "web", prompt, { userId: "profile-1", conversationId: "profile-1", campaignId });
  }

  function ask(task: Task): Task {
    tasks.block(task.id, "Seeds or seasons?\n\n1. Seeds\n2. Seasons");
    tasks.appendTaskNotice(task.id, QUESTION_NOTICE);
    return task;
  }

  /** A task that stopped on a question, asked on an earlier socket. */
  function asked(campaignId?: string): Task {
    return ask(running(undefined, campaignId));
  }

  it("continues that task with the request, the question and the answer", async () => {
    const question = asked();

    const next = await say("the second one");

    expect(next.parentId).toBe(question.id);
    expect(next.chatId).toBe("socket-2");
    for (const part of ["Build the orchard game", "Seeds or seasons?", "2. Seasons", "the second one"]) {
      expect(next.prompt).toContain(part);
    }
  });

  it("answers once: the message after it is a request of its own", async () => {
    asked();
    await say("the second one");

    const next = await say("now add a scoreboard");

    expect(next.prompt).toBe("now add a scoreboard");
    expect(next.parentId).toBeUndefined();
  });

  it("reaches the question when a follow-up was sent while the run was still working", async () => {
    const first = running();
    const followUp = running("also make the trees blue");
    ask(first);
    tasks.block(followUp.id, "Transient failure — boom. Auto-retry 1/10 in ~30s.");

    expect((await say("the second one")).parentId).toBe(first.id);
  });

  it("reaches the question when a campaign sprint was submitted after it", async () => {
    const question = asked();
    running("sprint 2 of the orchard campaign", "campaign-1");

    expect((await say("the second one")).parentId).toBe(question.id);
  });

  it("answers the newest question, and does not then dig up an older one", async () => {
    const older = running("Build the pond");
    const newer = running("Build the barn");
    ask(older);
    await new Promise((r) => setTimeout(r, 5));
    ask(newer);

    expect((await say("the second one")).parentId).toBe(newer.id);
    expect((await say("now add a scoreboard")).parentId).toBeUndefined();
  });

  it.each([
    ["another person's message", () => { asked(); }, "profile-2"],
    ["a campaign's sprint", () => { asked("campaign-1"); }, "profile-1"],
    ["an ordinary block", () => {
      const task = tasks.submit("socket-1", "web", "Build it", { userId: "profile-1", conversationId: "profile-1" });
      tasks.block(task.id, "Transient failure — boom. Auto-retry 1/10 in ~30s.");
    }, "profile-1"],
  ])("is not read into %s", async (_name, arrange, who) => {
    arrange();

    const next = await say("the second one", "socket-2", who);

    expect(next.prompt).toBe("the second one");
  });
});

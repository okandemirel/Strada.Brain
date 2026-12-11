import { describe, it, expect, vi, beforeEach, afterEach, beforeAll } from "vitest";
import { createLogger } from "../../../utils/logger.js";
import { SlackChannel } from "../app.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";

// Initialize logger before any tests run
beforeAll(() => {
  createLogger("error", "/dev/null");
});

// Mock logger first (before any imports)
vi.mock("../../utils/logger.js", () => ({
  getLoggerSafe: () => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }),
  getLogger: () => ({
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
  }),
}));

// Mock commands module (it also uses logger)
vi.mock("../commands.js", () => ({
  registerSlashCommands: vi.fn(),
}));

// Mock @slack/bolt — use regular function (not arrow) so `new App(...)` works
vi.mock("@slack/bolt", () => ({
  App: vi.fn().mockImplementation(function () {
    return {
      start: vi.fn().mockResolvedValue(undefined),
      message: vi.fn(),
      action: vi.fn(),
      event: vi.fn(),
      error: vi.fn(),
      command: vi.fn(),
      client: {
        auth: {
          test: vi.fn().mockResolvedValue({ user_id: "U123" }),
        },
        chat: {
          postMessage: vi.fn().mockResolvedValue({ ts: "1234567890.123456" }),
          postEphemeral: vi.fn().mockResolvedValue({}),
          update: vi.fn().mockResolvedValue({}),
        },
        views: {
          open: vi.fn().mockResolvedValue({}),
        },
        files: {
          uploadV2: vi.fn().mockResolvedValue({}),
        },
      },
    };
  }),
  directMention: vi.fn().mockReturnValue("directMention"),
}));

// Mock media-processor — downloadMedia returns data by default; bypass security validation
const mockDownloadMedia = vi.fn().mockResolvedValue({
  data: Buffer.from([0x89, 0x50, 0x4e, 0x47]),
  mimeType: "image/png",
  size: 4,
});
vi.mock("../../../utils/media-processor.js", () => ({
  downloadMedia: (...args: unknown[]) => mockDownloadMedia(...args),
  mimeToAttachmentType: (mime: string | undefined | null) => {
    if (!mime) return "document";
    if (mime.startsWith("image/")) return "image";
    if (mime.startsWith("video/")) return "video";
    if (mime.startsWith("audio/")) return "audio";
    return "document";
  },
  validateMediaAttachment: () => ({ valid: true }),
  validateMagicBytes: () => true,
}));

describe("SlackChannel", () => {
  let channel: SlackChannel;
  const mockConfig = {
    botToken: fakeKey("xoxb-", "test-token"),
    signingSecret: "test-secret",
    appToken: "xapp-test-token",
    socketMode: true,
  };

  beforeEach(() => {
    channel = new SlackChannel(mockConfig);
  });

  afterEach(async () => {
    if (channel) {
      await channel.disconnect();
    }
    vi.clearAllMocks();
  });

  describe("constructor", () => {
    it("should create channel with config", () => {
      expect(channel.name).toBe("slack");
    });
  });

  describe("connect", () => {
    it("should connect successfully", async () => {
      await expect(channel.connect()).resolves.not.toThrow();
      expect(channel.isHealthy()).toBe(true);
    });

    it("should handle connection errors", async () => {
      const { App } = await import("@slack/bolt");
      vi.mocked(App).mockImplementationOnce(function () {
        throw new Error("Connection failed");
      });

      const badChannel = new SlackChannel(mockConfig);
      await expect(badChannel.connect()).rejects.toThrow("Connection failed");
    });
  });

  describe("disconnect", () => {
    it("should disconnect cleanly", async () => {
      await channel.connect();
      await expect(channel.disconnect()).resolves.not.toThrow();
      expect(channel.isHealthy()).toBe(false);
    });

    it("should handle disconnect without connection", async () => {
      await expect(channel.disconnect()).resolves.not.toThrow();
    });
  });

  describe("onMessage", () => {
    it("should register message handler", () => {
      const handler = vi.fn();
      channel.onMessage(handler);
      // Handler is stored internally, can't directly test
      expect(channel).toBeDefined();
    });
  });

  describe("sendText", () => {
    it("should throw if not connected", async () => {
      await expect(channel.sendText("C123", "Hello")).rejects.toThrow(
        "Slack client not initialized"
      );
    });

    it("should send text message when connected", async () => {
      await channel.connect();
      await expect(channel.sendText("C123", "Hello")).resolves.not.toThrow();
    });

    it("should truncate long messages", async () => {
      await channel.connect();
      const longText = "x".repeat(50000);
      await expect(channel.sendText("C123", longText)).resolves.not.toThrow();
    });
  });

  describe("sendMarkdown", () => {
    it("should throw if not connected", async () => {
      await expect(channel.sendMarkdown("C123", "**bold**")).rejects.toThrow(
        "Slack client not initialized"
      );
    });

    it("should send markdown message when connected", async () => {
      await channel.connect();
      await expect(channel.sendMarkdown("C123", "**bold**")).resolves.not.toThrow();
    });
  });

  describe("sendBlockMessage", () => {
    it("should throw if not connected", async () => {
      await expect(
        channel.sendBlockMessage("C123", [{ type: "divider" }])
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should send block message when connected", async () => {
      await channel.connect();
      await expect(
        channel.sendBlockMessage("C123", [{ type: "divider" }])
      ).resolves.not.toThrow();
    });
  });

  describe("sendEphemeral", () => {
    it("should throw if not connected", async () => {
      await expect(
        channel.sendEphemeral("C123", "U123", "Private message")
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should send ephemeral message when connected", async () => {
      await channel.connect();
      await expect(
        channel.sendEphemeral("C123", "U123", "Private message")
      ).resolves.not.toThrow();
    });
  });

  describe("sendThreadReply", () => {
    it("should throw if not connected", async () => {
      await expect(
        channel.sendThreadReply("C123", "1234567890.123456", "Reply")
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should send thread reply when connected", async () => {
      await channel.connect();
      await expect(
        channel.sendThreadReply("C123", "1234567890.123456", "Reply")
      ).resolves.not.toThrow();
    });
  });

  describe("sendTypingIndicator", () => {
    it("should send typing indicator", async () => {
      await channel.connect();
      await expect(channel.sendTypingIndicator("C123")).resolves.not.toThrow();
    });
  });

  describe("openModal", () => {
    it("should throw if not connected", async () => {
      await expect(
        channel.openModal("trigger_123", {
          type: "modal",
          callback_id: "test",
          title: { type: "plain_text", text: "Test" },
          blocks: [],
        })
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should open modal when connected", async () => {
      await channel.connect();
      await expect(
        channel.openModal("trigger_123", {
          type: "modal",
          callback_id: "test",
          title: { type: "plain_text", text: "Test" },
          blocks: [],
        })
      ).resolves.not.toThrow();
    });
  });

  describe("uploadFile", () => {
    it("should throw if not connected", async () => {
      const buffer = Buffer.from("test");
      await expect(
        channel.uploadFile("C123", buffer, "test.txt")
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should upload file when connected", async () => {
      await channel.connect();
      const buffer = Buffer.from("test content");
      await expect(
        channel.uploadFile("C123", buffer, "test.txt")
      ).resolves.not.toThrow();
    });
  });

  describe("streaming messages", () => {
    it("should start streaming message", async () => {
      await channel.connect();
      const streamId = await channel.startStreamingMessage("C123");
      expect(typeof streamId).toBe("string");
      expect(streamId).toContain("stream_");
    });

    it("should throw when starting stream if not connected", async () => {
      await expect(channel.startStreamingMessage("C123")).rejects.toThrow(
        "Slack client not initialized"
      );
    });

    it("should update streaming message", async () => {
      await channel.connect();
      const streamId = await channel.startStreamingMessage("C123");
      await expect(
        channel.updateStreamingMessage("C123", streamId, "Updated text")
      ).resolves.not.toThrow();
    });

    it("should finalize streaming message", async () => {
      await channel.connect();
      const streamId = await channel.startStreamingMessage("C123");
      await expect(
        channel.finalizeStreamingMessage("C123", streamId, "Final text")
      ).resolves.not.toThrow();
    });

    it("cleans up and keeps posting chunks when a thread post fails (L6)", async () => {
      await channel.connect();
      const streamId = await channel.startStreamingMessage("C123");

      const internal = channel as any;
      const postMessage = internal.app.client.chat.postMessage;
      // startStreamingMessage already consumed one postMessage (the "Thinking" message).
      postMessage.mockReset();
      postMessage.mockRejectedValue(new Error("slack rate limited"));

      // Long enough that splitLongText (2900) yields several chunks → the thread loop
      // runs multiple times.
      const longText = "A".repeat(3000) + "\n\n" + "B".repeat(3000) + "\n\n" + "C".repeat(3000);

      await expect(
        channel.finalizeStreamingMessage("C123", streamId, longText),
      ).resolves.not.toThrow();

      // TEETH 1 (leak): finally deletes the entry even when a post fails.
      expect(internal.streamingMessages.has(streamId)).toBe(false);
      // TEETH 2 (dropped chunks): the loop continues past the first failing post
      // (pre-fix it aborted after exactly one attempt).
      expect(postMessage.mock.calls.length).toBeGreaterThan(1);
    });
  });

  describe("oversized text splitting", () => {
    it("splits oversized text into multiple postMessage calls instead of truncating", async () => {
      await channel.connect();
      const internal = channel as any;
      const postMessage = internal.app.client.chat.postMessage;
      postMessage.mockClear();

      // Two newline-separated lines, each well over the per-message limit, force
      // multiple chunks via chunkText.
      const longText = "A".repeat(39000) + "\n" + "B".repeat(39000);

      await internal.processQueuedMessage({
        id: "m1",
        type: "text",
        priority: 5,
        channelId: "C123",
        content: longText,
        retries: 0,
        resolve: vi.fn(),
        reject: vi.fn(),
      });

      // TEETH: pre-fix this truncated to one message; now every chunk is sent.
      expect(postMessage.mock.calls.length).toBeGreaterThan(1);
      const sentTexts: string[] = postMessage.mock.calls.map((c: any[]) => c[0].text);
      // No chunk carries the truncation marker; the tail is preserved.
      for (const t of sentTexts) {
        expect(t).not.toContain("...(truncated)");
        expect(t.length).toBeLessThanOrEqual(39000);
      }
      // The second line's content is present in some chunk (tail not dropped).
      expect(sentTexts.some((t) => t.includes("B"))).toBe(true);
    });
  });

  describe("requestConfirmation", () => {
    // A click counts only from someone this channel takes messages from.
    beforeEach(() => {
      channel = new SlackChannel({ ...mockConfig, allowedWorkspaces: ["T123"], allowedUserIds: ["U123", "U999"] });
    });

    it("should throw if not connected", async () => {
      await expect(
        channel.requestConfirmation({
          chatId: "C123",
          question: "Confirm?",
          options: ["Yes", "No"],
        })
      ).rejects.toThrow("Slack client not initialized");
    });

    it("should send confirmation request when connected", async () => {
      await channel.connect();
      
      // Start the confirmation request - it will eventually timeout
      // since no button is pressed, but we verify it starts without error
      const promise = channel.requestConfirmation({
        chatId: "C123",
        question: "Confirm?",
        options: ["Yes", "No"],
      });

      // Verify it returns a promise (doesn't throw synchronously)
      expect(promise).toBeInstanceOf(Promise);
      
      // Attach a catch handler to prevent unhandled rejection warning
      // The promise will be rejected by disconnect() in afterEach
      promise.catch(() => {});
    });

    it("binds confirmation buttons to the original requester when userId is provided", async () => {
      await channel.connect();

      const promise = channel.requestConfirmation({
        chatId: "C123",
        userId: "U123",
        question: "Confirm?",
        options: ["Yes", "No"],
      });
      const guardedPromise = promise.catch((error) => error);
      await new Promise((resolve) => setTimeout(resolve, 25));
      expect(
        (channel as unknown as {
          pendingConfirmations: Map<string, unknown>;
        }).pendingConfirmations.size,
      ).toBe(1);

      const app = (channel as unknown as {
        app: {
          action: ReturnType<typeof vi.fn>;
          client: {
            chat: {
              postEphemeral: ReturnType<typeof vi.fn>;
            };
          };
        };
        pendingConfirmations: Map<string, unknown>;
      }).app;
      const actionHandler = app.action.mock.calls[0]?.[1] as ((payload: unknown) => Promise<void>) | undefined;
      const [confirmId] = Array.from(
        (channel as unknown as {
          pendingConfirmations: Map<string, unknown>;
        }).pendingConfirmations.keys(),
      );

      expect(actionHandler).toBeDefined();

      await actionHandler!({
        ack: vi.fn().mockResolvedValue(undefined),
        body: {
          channel: { id: "C123" },
          user: { id: "U999", team_id: "T123" },
          message: { ts: "1234567890.123456" },
        },
        action: {
          action_id: `${confirmId}_opt0`,
          value: "Yes",
        },
      });

      expect(app.client.chat.postEphemeral).toHaveBeenCalledWith({
        channel: "C123",
        user: "U999",
        text: "Only the original requester can respond to this confirmation.",
      });
      expect(
        (channel as unknown as {
          pendingConfirmations: Map<string, unknown>;
        }).pendingConfirmations.has(confirmId!),
      ).toBe(true);

      await channel.disconnect();
      await expect(guardedPromise).resolves.toBeInstanceOf(Error);
    });

    it("resolves with the exact option label the user selected (honors req.options)", async () => {
      await channel.connect();

      const promise = channel.requestConfirmation({
        chatId: "C123",
        userId: "U123",
        question: "Pick one",
        options: ["Modify", "Reject"],
      });
      await new Promise((resolve) => setTimeout(resolve, 25));

      const app = (channel as unknown as {
        app: { action: ReturnType<typeof vi.fn> };
        pendingConfirmations: Map<string, unknown>;
      }).app;
      const actionHandler = app.action.mock.calls[0]?.[1] as
        | ((payload: unknown) => Promise<void>)
        | undefined;
      const [confirmId] = Array.from(
        (channel as unknown as {
          pendingConfirmations: Map<string, unknown>;
        }).pendingConfirmations.keys(),
      );

      // Second option ("Reject") => index 1 => action_id suffix `_opt1`, value = label.
      await actionHandler!({
        ack: vi.fn().mockResolvedValue(undefined),
        body: {
          channel: { id: "C123" },
          user: { id: "U123", team_id: "T123" },
          message: { ts: "1234567890.123456" },
        },
        action: {
          action_id: `${confirmId}_opt1`,
          value: "Reject",
        },
      });

      // TEETH: pre-fix this resolved "deny" (never matching the caller's "Reject").
      await expect(promise).resolves.toBe("Reject");
    });

    it("CHN-7: a click naming no option is ignored, never read as the first option", async () => {
      await channel.connect();

      const promise = channel.requestConfirmation({
        chatId: "C123",
        userId: "U123",
        question: "Approve the write?",
        options: ["Approve", "Deny"],
      });
      const guarded = promise.catch((error: unknown) => error);
      await new Promise((resolve) => setTimeout(resolve, 25));

      const internal = channel as unknown as {
        app: { action: ReturnType<typeof vi.fn> };
        pendingConfirmations: Map<string, unknown>;
      };
      const actionHandler = internal.app.action.mock.calls[0]?.[1] as (payload: unknown) => Promise<void>;
      const [confirmId] = Array.from(internal.pendingConfirmations.keys());

      await actionHandler({
        ack: vi.fn().mockResolvedValue(undefined),
        body: { channel: { id: "C123" }, user: { id: "U123", team_id: "T123" }, message: { ts: "1.1" } },
        action: { action_id: `${confirmId}_opt7`, value: "something else" },
      });

      // Still pending: the malformed click answered nothing.
      expect(internal.pendingConfirmations.has(confirmId!)).toBe(true);
      await channel.disconnect();
      await expect(guarded).resolves.toBeInstanceOf(Error);
    });

    it("refuses a click from outside the allowlists, even on a prompt that pins no requester", async () => {
      await channel.connect();

      const promise = channel.requestConfirmation({
        chatId: "C123",
        question: "Run the shell command?",
        options: ["Yes", "No"],
      });
      await new Promise((resolve) => setTimeout(resolve, 25));

      const internal = channel as unknown as {
        app: { action: ReturnType<typeof vi.fn>; client: { chat: { postEphemeral: ReturnType<typeof vi.fn> } } };
        pendingConfirmations: Map<string, unknown>;
      };
      const actionHandler = internal.app.action.mock.calls[0]?.[1] as (payload: unknown) => Promise<void>;
      const [confirmId] = Array.from(internal.pendingConfirmations.keys());
      const click = (user: { id: string; team_id: string }) =>
        actionHandler({
          ack: vi.fn().mockResolvedValue(undefined),
          body: { channel: { id: "C123" }, user, team: { id: "T123" }, message: { ts: "1.1" } },
          action: { action_id: `${confirmId}_opt0`, value: "Yes" },
        });

      // A channel member nobody allowlisted, then an allowlisted id whose own
      // workspace is not allowed (a Slack Connect channel): neither answers.
      await click({ id: "U-stranger", team_id: "T123" });
      await click({ id: "U123", team_id: "T-other" });
      expect(internal.pendingConfirmations.has(confirmId!)).toBe(true);
      expect(internal.app.client.chat.postEphemeral).toHaveBeenCalledWith({
        channel: "C123",
        user: "U-stranger",
        text: "You are not authorized to use Strada Brain.",
      });
      expect(internal.app.client.chat.postEphemeral).toHaveBeenCalledWith({
        channel: "C123",
        user: "U123",
        text: "This workspace is not authorized to use Strada Brain.",
      });

      await click({ id: "U123", team_id: "T123" });
      await expect(promise).resolves.toBe("Yes");
    });

    it("clears the timeout timer when the confirmation is answered (no leak)", async () => {
      await channel.connect();

      const promise = channel.requestConfirmation({
        chatId: "C123",
        userId: "U123",
        question: "Confirm?",
        options: ["Yes", "No"],
      });
      await new Promise((resolve) => setTimeout(resolve, 25));

      const internal = channel as unknown as {
        app: { action: ReturnType<typeof vi.fn> };
        pendingConfirmations: Map<string, { timeout?: ReturnType<typeof setTimeout> }>;
      };
      const [confirmId, pending] = Array.from(internal.pendingConfirmations.entries())[0]!;
      expect(pending.timeout).toBeDefined();
      const clearSpy = vi.spyOn(globalThis, "clearTimeout");

      const actionHandler = internal.app.action.mock.calls[0]?.[1] as (
        payload: unknown,
      ) => Promise<void>;
      await actionHandler({
        ack: vi.fn().mockResolvedValue(undefined),
        body: {
          channel: { id: "C123" },
          user: { id: "U123", team_id: "T123" },
          message: { ts: "1234567890.123456" },
        },
        action: { action_id: `${confirmId}_opt0`, value: "Yes" },
      });

      expect(clearSpy).toHaveBeenCalledWith(pending.timeout);
      await expect(promise).resolves.toBe("Yes");
      clearSpy.mockRestore();
    });
  });

  describe("isHealthy", () => {
    it("should return false when not connected", () => {
      expect(channel.isHealthy()).toBe(false);
    });

    it("should return true when connected", async () => {
      await channel.connect();
      expect(channel.isHealthy()).toBe(true);
    });

    it("should return false after disconnect", async () => {
      await channel.connect();
      await channel.disconnect();
      expect(channel.isHealthy()).toBe(false);
    });
  });

  // Plan 2.11 (audit 12F3/D60): a Slack thread is its own conversation —
  // conversationId = threadTs ?? channelId, chatId is thread-scoped, and every
  // reply to that chat id carries the thread_ts.
  describe("threads (2.11)", () => {
    it("treats two threads in one channel as two conversations and replies inside each thread", async () => {
      const threaded = new SlackChannel({ ...mockConfig, allowedWorkspaces: ["T1"], allowedUserIds: ["U1"] });
      await threaded.connect();
      const received: Array<{ chatId: string; conversationId?: string; replyTo?: string }> = [];
      threaded.onMessage(async (msg) => {
        received.push({ chatId: msg.chatId, conversationId: msg.conversationId, replyTo: msg.replyTo });
      });
      const internal = threaded as unknown as {
        handleIncomingMessage: (message: Record<string, unknown>, say: ReturnType<typeof vi.fn>) => Promise<void>;
        processMessageQueue: () => Promise<void>;
        app: { client: { chat: { postMessage: ReturnType<typeof vi.fn> } } };
      };
      const say = vi.fn().mockResolvedValue(undefined);
      const base = { type: "message", user: "U1", team: "T1", channel: "C123" };
      await internal.handleIncomingMessage({ ...base, text: "in thread one", ts: "100.5", thread_ts: "100.1" }, say);
      await internal.handleIncomingMessage({ ...base, text: "in thread two", ts: "100.6", thread_ts: "100.2" }, say);
      await internal.handleIncomingMessage({ ...base, text: "top level", ts: "100.7" }, say);

      expect(received).toEqual([
        { chatId: "C123:100.1", conversationId: "100.1", replyTo: "100.1" },
        { chatId: "C123:100.2", conversationId: "100.2", replyTo: "100.2" },
        { chatId: "C123", conversationId: "C123", replyTo: undefined },
      ]);
      expect(new Set(received.map((r) => r.conversationId)).size).toBe(3);

      const postMessage = internal.app.client.chat.postMessage;
      postMessage.mockClear();
      const sends = [
        threaded.sendText(received[0]!.chatId, "reply one"),
        threaded.sendMarkdown(received[1]!.chatId, "reply two"),
        threaded.sendText(received[2]!.chatId, "reply top"),
      ];
      await internal.processMessageQueue();
      await Promise.all(sends);

      const posted = postMessage.mock.calls.map((c: Array<Record<string, unknown>>) => ({ channel: c[0]!["channel"], thread_ts: c[0]!["thread_ts"], text: c[0]!["text"] }));
      expect(posted).toEqual(expect.arrayContaining([
        { channel: "C123", thread_ts: "100.1", text: "reply one" },
        { channel: "C123", thread_ts: "100.2", text: "reply two" },
        { channel: "C123", thread_ts: undefined, text: "reply top" },
      ]));
      expect(posted).toHaveLength(3);
      expect(threaded.claimsChatId("C123:100.1")).toBe(true);
      expect(threaded.claimsChatId("C123")).toBe(true);
      expect(threaded.claimsChatId("12345")).toBe(false);
      await threaded.disconnect();
    });
  });

  describe("authorization", () => {
    it("should check workspace authorization", async () => {
      const restrictedChannel = new SlackChannel({
        ...mockConfig,
        allowedWorkspaces: ["T123"],
      });
      expect(restrictedChannel).toBeDefined();
    });

    it("should check user authorization", async () => {
      const restrictedChannel = new SlackChannel({
        ...mockConfig,
        allowedUserIds: ["U123"],
      });
      expect(restrictedChannel).toBeDefined();
    });

    it("denies inbound Slack messages when no workspace or user allowlists are configured (closed by default)", async () => {
      const handler = vi.fn().mockResolvedValue(undefined);
      channel.onMessage(handler);
      const say = vi.fn().mockResolvedValue(undefined);

      await (channel as unknown as {
        handleIncomingMessage: (message: Record<string, unknown>, say: ReturnType<typeof vi.fn>) => Promise<void>;
      }).handleIncomingMessage(
        {
          type: "message",
          user: "U-open",
          team: "T-open",
          channel: "C123",
          text: "hello",
          ts: "123.456",
        },
        say,
      );

      expect(handler).not.toHaveBeenCalled();
    });

    it("rejects Slack messages from unauthorized workspaces", async () => {
      const restrictedChannel = new SlackChannel({
        ...mockConfig,
        allowedWorkspaces: ["T-allowed"],
      });
      const say = vi.fn().mockResolvedValue(undefined);

      await (restrictedChannel as unknown as {
        handleIncomingMessage: (message: Record<string, unknown>, say: ReturnType<typeof vi.fn>) => Promise<void>;
      }).handleIncomingMessage(
        {
          type: "message",
          user: "U123",
          team: "T-blocked",
          channel: "C123",
          text: "hello",
          ts: "123.456",
        },
        say,
      );

      expect(say).toHaveBeenCalledWith("❌ This workspace is not authorized to use Strada Brain.");
    });
  });
});

describe("SlackChannel file extraction", () => {
  let channel: SlackChannel;
  let messageHandlerFn: ((msg: any) => Promise<void>) | null = null;
  let capturedMessageCallback: ((args: { message: any; say: any }) => Promise<void>) | null = null;

  const mockConfig = {
    botToken: fakeKey("xoxb-", "test-token"),
    signingSecret: "test-secret",
    appToken: "xapp-test-token",
    socketMode: true,
    allowedWorkspaces: ["T123", "T001"],
    allowedUserIds: ["U123", "U456"],
  };

  beforeEach(async () => {
    // Reset captured callback
    capturedMessageCallback = null;

    // Re-mock App to capture the message handler
    const { App } = await import("@slack/bolt");
    vi.mocked(App).mockImplementation(function () {
      const messageHandlers: Array<(...args: any[]) => any> = [];
      return {
        start: vi.fn().mockResolvedValue(undefined),
        message: vi.fn().mockImplementation((...args: any[]) => {
          // The last argument is the handler function
          const handler = args[args.length - 1];
          if (typeof handler === "function") {
            messageHandlers.push(handler);
            // Capture the first message handler (the one without directMention)
            if (!capturedMessageCallback) {
              capturedMessageCallback = handler;
            }
          }
        }),
        action: vi.fn(),
        event: vi.fn(),
        error: vi.fn(),
        command: vi.fn(),
        client: {
          auth: {
            test: vi.fn().mockResolvedValue({ user_id: "U123" }),
          },
          chat: {
            postMessage: vi.fn().mockResolvedValue({ ts: "1234567890.123456" }),
            postEphemeral: vi.fn().mockResolvedValue({}),
            update: vi.fn().mockResolvedValue({}),
          },
          views: {
            open: vi.fn().mockResolvedValue({}),
          },
          files: {
            uploadV2: vi.fn().mockResolvedValue({}),
          },
        },
      } as any;
    });

    channel = new SlackChannel(mockConfig);
    messageHandlerFn = vi.fn().mockResolvedValue(undefined);
    channel.onMessage(messageHandlerFn);
    await channel.connect();
  });

  afterEach(async () => {
    if (channel) {
      await channel.disconnect();
    }
    vi.clearAllMocks();
    vi.restoreAllMocks();
  });

  it("should extract image files from message events", async () => {
    mockDownloadMedia.mockResolvedValueOnce({
      data: Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x00, 0x00, 0x00, 0x00]),
      mimeType: "image/png",
      size: 8,
    });

    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "Here is a file",
      ts: "1234567890.000001",
      team: "T001",
      files: [
        {
          id: "F001",
          name: "photo.png",
          mimetype: "image/png",
          size: 1024,
          url_private: "https://files.slack.com/files-pri/T001-F001/photo.png",
        },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(messageHandlerFn).toHaveBeenCalledOnce();
    const incoming = (messageHandlerFn as any).mock.calls[0][0];
    expect(incoming.attachments).toHaveLength(1);
    expect(incoming.attachments[0].type).toBe("image");
    expect(incoming.attachments[0].name).toBe("photo.png");
    expect(incoming.attachments[0].mimeType).toBe("image/png");
    // After download, size reflects the actual downloaded data length (8 bytes from mock)
    expect(incoming.attachments[0].size).toBe(8);
    expect(incoming.attachments[0].url).toBe(
      "https://files.slack.com/files-pri/T001-F001/photo.png"
    );
    expect(incoming.attachments[0].data).toBeInstanceOf(Buffer);
  });

  it("should classify video, audio, and document types correctly", async () => {
    mockDownloadMedia.mockResolvedValue({
      data: Buffer.from([0x00, 0x00, 0x00, 0x00]),
      mimeType: "application/octet-stream",
      size: 4,
    });

    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "Multiple files",
      ts: "1234567890.000002",
      team: "T001",
      files: [
        { id: "F1", name: "clip.mp4", mimetype: "video/mp4", size: 2048, url_private: "https://files.slack.com/v1" },
        { id: "F2", name: "song.mp3", mimetype: "audio/mpeg", size: 512, url_private: "https://files.slack.com/a1" },
        { id: "F3", name: "doc.pdf", mimetype: "application/pdf", size: 256, url_private: "https://files.slack.com/d1" },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    const incoming = (messageHandlerFn as any).mock.calls[0][0];
    expect(incoming.attachments).toHaveLength(3);
    expect(incoming.attachments[0].type).toBe("video");
    expect(incoming.attachments[1].type).toBe("audio");
    expect(incoming.attachments[2].type).toBe("document");
  });

  it("should route audio-only file messages without text", async () => {
    mockDownloadMedia.mockResolvedValueOnce({
      data: Buffer.from([0x00, 0x00, 0x00, 0x00]),
      mimeType: "audio/mpeg",
      size: 4,
    });

    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "",
      ts: "1234567890.000006",
      team: "T001",
      files: [
        { id: "F4", name: "voice.mp3", mimetype: "audio/mpeg", size: 128, url_private: "https://files.slack.com/a2" },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(messageHandlerFn).toHaveBeenCalledOnce();
    const incoming = (messageHandlerFn as any).mock.calls[0][0];
    expect(incoming.text).toBe("");
    expect(incoming.attachments).toHaveLength(1);
    expect(incoming.attachments[0].type).toBe("audio");
  });

  it("should use downloadMedia with Bearer token auth", async () => {
    mockDownloadMedia.mockResolvedValueOnce({
      data: Buffer.from("text-data"),
      mimeType: "text/plain",
      size: 9,
    });

    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "File with auth",
      ts: "1234567890.000003",
      team: "T001",
      files: [
        { id: "F001", name: "secret.txt", mimetype: "text/plain", size: 100, url_private: "https://files.slack.com/secret" },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(mockDownloadMedia).toHaveBeenCalledWith("https://files.slack.com/secret", {
      headers: { Authorization: "Bearer " + fakeKey("xoxb-", "test-token") },
    });
  });

  it("should handle download failures gracefully", async () => {
    mockDownloadMedia.mockResolvedValueOnce(null); // simulate download failure

    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "File that fails to download",
      ts: "1234567890.000004",
      team: "T001",
      files: [
        { id: "F001", name: "broken.png", mimetype: "image/png", size: 500, url_private: "https://files.slack.com/broken" },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(messageHandlerFn).toHaveBeenCalledOnce();
    const incoming = (messageHandlerFn as any).mock.calls[0][0];
    expect(incoming.attachments).toHaveLength(1);
    expect(incoming.attachments[0].type).toBe("image");
    expect(incoming.attachments[0].name).toBe("broken.png");
    expect(incoming.attachments[0].url).toBe("https://files.slack.com/broken");
    expect(incoming.attachments[0].data).toBeUndefined();
  });

  it("ignores edited messages (subtype message_changed) instead of processing them as new", async () => {
    const message = {
      type: "message",
      subtype: "message_changed",
      channel: "C789",
      team: "T001",
      ts: "1234567890.000010",
      message: { user: "U456", text: "edited text", ts: "1234567890.000009" },
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    // TEETH: pre-fix only "bot_message" was filtered, so an edit fell through.
    expect(messageHandlerFn).not.toHaveBeenCalled();
  });

  it("ignores messages carrying a bot_id (other bots) even without the bot_message subtype", async () => {
    const message = {
      type: "message",
      bot_id: "B999",
      user: "U456",
      channel: "C789",
      team: "T001",
      text: "from another bot",
      ts: "1234567890.000011",
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(messageHandlerFn).not.toHaveBeenCalled();
  });

  // Audit channels#1: these used to be dropped silently while the rest of the
  // message went on — the user never learned a file had not arrived.
  it("refuses a message whose files Slack did not describe, and names them", async () => {
    const message = {
      type: "message",
      user: "U456",
      channel: "C789",
      text: "Files with missing info",
      ts: "1234567890.000005",
      team: "T001",
      files: [
        { id: "F1", mimetype: "image/png", size: 100, url_private: "https://example.com/f1" },
        { id: "F2", name: "valid.png", mimetype: "image/png", size: 200, url_private: "https://example.com/f2" },
        { id: "F3", name: "no-mime.dat", size: 300, url_private: "https://example.com/f3" },
      ],
    };

    const say = vi.fn();
    await capturedMessageCallback!({ message, say });

    expect(messageHandlerFn).not.toHaveBeenCalled();
    expect(say).toHaveBeenCalledTimes(1);
    const reply = String(say.mock.calls[0]![0]);
    expect(reply).toContain('"F1"');
    expect(reply).toContain('"no-mime.dat"');
    expect(reply).not.toContain("valid.png");
  });

  describe("processMessageQueue head-of-line blocking (M7)", () => {
    // After plan 027, `messageQueue` is a getter returning `this.queue.entries`
    // (QueueEntry<QueuedMessage>[]). The entries array is mutable but the
    // property itself has no setter — direct reassignment is a no-op. The fix
    // populates entries by pushing QueueEntry-shaped objects into the live array.
    //
    // QueueEntry layout: { id, item: QueuedMessage, priority, retries,
    //                       enqueuedAt, retryAfter?, resolve, reject }
    // processItem(msg) calls this.processQueuedMessage(msg) where msg = entry.item.
    // HOL-skip correctness is fully proven in message-queue.test.ts
    // ("MessageQueue – HOL-skip (Slack/priority mode)").  This test validates
    // that the Slack adapter's delegation wires through to that behavior.

    type QueueEntry = {
      id: string;
      item: { id: string; type: string; channelId: string };
      priority: number;
      retries: number;
      enqueuedAt: number;
      retryAfter?: number;
      resolve: (v: unknown) => void;
      reject: (e: Error) => void;
    };

    function backoffEntry(msgId: string): QueueEntry {
      return {
        id: `entry-${msgId}`,
        item: { id: msgId, type: "text", channelId: "C1" },
        priority: 5,
        retries: 0,
        enqueuedAt: Date.now(),
        retryAfter: Date.now() + 60_000,
        resolve: vi.fn(),
        reject: vi.fn(),
      };
    }
    function readyEntry(msgId: string, resolve: (v: unknown) => void): QueueEntry {
      return {
        id: `entry-${msgId}`,
        item: { id: msgId, type: "text", channelId: "C1" },
        priority: 5,
        retries: 0,
        enqueuedAt: Date.now(),
        resolve,
        reject: vi.fn(),
      };
    }

    it("advances past backed-off heads to process ready messages behind them", async () => {
      const internal = channel as any;
      const worker = vi.fn().mockResolvedValue(undefined);
      internal.processQueuedMessage = worker;

      const resolveB = vi.fn();
      // messageQueue is a getter returning the live queue.entries array — push
      // into it directly (reassignment would silently fail as there is no setter).
      const entries: QueueEntry[] = internal.messageQueue;
      entries.length = 0; // clear any residual state
      // Five backed-off heads fill all MESSAGE_BATCH_SIZE=5 front slots; "B" is ready behind them.
      entries.push(
        backoffEntry("b0"), backoffEntry("b1"), backoffEntry("b2"),
        backoffEntry("b3"), backoffEntry("b4"), readyEntry("B", resolveB),
      );

      await internal.processMessageQueue();

      // HOL-skip: worker called with the item of entry "B" (the ready message
      // behind the five backed-off heads) and resolveB resolved via entry.resolve.
      expect(worker).toHaveBeenCalledWith(expect.objectContaining({ id: "B" }));
      expect(resolveB).toHaveBeenCalled();
      // Entry "B" was processed and removed from the queue.
      expect(internal.messageQueue.find((e: QueueEntry) => e.item.id === "B")).toBeUndefined();

      // Backed-off heads are skipped (not processed) and remain queued.
      expect(worker).not.toHaveBeenCalledWith(expect.objectContaining({ id: "b0" }));
      expect(internal.messageQueue.find((e: QueueEntry) => e.item.id === "b0")).toBeDefined();
    });
  });
});

// LRN-20b: a final response is recorded under the ts of every message it was
// posted as, and a reaction is reported by the ts of the message it is on.
describe("SlackChannel response attribution (LRN-20b)", () => {
  const config = {
    botToken: fakeKey("xoxb-", "test-token"),
    signingSecret: "test-secret",
    appToken: "xapp-test-token",
    socketMode: true,
    allowedWorkspaces: ["T1"],
    allowedUserIds: ["U9"],
  };
  const attribution = { instinctIds: ["instinct-a"], warnedRules: [], runId: "run-1", requesterUserId: "U1" };

  async function setup() {
    const channel = new SlackChannel(config);
    await channel.connect();
    const port = { recordResponse: vi.fn(), react: vi.fn((..._args: unknown[]) => true) };
    channel.setFeedbackHandler(port);
    const internal = channel as unknown as {
      app: { client: { chat: { postMessage: ReturnType<typeof vi.fn> } }; event: ReturnType<typeof vi.fn> };
      processQueuedMessage: (m: Record<string, unknown>) => Promise<void>;
    };
    return { channel, port, internal };
  }

  function reactionHandler(internal: { app: { event: ReturnType<typeof vi.fn> } }) {
    return internal.app.event.mock.calls.find(([name]) => name === "reaction_added")?.[1] as (
      args: { event: Record<string, unknown>; body: Record<string, unknown> },
    ) => Promise<void>;
  }

  it("records a final response under the bare channel id and the posted ts", async () => {
    const { channel, port, internal } = await setup();
    const postMessage = internal.app.client.chat.postMessage;
    postMessage.mockClear();
    postMessage.mockResolvedValueOnce({ ts: "111.0001" });

    await internal.processQueuedMessage({
      id: "m1", type: "markdown", channelId: "C123", threadTs: "99.1", content: "the answer", responseAttribution: attribution,
    });
    expect(port.recordResponse).toHaveBeenCalledWith("C123", "111.0001", attribution);

    // A message sent without attribution (a notice) is not recorded.
    await internal.processQueuedMessage({ id: "m2", type: "markdown", channelId: "C123", content: "a notice" });
    expect(port.recordResponse).toHaveBeenCalledTimes(1);
    await channel.disconnect();
  });

  it("reports a thumbs reaction by the reacted-to message's ts", async () => {
    const { channel, port, internal } = await setup();
    const handler = reactionHandler(internal);

    await handler({ event: { user: "U9", reaction: "-1", item: { channel: "C123", ts: "111.0001" } }, body: { team_id: "T1" } });
    expect(port.react).toHaveBeenCalledWith("thumbs_down", { chatId: "C123", messageRef: "111.0001" }, "U9", "reaction");

    // A reaction that names no message cannot be attributed.
    await handler({ event: { user: "U9", reaction: "+1", item: { channel: "C123" } }, body: { team_id: "T1" } });
    expect(port.react).toHaveBeenCalledTimes(1);
    await channel.disconnect();
  });

  it("counts a reaction only from someone the channel takes messages from", async () => {
    // A reaction moves learned confidence for every rule the answer applied.
    const { channel, port, internal } = await setup();
    const handler = reactionHandler(internal);
    const thumbsDown = (user: string) => ({ user, reaction: "-1", item: { channel: "C123", ts: "111.0001" } });

    // A channel member nobody allowlisted, then the allowlisted user on an
    // event from a workspace that is not allowed.
    await handler({ event: thumbsDown("U-stranger"), body: { team_id: "T1" } });
    await handler({ event: thumbsDown("U9"), body: { team_id: "T-other" } });
    expect(port.react).not.toHaveBeenCalled();

    // A refused event leaves no dedup entry behind to swallow the real one.
    await handler({ event: thumbsDown("U9"), body: { team_id: "T1" } });
    expect(port.react).toHaveBeenCalledTimes(1);
    expect(port.react).toHaveBeenCalledWith("thumbs_down", { chatId: "C123", messageRef: "111.0001" }, "U9", "reaction");
    await channel.disconnect();
  });
});

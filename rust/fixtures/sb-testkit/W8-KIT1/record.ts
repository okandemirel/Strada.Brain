// Records unit W8-KIT1: the original doubles run scripts of steps, and every return value, throw,
// chunk, spy call and the tick a call settles on is kept, in order.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-testkit/W8-KIT1/record.ts \
//     rust/fixtures/sb-testkit/W8-KIT1/cases.json
//
// `SB_SEED` draws other random scripts; `heldout.json` was made with one after the port.
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createMockProvider as scripted } from "../../../../src/tests/helpers/mock-provider.js";
import { MockChannelAdapter, createMockDiscordChannel, createMockTelegramChannel } from "../../../../src/tests/helpers/mock-channel.js";
import * as helpers from "../../../../src/test-helpers.js";
import { billedChat, billedStreamOrChatText } from "../../../../src/agents/providers/billed-call.js";
import { installUsageLedgerHarness, scriptedProvider, usage } from "../../../../src/tests/helpers/usage-ledger-harness.js";
import { expectBilledAsCampaignWork, UNMEASURED_WARNING } from "../../../../src/tests/helpers/campaign-billing-assertions.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { fakeKey } from "../../../../src/tests/helpers/fake-key.js";
import { missingLocalFixture } from "../../../../src/tests/helpers/local-fixtures.js";
import { isAtOrUnder, permissionDenied } from "../../../../src/tests/helpers/permission-faults.js";
import { fakeProbeEndpoint, PROBE_ARGUMENTS, PROBE_CSHARP, PROBE_SUMMARY } from "../../../../src/tests/helpers/probe-endpoint.js";
import { parseTestRun } from "../../../../src/tests/integration/nunit-results.js";
import { createChunkedReq, createMockReq, createMockRes, createStreamReq, flushAsync, responseJson, splitInsideCharacters, waitForResponse } from "../../../../src/dashboard/test-support/mock-http.js";
import { supportsInteractivity, supportsRichMessaging, supportsStreaming } from "../../../../src/channels/channel.interface.js";

const out = recorder("sb-testkit");
// `billed-call.ts` warns through the process logger, which only has to exist here.
createLogger("error", `${process.env.HOME}/record.log`);
const T0 = 1_800_000_000_000;
Date.now = () => T0;

type Step = Record<string, any>;
let log: unknown[] = [];
const say = (...entry: unknown[]): void => void log.push(entry);
const fail = (error: any): unknown => ({ error: String(error?.message) });
/** JSON as the doubles hold it: absent members stay absent. */
const plain = (value: unknown): unknown => (value === undefined ? null : (JSON.parse(JSON.stringify(value)) as unknown));

/** Calls `call`, and says on which microtask it settled. */
async function timed(label: string, call: () => Promise<unknown>): Promise<void> {
  let done = false;
  const running = (async () => {
    try {
      const value = await call();
      say(label, "ok", plain(value));
    } catch (error) {
      say(label, "threw", fail(error));
    }
    done = true;
  })();
  const ticker = (async () => {
    for (let i = 1; i <= 6 && !done; i++) {
      await null;
      say("tick", i);
    }
  })();
  await running;
  await ticker;
}

async function providerScript(input: Step): Promise<unknown> {
  log = [];
  const provider = scripted(input.config);
  say("new", provider.name, provider.capabilities);
  const chunks = (c: string): void => say("chunk", c);
  const chat = (s: Step) => () => provider.chat(s.system, s.messages, s.tools ?? []);
  const stream = (s: Step) => () => provider.chatStream(s.system, s.messages, s.tools ?? [], chunks);
  const spyOf = (name: string) => (name === "chat" ? provider.chatSpy : provider.chatStreamSpy);
  for (const step of input.steps as Step[]) {
    switch (step.do) {
      case "queue": provider.queueResponse(step.response); break;
      case "queueMany": provider.queueResponses(step.responses); break;
      case "setDefault": provider.setDefaultResponse(step.response); break;
      case "handler":
        provider.registerResponseHandler(step.name, ({ systemPrompt }) => {
          say("handler", step.name, systemPrompt);
          if (!systemPrompt.includes(step.when)) return undefined;
          if (step.throw !== undefined) throw new Error(step.throw);
          return step.reply;
        });
        break;
      case "chat": await timed("chat", chat(step)); break;
      case "stream": await timed("stream", stream(step)); break;
      case "together":
        await Promise.all((step.calls as Step[]).map(async (c, i) => {
          try {
            const value = await (c.do === "chat" ? chat(c)() : provider.chatStream(c.system, c.messages, [], (t) => say("chunk", i, t)));
            say("settled", i, plain(value));
          } catch (error) {
            say("settled", i, fail(error));
          }
        }));
        break;
      case "rejectSpy": {
        const spy = spyOf(step.spy) as any;
        if (step.once) spy.mockRejectedValueOnce(new Error(step.message));
        else spy.mockRejectedValue(new Error(step.message));
        break;
      }
      case "toolFlow": provider.simulateToolCallFlow(step.toolCalls, step.final, step.intermediate); break;
      case "recovery": provider.simulateErrorRecoveryFlow(step.first, step.second, step.final); break;
      case "multi": provider.simulateMultiToolSequence(step.sequences, step.final); break;
      case "clear": provider.clear(); break;
      case "queries": {
        say("toolCallInteractions", provider.getToolCallInteractions().map((i) => i.response.text));
        say("allToolCalls", plain(provider.getAllToolCalls()));
        say("toolResults", plain(provider.getToolResults()));
        for (const name of step.names as string[]) {
          say("toolResult", name, plain(provider.getToolResult(name)));
          try { provider.assertToolCalled(name); say("asserted", name); } catch (error) { say("asserted", name, fail(error)); }
        }
        break;
      }
      case "dump":
        say("interactions", plain(provider.interactions.map((i) => ({ systemPrompt: i.systemPrompt, messages: i.messages, tools: i.tools, response: i.response }))));
        say("chatCalls", plain(provider.chatSpy.mock.calls));
        say("streamCalls", plain(provider.chatStreamSpy.mock.calls.map((c) => c.slice(0, 3))));
        break;
      default: throw new Error(`unknown step ${step.do}`);
    }
  }
  return log;
}

async function channelScript(input: Step): Promise<unknown> {
  log = [];
  const randoms = [...(input.randoms as number[])];
  Math.random = () => randoms.shift() ?? 0.5;
  const channel: MockChannelAdapter = input.preset === "telegram" ? createMockTelegramChannel(input.config)
    : input.preset === "discord" ? createMockDiscordChannel(input.config)
    : new MockChannelAdapter(input.config);
  say("new", channel.name, channel.channelType, [channel.supportsStreaming, channel.supportsRichMessaging, channel.supportsInteractivity, channel.autoConfirm]);
  say("capabilities", supportsStreaming(channel), supportsRichMessaging(channel), supportsInteractivity(channel));
  const streams: (string | undefined)[] = [];
  const spies: Record<string, any> = {
    sendText: channel.sendTextSpy, sendMarkdown: channel.sendMarkdownSpy, typing: channel.sendTypingIndicatorSpy,
    attachment: channel.sendAttachmentSpy, confirm: channel.requestConfirmationSpy, startStream: channel.startStreamingSpy,
    updateStream: channel.updateStreamingSpy, finalizeStream: channel.finalizeStreamingSpy,
  };
  const c = channel as any;
  const captured = (m: { chatId: string; text: string; format?: string }) => ({ chatId: m.chatId, text: m.text, format: m.format });
  for (const step of input.steps as Step[]) {
    const absent = (name: string): boolean => {
      if (c[name] !== undefined) return false;
      say(step.do, "absent");
      return true;
    };
    switch (step.do) {
      case "onMessage":
        channel.onMessage(async (m) => {
          say("handled", { channelType: m.channelType, chatId: m.chatId, userId: m.userId, text: m.text, attachments: plain(m.attachments), replyTo: m.replyTo ?? null, at: m.timestamp.getTime() > 0 });
          if (step.throw !== undefined) throw new Error(step.throw);
        });
        break;
      case "incoming": await timed("incoming", () => channel.simulateIncomingMessage(step.chatId, step.text, step.userId, step.attachments, step.replyTo)); break;
      case "connect": await timed("connect", () => channel.connect()); break;
      case "disconnect": await timed("disconnect", () => channel.disconnect()); break;
      case "healthy": say("healthy", channel.isHealthy()); break;
      case "sendText": await timed("sendText", () => channel.sendText(step.chatId, step.text)); break;
      case "sendMarkdown": await timed("sendMarkdown", () => channel.sendMarkdown(step.chatId, step.text)); break;
      case "typing": if (!absent("sendTypingIndicator")) await timed("typing", () => c.sendTypingIndicator(step.chatId)); break;
      case "attachment": if (!absent("sendAttachment")) await timed("attachment", () => c.sendAttachment(step.chatId, step.attachment)); break;
      case "confirm": if (!absent("requestConfirmation")) await timed("confirm", () => c.requestConfirmation(step.request)); break;
      case "startStream":
        if (!absent("startStreamingMessage")) await timed("startStream", async () => { const id = await c.startStreamingMessage(step.chatId); streams.push(id); return id; });
        break;
      case "updateStream": if (!absent("updateStreamingMessage")) await timed("updateStream", () => c.updateStreamingMessage(step.chatId, streams[step.stream] ?? "no-such-stream", step.text)); break;
      case "finalizeStream": if (!absent("finalizeStreamingMessage")) await timed("finalizeStream", () => c.finalizeStreamingMessage(step.chatId, streams[step.stream] ?? "no-such-stream", step.text)); break;
      case "rejectSpy":
        if (step.once) spies[step.spy].mockRejectedValueOnce(new Error(step.message));
        else spies[step.spy].mockRejectedValue(new Error(step.message));
        break;
      case "together":
        await Promise.all((step.calls as Step[]).map(async (s, i) => {
          try {
            await (s.do === "sendText" ? channel.sendText(s.chatId, s.text) : channel.sendMarkdown(s.chatId, s.text));
            say("settled", i);
          } catch (error) {
            say("settled", i, fail(error));
          }
        }));
        break;
      case "queries":
        say("messagesForChat", channel.getMessagesForChat(step.chatId).map(captured));
        say("markdownsForChat", channel.getMarkdownsForChat(step.chatId).map(captured));
        say("has", channel.hasMessageContaining(step.text), channel.hasMessageContaining(step.text, step.chatId), channel.hasMarkdownContaining(step.text), channel.hasMarkdownContaining(step.text, step.chatId), channel.hasMessageContaining(step.text, ""));
        { const last = channel.getLastMarkdown(step.chatId); say("lastMarkdown", last ? captured(last) : null); }
        break;
      case "assertConfirmation":
        try { channel.assertConfirmationRequested(step.question, step.chatId); say("confirmed"); } catch (error) { say("confirmed", fail(error)); }
        break;
      case "clear": channel.clear(); break;
      case "dump":
        say("sentMessages", channel.sentMessages.map(captured));
        say("sentMarkdowns", channel.sentMarkdowns.map(captured));
        say("confirmations", plain(channel.confirmations));
        say("typingIndicators", [...channel.typingIndicators]);
        say("attachments", plain(channel.attachments));
        say("streams", [...channel.streams].map(([id, s]) => [id, s.chatId, s.chunks, s.finalized]));
        say("calls", plain(Object.fromEntries(Object.entries(spies).map(([name, spy]) => [name, spy.mock.calls]))));
        break;
      default: throw new Error(`unknown step ${step.do}`);
    }
  }
  return log;
}

async function helpersScript(input: Step): Promise<unknown> {
  log = [];
  const store = helpers.createFakeVectorStore(input.semantic === undefined ? {} : { semantic: input.semantic });
  const vault = helpers.createFakeVault();
  const embedding = helpers.createFakeEmbedding();
  for (const step of input.steps as Step[]) {
    switch (step.do) {
      case "add": say("add", store.add(new Float32Array([1]), step.payload)); break;
      case "remove": store.remove(step.id); break;
      case "search": say("search", plain(store.search(new Float32Array([1]), step.k === "NaN" ? NaN : step.k))); break;
      case "clear": store.clear(); break;
      case "semantic": say("semantic", store.semantic ?? null); break;
      case "embed": say("embed", embedding.model, embedding.dim, (await embedding.embed(step.texts)).map((v) => Array.from(v))); break;
      case "vault":
        say("vault", vault.id, vault.kind, vault.rootPath);
        say("init", plain(await vault.init()));
        say("sync", plain(await vault.sync()));
        say("query", plain(await vault.query({ text: "q" })));
        say("stats", plain(await vault.stats()));
        say("dispose", plain(await vault.dispose()));
        say("listFiles", plain(vault.listFiles()));
        say("readFile", await vault.readFile("a.cs"));
        say("onUpdate", plain(vault.onUpdate(() => undefined)()));
        break;
      case "identity": say("identity", plain(helpers.makeIdentityState())); break;
      case "goalTree": {
        const tree = helpers.makeGoalTree(step.task);
        say("goalTree", plain({ ...tree, nodes: [...tree.nodes], createdAt: T0 - tree.createdAt }));
        break;
      }
      case "tool": {
        const tool = helpers.createMockTool(step.name, step.result);
        say("tool", tool.name, tool.description, tool.inputSchema);
        await timed("execute", () => tool.execute({}, helpers.createToolContext()));
        break;
      }
      case "context": say("context", plain(helpers.createToolContext())); break;
      case "provider": {
        const provider = helpers.createMockProvider(step.response);
        say("provider", provider.name, provider.capabilities);
        await timed("chat", () => provider.chat("s", [], []));
        break;
      }
      case "channel": {
        const channel = helpers.createMockChannel();
        say("channel", channel.name, channel.isHealthy());
        await timed("connect", () => channel.connect());
        await timed("sendText", () => channel.sendText("a", "b"));
        await timed("sendMarkdown", () => channel.sendMarkdown("a", "b"));
        await timed("disconnect", () => channel.disconnect());
        break;
      }
      default: throw new Error(`unknown step ${step.do}`);
    }
  }
  return log;
}

async function ledgerScript(input: Step): Promise<unknown> {
  log = [];
  const harness = installUsageLedgerHarness();
  const sink = harness.runSink();
  const providers = (input.providers as Step[]).map((p) =>
    scriptedProvider(p.name, (p.replies as Step[]).map((r) => (r.throw !== undefined ? new Error(r.throw) : { text: r.text, usage: r.usage === undefined ? undefined : usage(r.usage[0], r.usage[1]) })), { streaming: p.streaming }));
  for (const [i, provider] of providers.entries()) say("provider", i, provider.name, provider.capabilities, typeof provider.chatStream);
  for (const step of input.steps as Step[]) {
    const provider = providers[step.provider ?? 0]!;
    const billing = step.ownerless !== undefined ? { purpose: step.purpose, ownerless: step.ownerless } : { purpose: step.purpose, run: { onUsage: sink.onUsage } };
    const messages = [{ role: "user" as const, content: "m" }];
    switch (step.do) {
      case "chat": await timed("chat", () => billedChat(provider, billing as never, "sys", messages, [])); break;
      case "text": await timed("text", () => billedStreamOrChatText(provider, billing as never, "sys", "m")); break;
      case "direct": await timed("direct", () => provider.chat("sys", messages, [])); break;
      case "directStream": await timed("directStream", () => provider.chatStream!("sys", messages, [], (c: string) => say("chunk", c))); break;
      case "expect":
        try { expectBilledAsCampaignWork(harness, step.expected); say("expect", "holds"); } catch { say("expect", "fails"); }
        break;
      case "uninstall": harness.uninstall(); break;
      default: throw new Error(`unknown step ${step.do}`);
    }
  }
  say("booked", plain(harness.booked));
  say("events", plain(sink.events));
  say("counted", harness.counted());
  say("calls", providers.map((p) => plain(p.calls)));
  say("spies", providers.map((p) => [p.chat.mock.calls.length, p.chatStream?.mock.calls.length ?? null]));
  say("warning", UNMEASURED_WARNING);
  harness.uninstall();
  return log;
}

async function probeScript(input: Step): Promise<unknown> {
  log = [];
  const replies = input.replies as Record<string, any>;
  const bodies = fakeProbeEndpoint((step) => { say("step", step); return replies[step]; });
  for (const request of input.requests as unknown[]) {
    const init = request === null ? undefined : { method: "POST", body: typeof request === "string" ? request : JSON.stringify(request) };
    try {
      const response = await fetch("https://endpoint.invalid/v1/chat/completions", init);
      say("response", response.status, response.headers.get("content-type"), await response.text());
    } catch (error) {
      say("threw", (error as Error).name, fail(error));
    }
  }
  say("bodies", plain(bodies));
  return log;
}

async function httpScript(input: Step): Promise<unknown> {
  log = [];
  const res = createMockRes();
  for (const step of input.steps as Step[]) {
    switch (step.do) {
      case "writeHead": res.writeHead(step.status, step.headers); break;
      case "end": res.end(step.data); break;
      case "state": say("res", res.statusCode, plain(res.headers), res.body, plain((res.writeHead as any).mock.calls), plain((res.end as any).mock.calls)); break;
      case "json": try { say("json", plain(responseJson(res))); } catch (error) { say("json", (error as Error).name); } break;
      case "split":
        try { say("split", splitInsideCharacters(step.text, ...(step.characters as string[])).map((b) => [...b])); } catch (error) { say("split", fail(error)); }
        break;
      case "req": {
        const req: any = step.kind === "mock" ? createMockReq(step.body) : createChunkedReq((step.chunks as number[][]).map((b) => Buffer.from(b)));
        say("destroy", typeof req.destroy);
        const ended = step.kind === "mock" && step.body === undefined ? flushAsync() : new Promise<void>((done) => req.on("end", () => done()));
        req.on("data", (b: Buffer) => say("data", [...b]));
        req.on("end", () => say("end"));
        say("listening");
        await ended;
        break;
      }
      case "stream": {
        const req: any = createStreamReq(step.body, step.address);
        say("socket", req.socket.remoteAddress, plain(req.headers));
        for await (const chunk of req) say("chunk", [...(chunk as Buffer)]);
        break;
      }
      case "wait": {
        let late = Promise.resolve();
        if (step.after !== undefined) {
          late = new Promise<void>((done) => {
            let turns = 0;
            const later = (): void => { if (++turns < step.after) setImmediate(later); else { res.end("late"); done(); } };
            setImmediate(later);
          });
        }
        await waitForResponse(res);
        say("waited", (res.end as any).mock.calls.length);
        await late;
        break;
      }
      default: throw new Error(`unknown step ${step.do}`);
    }
  }
  return log;
}

function pure(input: Step): unknown {
  switch (input.fn) {
    case "nunit": return plain(parseTestRun(input.xml));
    case "fakeKey": return fakeKey(input.prefix, input.body);
    case "missingLocalFixture": return missingLocalFixture(input.name, input.what);
    case "isAtOrUnder": return isAtOrUnder(input.candidate, input.root);
    case "permissionDenied": {
      const e = permissionDenied(input.syscall, input.target);
      return { message: e.message, code: e.code, errno: e.errno, syscall: e.syscall, path: e.path };
    }
    case "probeConstants": return [PROBE_CSHARP, PROBE_SUMMARY, PROBE_ARGUMENTS];
    default: throw new Error(`unknown fn ${input.fn}`);
  }
}

const runners: Record<string, (input: Step) => unknown> = {
  provider: providerScript, channel: channelScript, helpers: helpersScript, probe: probeScript, http: httpScript, ledger: ledgerScript, pure,
};

const { fixed, drawn } = await import("./scripts.js");
for (const [name, op, input] of [...fixed, ...drawn(random(Number(process.env.SB_SEED ?? 20260808)))]) {
  await out.caseAsync(name, op, input, async () => runners[op]!(input));
}
out.write();

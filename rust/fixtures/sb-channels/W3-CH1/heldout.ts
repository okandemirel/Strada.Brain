// Inputs drawn from a seed after the port was written: `SB_SEED=<n> record.mjs record.ts <out>`.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import type { Case } from "./scenarios.js";

export function heldout(seed: number): Case[] {
  const next = random(seed);
  const int = (n: number) => Math.floor(next() * n);
  const pick = <T>(list: T[]): T => list[int(list.length)]!;
  const many = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
  // Some steps run straight into the next, where the order of what settles shows.
  const at = <T extends object>(step: T) => (next() < 0.4 ? { ...step, now: true } : step);
  const D = (steps: unknown[][]) => steps.map((s) => at({ do: s }));
  type Step = { do: unknown[]; now?: boolean };
  const apart = (steps: Step[], events: string[]) => {
    const own = (step?: Step) => events.includes(step?.do[0] as string);
    return steps.map((step, k) => (own(step) || own(steps[k + 1]) ? { do: step.do } : step));
  };
  const words = () => many(int(30), () => pick(["a", "bb", "ccccccccc", " ", " ", "\n", "\n\n", "\t", "😀", "é", "*", "_", "`", ".", "-", "\u00a0"])).join("");
  const cases: Case[] = [];
  const add = (op: string, input: unknown) => cases.push([`${op} ${cases.length}`, op, input]);

  for (let i = 0; i < 150; i++) add("chunk", { text: words(), max: pick([1, 2, 3, 5, 8, 13, 30]) });

  for (let i = 0; i < 40; i++) {
    let n = 0;
    add("buffer", {
      throttle: pick([0, 1, 100, 500]),
      finalize: next() < 0.7,
      steps: many(8 + int(10), () => {
        const text = () => `${pick(["", "", "", "bad", "slow"])}${int(4)}`;
        return pick<() => object>([
          () => ({ update: text() }),
          () => ({ update: text() }),
          () => ({ advance: pick([0, 1, 50, 100, 500, 1000]) }),
          () => ({ release: `slow${int(4)}`, ...(next() < 0.3 ? { fail: "gone" } : {}) }),
          () => (next() < 0.3 ? { finalize: text() } : { update: text() }),
          () => (next() < 0.1 && n++ < 1 ? { disconnect: true } : { advance: 10 }),
        ].map((make) => () => at(make())))();
      }),
    });
  }

  for (let i = 0; i < 80; i++) {
    const items = ["a", "b", "c", "d"];
    const plans = Object.fromEntries(items.map((item) => [item, many(int(4), () => pick(["ok", "x", "hang", "rate", "rate:40"]))]));
    add("queue", {
      options: {
        maxRetries: pick([0, 1, 2, 4]),
        baseDelayMs: pick([0, 10, 100]),
        ...(next() < 0.5 ? { maxDelayMs: pick([15, 150]) } : {}),
        batchSize: pick([1, 2, 5]),
        ...(next() < 0.3 ? { timeoutMs: pick([20, 200]) } : {}),
        ordering: pick(["fifo", "priority"]),
        jitter: next() < 0.5,
        skipBackedOff: next() < 0.5,
        rateLimitBackoffMs: pick([0, 30, 300]),
      },
      plans,
      ...(next() < 0.3 ? { isConnected: true } : {}),
      steps: many(6 + int(14), () =>
        pick<() => object>([
          () => ({ enqueue: pick(items), priority: int(3) }),
          () => ({ enqueue: pick(items) }),
          () => ({ process: true }),
          () => ({ process: true }),
          () => ({ process: true }),
          () => ({ advance: pick([1, 10, 25, 100, 400]) }),
          () => ({ release: pick(items), ...(next() < 0.4 ? { fail: pick(["late", "rate"]) } : {}) }),
          () => (next() < 0.2 ? { rejectAll: "stop" } : next() < 0.3 ? { rejectTimers: "halt" } : next() < 0.2 ? { disconnect: true } : { process: true }),
        ].map((make) => () => at(make())))(),
      ),
    });
  }

  for (let i = 0; i < 25; i++) {
    const ids = ["1", "2", "10", "a", "b", ""];
    add("store", {
      ...(next() < 0.4 ? { legacy: JSON.stringify({ owners: Object.fromEntries(many(int(5), () => [pick(ids), pick(["web", "cli", "", 3])])) }) } : {}),
      steps: many(int(12), () =>
        pick<() => object>([
          () => ({ bind: [pick(ids), pick(["web", "cli", ""])] }),
          () => ({ bind: [pick(ids), pick(["web", "cli"])] }),
          () => ({ advance: int(50) }),
          () => ({ prune: [int(100) - 20, int(4)] }),
          () => ({ load: true }),
          () => (next() < 0.3 ? { close: true } : { load: true, store: "b" }),
        ])(),
      ),
    });
  }

  const caps = ["sendSystemMessage", "sendTypingIndicator", "sendTypingStop", "sendAttachment", "sendMarkdownDelivered", "startStreamingMessage", "updateStreamingMessage", "finalizeStreamingMessage", "editMessage", "broadcastRaw", "broadcastBuildStatus", "requestConfirmation"];
  for (let i = 0; i < 40; i++) {
    const members = ["telegram", "web", "cli"].slice(0, 2 + int(2)).map((name) => ({
      name,
      caps: caps.filter(() => next() < 0.5),
      ...(next() < 0.7 ? { claims: pick(["digits", "web-", "c"]) } : {}),
      ...(next() < 0.15 ? { connectFails: "refused" } : {}),
      ...(next() < 0.15 ? { disconnectFails: "stuck" } : {}),
      ...(next() < 0.2 ? { unhealthy: true } : {}),
    }));
    const chat = () => pick(["1", "22", "web-1", "c9", "zz", "boom"]);
    add("hub", {
      members,
      memory: next() < 0.3,
      steps: D(
        many(10 + int(20), () => {
          const id = chat();
          return pick<() => unknown[]>([
            () => ["inbound", pick(members).name, id],
            () => ["inbound", pick(members).name, id],
            () => ["bindOwner", id, pick(["web", "cli", "telegram", "x"])],
            () => ["ownerOf", id],
            () => ["sendText", id, "t"],
            () => ["sendMarkdown", id, "m", null],
            () => ["sendMarkdownDelivered", id, "d"],
            () => ["sendSystemMessage", id, "s"],
            () => ["sendTypingIndicator", id],
            () => ["typingStop", id],
            () => ["sendAttachment", id, { type: pick(["file", "image"]), name: "n" }],
            () => ["startStreamingMessage", id],
            () => ["updateStreamingMessage", id, "s", "u"],
            () => ["finalizeStreamingMessage", id, "s", "f"],
            () => ["editMessage", id, "m", "e"],
            () => ["canConfirm", id],
            () => ["confirm", id, "?"],
            () => ["claims", id],
            () => ["names"],
            () => [pick(["connect", "disconnect", "health", "name", "broadcastBuildStatus"])],
            () => ["broadcastRaw", "r"],
            () => ["advance", pick([1, 86_400_000, 8_000_000_000])],
            () => [next() < 0.5 ? "restart" : "rows"],
          ])();
        }),
      ),
    });
  }

  for (let i = 0; i < 40; i++) {
    const lines = ["hi", "", " ", "exit", "/quit", "/feedback up", "/feedback", "👍", "👎", "1", "2", "3", "yes", "boom", "slow1", "slow2", "0", "1.5", " 2 "];
    const listener = next() < 0.2;
    const react = next() < 0.2;
    add("cli", {
      ...(listener ? { listener: true } : {}),
      ...(react ? { react: false } : {}),
      // What the terminal says arrives in a turn of its own: nothing runs straight into or out
      // of it.
      steps: apart(D([
        ["connect"],
        ...many(6 + int(14), () =>
          pick<() => unknown[]>([
            () => ["line", pick(lines)],
            () => ["line", pick(lines)],
            () => ["line", pick(lines)],
            () => ["confirm", `q${int(100)}`, pick([["Yes", "No"], ["a"], []]), ...(next() < 0.5 ? ["why"] : [])],
            () => ["sendMarkdown", words(), ...(next() < 0.4 ? ["r1"] : [])],
            () => ["sendText", words()],
            () => ["release", pick(["slow1", "slow2"])],
            () => ["advance", pick([100, 30_000, 60_000])],
            () => [next() < 0.15 ? "disconnect" : next() < 0.15 ? "close" : next() < 0.15 ? "connect" : "healthy"],
            () => [pick(["start", "update", "finalize"]), pick(["", "ab", "abcd", "xyz"])],
          ])(),
        ),
      ]), ["line", "close"]),
    });
  }

  const from = (id: number) => ({ id, is_bot: false, first_name: "T" });
  for (let i = 0; i < 60; i++) {
    let confirms = 0;
    const user = () => pick([123, 123, 123, 456, 999]);
    const message = (more: object, chatId = pick([123, 456]), userId = user()) => ({ message: { message_id: 1 + int(50), date: 1_700_000_000 + int(100), chat: { id: chatId, type: "private", first_name: "T" }, from: from(userId), ...more } });
    const steps: unknown[][] = [["connect"], ["advance", 10]];
    for (let s = 6 + int(14); s > 0; s--) {
      const chat = pick(["123", "456"]);
      steps.push(
        pick<() => unknown[]>([
          () => ["push", message({ text: pick(["hi", "boom", "boom x", "slow1", "ask ok?", "👍", words()]) })],
          () => {
            const name = pick(["start", "help", "status", "goal", "cancel", "feedback", "model", "nothing"]);
            const value = `/${name}${pick(["", "@strada_test_bot", "@else"])} ${pick(["", "up", "down", "a  b"])}`;
            return ["push", message({ text: value, entities: [{ type: "bot_command", offset: 0, length: value.split(" ")[0]!.length }] })];
          },
          () => ["push", { callback_query: { id: `c${int(9)}`, from: from(user()), chat_instance: "i", data: `confirm_${String(1 + int(confirms + 1)).padStart(8, "0")}0000:${int(3)}`, message: { message_id: 9, date: 1, chat: { id: Number(chat), type: "private" }, from: from(1), text: "q" } } }],
          () => (confirms++, ["confirm", chat, "sure?", ["A", "B"], next() < 0.5 ? "123" : null]),
          () => ["sendText", chat, [pick(["a ", "b\n", "c"]), pick([1, 10, 2100, 4100])]],
          () => ["sendMarkdown", chat, [pick(["*a* ", "_b_\n", "x."]), pick([1, 10, 2100])], ...(next() < 0.5 ? ["run"] : [])],
          () => ["typing", chat],
          () => ["start", chat],
          () => ["finalize", chat, "100", [pick(["d ", "e"]), pick([1, 3000])]],
          () => ["update", chat, "100", [pick(["f ", "g"]), pick([0, 1, 3000])]],
          () => ["release", "slow1"],
          () => ["advance", pick([10, 1000, 60_000, 300_000])],
          () => (next() < 0.1 ? ["disconnect"] : ["advance", 5]),
        ])(),
      );
    }
    steps.push(["disconnect"]);
    const fail = () => pick([null, null, null, { ok: false, error_code: 400, description: "Bad Request: x" }, "netfail"]);
    add("telegram", {
      rate: pick([undefined, { messagesPerMinute: 2 }, { messagesPerHour: 3 }]),
      responses: next() < 0.6 ? { sendMessage: many(int(6), fail), editMessageText: many(int(4), fail), sendChatAction: many(int(3), fail), answerCallbackQuery: many(int(2), fail) } : {},
      // An update arrives in a turn of its own.
      steps: apart(D(steps), ["push"]),
    });
  }
  return JSON.parse(JSON.stringify(cases));
}

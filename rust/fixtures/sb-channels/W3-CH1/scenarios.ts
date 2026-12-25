// The hand-written cases. Every name and id in them is invented.
export type Case = [name: string, op: string, input: unknown];

const D = (...steps: unknown[][]) => steps.map((s) => ({ do: s }));
const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]).toString("base64");
const jpg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 1, 2, 3, 4, 5, 6, 7, 8]).toString("base64");
const txt = Buffer.from("plain words").toString("base64");

const from = (id: number) => ({ id, is_bot: false, first_name: "T" });
const chat = (id: number, type = "private") => ({ id, type, first_name: "T" });
const message = (more: Record<string, unknown>, chatId = 123, userId = 123) => ({
  message: { message_id: 7, date: 1_700_000_100, chat: chat(chatId), from: from(userId), ...more },
});
const text = (value: string, chatId = 123, userId = 123) => message({ text: value }, chatId, userId);
const command = (value: string, chatId = 123, userId = 123) =>
  message({ text: value, entities: [{ type: "bot_command", offset: 0, length: value.split(" ")[0]!.length }] }, chatId, userId);
const click = (data: string, userId = 123, chatId: number | null = 123) => ({
  callback_query: {
    id: "cb1",
    from: from(userId),
    chat_instance: "x",
    data,
    ...(chatId === null ? {} : { message: { message_id: 55, date: 1, chat: chat(chatId), from: from(1), text: "q" } }),
  },
});
const U = "confirm_000000010000";
const U2 = "confirm_000000020000";

const chunk: Case[] = [
  ["", 10],
  ["short", 4000],
  ["aaaa bbbb cccc", 6],
  ["aaaa\nbbbb cccc", 8],
  ["a\n\nbbbbbbbbbbbb", 5],
  ["          ", 4],
  ["abc def", 3],
  ["abcdef", 1],
  ["ab😀cd😀ef", 3],
  ["😀😀😀", 1],
  ["line one\nline two\nline three\n", 9],
  ["x   y   z", 4],
  ["aa aaaaaaaaaaaaaaaaaaaa", 10],
  ["abc", 0],
  ["abc", -1],
  ["abc", 2.5],
  ["abcdefgh", 3.9],
  ["abc", Number.NaN],
  ["abc", Number.POSITIVE_INFINITY],
  ["a\u00a0b\u2028c\ufeffd\u0085e", 2],
  ["\n\n\nabc", 2],
].map(([t, max], i) => [`chunk ${i}`, "chunk", { text: t, max }]);

const npm: Case[] = ["build", "test"].flatMap((type) =>
  ["linux", "darwin", "win32", "freebsd", ""].map((platform): Case => [`npm ${type} ${platform || "none"}`, "npm", { type, platform }]),
);

const buffer: Case[] = [
  ["throttled updates then finalize", { throttle: 500, finalize: true, steps: [{ update: "a" }, { update: "ab" }, { update: "abc" }, { advance: 499 }, { update: "abcd" }, { advance: 1 }, { advance: 600 }, { update: "abcde" }, { finalize: "done" }, { advance: 1000 }] }],
  ["no finalizer", { throttle: 100, steps: [{ update: "one" }, { finalize: "two" }, { update: "three" }] }],
  ["failing flush", { throttle: 100, finalize: true, steps: [{ update: "bad1" }, { advance: 200 }, { update: "ok" }, { advance: 200 }, { update: "bad2" }, { advance: 200 }, { finalize: "bad3" }] }],
  ["slow flush holds the next", { throttle: 100, finalize: true, steps: [{ update: "slow1" }, { advance: 500 }, { update: "slow2" }, { update: "later" }, { finalize: "end" }, { release: "slow1" }, { advance: 500 }, { release: "slow2" }] }],
  ["slow flush fails", { throttle: 100, steps: [{ update: "slow1" }, { update: "next" }, { release: "slow1", fail: "gone" }, { advance: 500 }] }],
  ["disconnect drops what waits", { throttle: 1000, finalize: true, steps: [{ update: "a" }, { update: "b" }, { disconnect: true }, { advance: 2000 }, { update: "c" }, { finalize: "d" }] }],
  ["same text twice", { throttle: 100, finalize: true, steps: [{ update: "a" }, { advance: 200 }, { update: "a" }, { advance: 200 }, { finalize: "a" }] }],
  ["empty text", { throttle: 0, finalize: true, steps: [{ update: "" }, { update: "" }, { advance: 5 }, { finalize: "" }] }],
  ["finalize twice", { throttle: 100, finalize: true, steps: [{ finalize: "x" }, { finalize: "y" }] }],
].map(([n, i]) => [`buffer ${n}`, "buffer", i] as Case);

const base = { maxRetries: 2, baseDelayMs: 100, maxDelayMs: 250, jitter: false, batchSize: 1, ordering: "fifo", rateLimitBackoffMs: 1000 };
const GO = { process: true };
const queue: Case[] = [
  ["one item", { options: base, steps: [{ enqueue: "a" }, GO, { advance: 10 }] }],
  ["priority order", { options: { ...base, ordering: "priority" }, plans: { a: ["hang"] }, steps: [{ enqueue: "a" }, { enqueue: "b", priority: 1 }, { enqueue: "c", priority: 5 }, { enqueue: "d", priority: 5 }, { enqueue: "e" }, GO, { release: "a" }, GO, { advance: 10 }, GO, GO, GO, GO] }],
  ["retries back off then give up", { options: base, plans: { a: ["x1", "x2", "x3"] }, steps: [{ enqueue: "a" }, GO, { advance: 100 }, { advance: 199 }, { advance: 1 }, { advance: 1000 }, GO, GO] }],
  ["retry succeeds", { options: base, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, GO, { advance: 500 }] }],
  ["rate limited", { options: { ...base, rateLimitBackoffMs: 700 }, plans: { a: ["rate"], b: ["rate:300"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, GO, { advance: 300 }, { advance: 400 }, { advance: 1000 }, GO, GO] }],
  ["backed off are skipped", { options: { ...base, skipBackedOff: true, ordering: "priority" }, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, GO, GO, { advance: 500 }, GO, GO] }],
  ["backed off block", { options: { ...base, skipBackedOff: false, ordering: "priority" }, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, GO, GO, { advance: 500 }, GO, GO] }],
  ["batches", { options: { ...base, batchSize: 2 }, plans: { a: ["hang"], b: ["x1"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, { enqueue: "c" }, { enqueue: "d" }, GO, { release: "a" }, { advance: 1000 }, GO, GO] }],
  ["times out while waiting", { options: { ...base, timeoutMs: 50 }, plans: { a: ["hang"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, GO, { advance: 100 }, { release: "a" }, GO, { advance: 10 }, GO, GO, GO, GO] }],
  ["reject all", { options: base, plans: { a: ["hang"], b: ["x1"] }, steps: [{ enqueue: "a" }, { enqueue: "b" }, { enqueue: "c" }, GO, { rejectAll: "shutting down" }, { release: "a" }, { advance: 500 }] }],
  ["reject retry timers", { options: base, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, GO, { rejectTimers: "going" }, { advance: 500 }] }],
  ["disconnected", { options: base, isConnected: true, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, GO, { disconnect: true }, { advance: 500 }, { enqueue: "b" }, GO] }],
  ["defaults", { options: {}, plans: { a: ["x1", "x2", "x3", "x4"] }, steps: [{ enqueue: "a" }, GO, { advance: 120_000 }] }],
  ["jitter", { options: { ...base, maxRetries: 3, maxDelayMs: 10_000, jitter: true }, plans: { a: ["x1", "x2"] }, steps: [{ enqueue: "a" }, GO, { advance: 5000 }] }],
  ["no retries", { options: { ...base, maxRetries: 0 }, plans: { a: ["x1"] }, steps: [{ enqueue: "a" }, GO] }],
  ["failure while others hang", { options: { ...base, batchSize: 3 }, plans: { a: ["x1"], b: ["hang"], c: ["rate"] }, steps: [{ enqueue: "z" }, { enqueue: "a" }, { enqueue: "b" }, { enqueue: "c" }, GO, { advance: 50 }, { release: "b", fail: "late" }, { advance: 5000 }] }],
].map(([n, i]) => [`queue ${n}`, "queue", i] as Case);

const store: Case[] = [
  ["empty", { steps: [{ load: true }, { close: true }] }],
  ["another table stands", { schema: "CREATE TABLE hub_owners (chat_id TEXT PRIMARY KEY, updated_at INTEGER)", steps: [{ load: true }, { bind: ["1", "web"] }, { prune: [0, 1] }] }],
  ["a table without its key", { schema: "CREATE TABLE hub_owners (chat_id TEXT, channel_type TEXT, updated_at INTEGER)", steps: [{ load: true }, { bind: ["1", "web"] }] }],
  ["a file that is no database", { schema: "PRAGMA user_version = 1", steps: [{ bind: ["1", "web"] }, { load: true }] }],
  ["bind and reload", { steps: [{ bind: ["1", "telegram"] }, { advance: 5 }, { bind: ["2", "web"] }, { bind: ["1", "cli"] }, { load: true }, { close: true }, { store: "b", load: true }] }],
  ["prune by age", { steps: [{ bind: ["old", "web"] }, { advance: 100 }, { bind: ["new", "web"] }, { prune: [50, 100] }, { load: true }] }],
  ["prune by count", { steps: [{ bind: ["a", "web"] }, { advance: 1 }, { bind: ["b", "web"] }, { advance: 1 }, { bind: ["c", "web"] }, { prune: [-10, 2] }, { load: true }, { prune: [-10, 0] }] }],
  ["legacy", { legacy: '{"version":1,"owners":{"b":"web","10":"telegram","2":"cli","x":5,"y":"","z":null,"":"web"}}', steps: [{ load: true }] }],
  ["legacy broken", { legacy: "{not json", steps: [{ load: true }] }],
  ["legacy owners array", { legacy: '{"owners":["web","",7,"cli"]}', steps: [{ load: true }] }],
  ["legacy owners string", { legacy: '{"owners":"ab"}', steps: [{ load: true }] }],
  ["legacy does not overwrite", { legacy: '{"owners":{"1":"old"}}', steps: [{ bind: ["1", "web"] }, { load: true }] }],
  ["legacy array", { legacy: '["web","cli"]', steps: [{ load: true }] }],
  ["legacy null", { legacy: "null", steps: [{ load: true }] }],
  ["legacy number", { legacy: "7", steps: [{ load: true }] }],
  ["legacy string", { legacy: '"ab"', steps: [{ load: true }] }],
  ["closed", { steps: [{ close: true }, { bind: ["1", "web"] }, { load: true }, { prune: [0, 1] }, { close: true }] }],
].map(([n, i]) => [`store ${n}`, "store", i] as Case);

const tg = { name: "telegram", claims: "digits", caps: ["sendTypingIndicator", "sendTypingStop", "editMessage", "startStreamingMessage", "updateStreamingMessage", "finalizeStreamingMessage", "requestConfirmation"] };
const web = { name: "web", claims: "web-", caps: ["sendSystemMessage", "sendAttachment", "broadcastRaw", "broadcastBuildStatus", "sendMarkdownDelivered", "requestConfirmation"] };
const plain = { name: "cli", caps: [] as string[] };
const all3 = [tg, web, plain];
const everything = (id: string) => [
  ["ownerOf", id],
  ["sendText", id, "hello"],
  ["sendMarkdown", id, "**hi**", null],
  ["sendMarkdownDelivered", id, "d"],
  ["sendSystemMessage", id, "sys"],
  ["sendTypingIndicator", id],
  ["typingStop", id],
  ["sendAttachment", id, { type: "file", name: "f" }],
  ["startStreamingMessage", id],
  ["updateStreamingMessage", id, "s1", "t"],
  ["finalizeStreamingMessage", id, "s1", "t"],
  ["editMessage", id, "m1", "t"],
  ["canConfirm", id],
  ["confirm", id, "ok?"],
];
const hub: Case[] = [
  ["one member", { members: [tg], memory: true, steps: [] }],
  ["duplicate names", { members: [tg, tg], memory: true, steps: [] }],
  ["connect and health", { members: all3, memory: true, steps: D(["name"], ["connect"], ["health"], ["disconnect"]) }],
  ["a member fails to connect", { members: [tg, { ...web, connectFails: "no port", disconnectFails: "stuck" }, plain], memory: true, steps: D(["connect"], ["health"]) }],
  ["unhealthy and failing disconnect", { members: [{ ...tg, unhealthy: true }, { ...web, disconnectFails: "stuck" }], memory: true, steps: D(["health"], ["disconnect"]) }],
  ["routes by claim", { members: all3, memory: true, steps: D(...everything("555"), ...everything("web-9")) }],
  ["routes by owner", { members: all3, memory: true, steps: D(["inbound", "cli", "555"], ...everything("555"), ["inbound", "web", "555"], ["ownerOf", "555"], ["names"]) }],
  ["unknown chat", { members: all3, memory: true, steps: D(...everything("???"), ["claims", "???"], ["claims", "12"], ["names"]) }],
  ["claimed by two", { members: [{ ...tg, claims: "web-" }, web], memory: true, steps: D(["ownerOf", "web-1"], ["sendText", "web-1", "x"]) }],
  ["handler failure", { members: all3, memory: true, steps: D(["inbound", "telegram", "boom1"], ["ownerOf", "boom1"]) }],
  ["broadcasts", { members: all3, memory: true, steps: D(["broadcastRaw", "raw"], ["broadcastBuildStatus", { ok: true }], ["claims", "1"]) }],
  ["bind by hand", { members: all3, steps: D(["bindOwner", "c1", "web"], ["bindOwner", "c1", "nope"], ["ownerOf", "c1"], ["names"], ["rows"]) }],
  ["owners survive a restart", { members: all3, steps: D(["inbound", "cli", "aaa"], ["advance", 10], ["inbound", "web", "bbb"], ["inbound", "cli", "aaa"], ["restart"], ["names"], ["ownerOf", "aaa"], ["ownerOf", "bbb"], ["restart", [tg, web]], ["names"], ["ownerOf", "aaa"], ["rows"]) }],
  ["old owners are dropped", { members: all3, steps: D(["inbound", "cli", "aaa"], ["advance", 31 * 24 * 3600 * 1000], ["inbound", "web", "bbb"], ["restart"], ["names"], ["rows"]) }],
].map(([n, i]) => [`hub ${n}`, "hub", i] as Case);

const cli: Case[] = [
  ["banner and lines", { steps: D(["healthy"], ["connect"], ["healthy"], ["line", "  hello  "], ["line", ""], ["line", "   "], ["claims", "cli-local"], ["claims", "x"], ["disconnect"], ["healthy"], ["line", "after"]) }],
  ["commands", { steps: D(["connect"], ["line", "exit"], ["line", "quit"]) }],
  ["slash exit", { steps: D(["connect"], ["line", "/exit"], ["line", "/quit"]) }],
  ["sends", { steps: D(["connect"], ["sendText", "plain"], ["sendText", ""], ["sendMarkdown", "**md**"], ["sendMarkdown", "answer", "run-1"], ["line", "/feedback up"], ["line", "/feedback down"], ["line", "/feedback"], ["line", "/feedback sideways"], ["line", "👍"], ["line", "👎"]) }],
  ["feedback refused", { react: false, steps: D(["connect"], ["sendMarkdown", "answer", "run-1"], ["line", "/feedback up"]) }],
  ["feedback with nothing", { steps: D(["connect"], ["line", "/feedback up"]) }],
  ["streaming", { steps: D(["connect"], ["start"], ["update", "abc"], ["update", "abcdef"], ["update", "ab"], ["finalize", "abcdefgh"], ["start"], ["finalize", ""]) }],
  ["confirmations", { steps: D(["connect"], ["confirm", "go?", ["Yes", "No"], "more"], ["line", "1"], ["confirm", "go2?", ["Yes", "No"]], ["line", "no"], ["confirm", "go3?", ["Yes", "No"]], ["line", "9"], ["confirm", "go4?", ["Yes", "No"]], ["line", ""], ["confirm", "go5?", ["Yes", "No"]], ["line", "2abc"], ["confirm", "go6?", []], ["line", "x"]) }],
  ["confirmation then disconnect", { steps: D(["connect"], ["confirm", "go?", ["Yes"]], ["disconnect"]) }],
  ["confirmation then close", { steps: D(["connect"], ["confirm", "go?", ["Yes"]], ["close"]) }],
  ["handler fails and hangs", { steps: D(["connect"], ["line", "boom"], ["line", "slow1"], ["line", "next"], ["release", "slow1"]) }],
  ["no handler", { noHandler: true, steps: D(["connect"], ["line", "hi"]) }],
  ["long line", { steps: D(["connect"], ["line", "é", 70_000], ["line", "😀", 40_000]) }],
  ["close without listener", { steps: D(["connect"], ["close"], ["advance", 100]) }],
  ["close with listener", { listener: true, steps: D(["connect"], ["close"], ["advance", 100]) }],
  ["disconnect then close", { steps: D(["connect"], ["disconnect"], ["close"]) }],
].map(([n, i]) => [`cli ${n}`, "cli", i] as Case);

const connect = [["connect"], ["advance", 10]];
const telegram: Case[] = [
  ["flood control", { responses: { sendMessage: [{ ok: false, error_code: 429, description: "Too Many Requests", parameters: { retry_after: 2 } }, { ok: false, error_code: 429, description: "Too Many Requests", parameters: { retry_after: "3" } }, { ok: false, error_code: 429, description: "Too Many Requests" }, { ok: false, error_code: 429, description: "Too Many Requests", parameters: { retry_after: 1 } }] }, steps: D(["sendText", "123", "a"], ["advance", 100_000], ["sendText", "123", "b"]) }],
  ["flood control in markdown", { responses: { sendMessage: [{ ok: false, error_code: 429, description: "slow", parameters: { retry_after: 1 } }, { ok: false, error_code: 400, description: "bad entities" }, { ok: false, error_code: 429, description: "slow" }] }, steps: D(["sendMarkdown", "123", "*a", "run"], ["advance", 100_000]) }],
  ["getMe fails", { responses: { getMe: [{ ok: false, error_code: 401, description: "Unauthorized" }] }, steps: D(...connect, ["healthy"], ["disconnect"]) }],
  ["polling unauthorized", { responses: { getUpdates: [{ ok: false, error_code: 401, description: "Unauthorized" }] }, steps: D(...connect, ["healthy"], ["advance", 600_000], ["healthy"], ["disconnect"]) }],
  ["conflicts back off further", { responses: { getUpdates: Array.from({ length: 6 }, () => ({ ok: false, error_code: 409, description: "Conflict" })) }, steps: D(...connect, ["advance", 30_000], ["advance", 30_000], ["advance", 30_000], ["advance", 100_000], ["advance", 300_000], ["advance", 300_000], ["healthy"], ["disconnect"]) }],
  ["delay resets after a start", { responses: { getUpdates: [{ ok: false, error_code: 409, description: "Conflict" }, null, { ok: false, error_code: 409, description: "Conflict" }] }, steps: D(...connect, ["advance", 30_000], ["push", text("a")], ["advance", 30_000], ["advance", 5_000], ["disconnect"]) }],
  ["disconnect while waiting to poll again", { responses: { getUpdates: [{ ok: false, error_code: 409, description: "Conflict" }] }, steps: D(...connect, ["disconnect"], ["advance", 100_000], ["healthy"]) }],
  ["topic message", { steps: D(...connect, ["push", { message: { message_id: 8, date: 1_700_000_100, chat: { id: -100555, type: "supergroup", title: "g", is_forum: true }, from: from(123), message_thread_id: 77, is_topic_message: true, text: "/start", entities: [{ type: "bot_command", offset: 0, length: 6 }] } }], ["push", { message: { message_id: 9, date: 1_700_000_100, chat: { id: -100555, type: "supergroup", title: "g" }, from: from(999), message_thread_id: 77, is_topic_message: true, text: "hi" } }], ["advance", 10], ["disconnect"]) }],
  ["poll told to wait in text", { responses: { getUpdates: [{ ok: false, error_code: 429, description: "slow", parameters: { retry_after: "30" } }] }, steps: D(...connect, ["advance", 10_000], ["healthy"], ["advance", 30_000], ["disconnect"]) }],
  ["connect and stop", { steps: D(["healthy"], ...connect, ["healthy"], ["disconnect"], ["healthy"]) }],
  ["menu fails", { responses: { setMyCommands: [{ ok: false, error_code: 400, description: "Bad Request: no" }] }, steps: D(...connect, ["disconnect"]) }],
  ["polling conflict recovers", { responses: { getUpdates: [{ ok: false, error_code: 409, description: "Conflict: other" }] }, steps: D(...connect, ["healthy"], ["advance", 30_000], ["healthy"], ["disconnect"]) }],
  ["poll retries", { responses: { getUpdates: ["netfail", { ok: false, error_code: 500, description: "down" }, { ok: false, error_code: 429, description: "slow", parameters: { retry_after: 2 } }] }, steps: D(...connect, ["advance", 200_000], ["disconnect"]) }],
  ["claims", { steps: D(["claims", "123"], ["claims", "-100123"], ["claims", "0"], ["claims", "abc"], ["claims", "1e3"], ["claims", "4503599627370496"], ["claims", "4503599627370495"], ["claims", "123.0"], ["claims", " 1"]) }],
  ["send text in parts", { steps: D(["sendText", "123", ["ab ", 1500]], ["sendText", "123", ["x", 4001]], ["sendText", "123", ""], ["sendText", "123", "   "], ["sendText", "abc", "q"]) }],
  ["send markdown", { steps: D(["sendMarkdown", "123", "*bold* _it_ `code` [a](b) # h. - 1!"], ["sendMarkdown", "123", ["*a* ", 1500]], ["sendMarkdown", "123", ""]) }],
  ["markdown refused falls back", { responses: { sendMessage: [{ ok: false, error_code: 400, description: "Bad Request: can't parse entities" }] }, steps: D(["sendMarkdown", "123", "*x"]) }],
  ["both refused", { responses: { sendMessage: [{ ok: false, error_code: 400, description: "a" }, { ok: false, error_code: 400, description: "b" }] }, steps: D(["sendMarkdown", "123", "*x"], ["sendText", "123", "next"]) }],
  ["sends keep order per chat", { responses: { sendMessage: ["hang"] }, steps: D(["sendText", "1", "a"], ["sendText", "1", "b"], ["sendText", "2", "c"], ["disconnect"], ["sendText", "1", "d"]) }],
  ["send failure mid chain", { responses: { sendMessage: [null, { ok: false, error_code: 403, description: "blocked" }] }, steps: D(["sendText", "1", ["y", 9000]], ["sendText", "1", "after"]) }],
  ["send retried", { responses: { sendMessage: ["netfail", { ok: false, error_code: 502, description: "gw" }] }, steps: D(["sendText", "1", "r"], ["advance", 100_000]) }],
  ["typing", { responses: { sendChatAction: [null, { ok: false, error_code: 400, description: "no" }] }, steps: D(["typing", "123"], ["typing", "123"], ["typing", "zz"]) }],
  ["streaming", { steps: D(["start", "123"], ["update", "123", "100", "part"], ["update", "123", "100", ["z", 5000]], ["finalize", "123", "100", "*done*"], ["finalize", "123", "100", ["w ", 3000]], ["finalize", "123", "abc", "x"], ["update", "123", "abc", ""]) }],
  ["streaming refused", { responses: { sendMessage: [{ ok: false, error_code: 400, description: "n" }], editMessageText: [{ ok: false, error_code: 400, description: "Bad Request: message is not modified" }, { ok: false, error_code: 400, description: "a" }, { ok: false, error_code: 400, description: "b" }] }, steps: D(["start", "123"], ["update", "123", "5", "t"], ["finalize", "123", "5", "t"], ["finalize", "123", "5", "t"]) }],
  ["text message", { steps: D(...connect, ["push", text("hello")], ["push", message({ text: "re", reply_to_message: { message_id: 3, date: 1, chat: chat(123), text: "orig" } })], ["advance", 10], ["disconnect"]) }],
  ["unauthorised", { steps: D(...connect, ["push", text("hi", 999, 999)], ["push", command("/start", 999, 999)], ["push", click("confirm_x:0", 999)], ["advance", 10], ["disconnect"]) }],
  ["no handler", { noHandler: true, steps: D(...connect, ["push", text("hello")], ["push", command("/status")], ["advance", 10], ["disconnect"]) }],
  ["handler throws", { steps: D(...connect, ["push", text("boom")], ["push", command("/goal boom now")], ["push", text("after")], ["advance", 10], ["disconnect"]) }],
  ["commands", { steps: D(...connect, ["push", command("/start")], ["push", command("/help")], ["push", command("/status")], ["push", command("/goal  build  it ")], ["push", command("/model@strada_test_bot list")], ["push", command("/model@other_bot list")], ["push", command("/unknown arg")], ["push", text("/status")], ["advance", 10], ["disconnect"]) }],
  ["all menu commands", { steps: D(...connect, ...["campaign", "measure", "guardian", "tasks", "cancel", "autonomous", "daemon", "retry", "continue"].map((c) => ["push", command(`/${c} a`)]), ["advance", 10], ["disconnect"]) }],
  ["feedback", { steps: D(...connect, ["push", command("/feedback up")], ["sendMarkdown", "123", "answer", "run-7"], ["push", command("/feedback up")], ["push", command("/feedback down")], ["push", command("/feedback")], ["push", command("/feedback sideways")], ["push", text("👍")], ["push", text("👎")], ["advance", 10], ["disconnect"]) }],
  ["feedback without port", { noFeedback: true, steps: D(...connect, ["push", command("/feedback up")], ["advance", 10], ["disconnect"]) }],
  ["thumbs reaction", { steps: D(...connect, ["sendMarkdown", "123", "answer", "run-7"], ["push", { message_reaction: { chat: chat(123), message_id: 100, user: from(123), date: 1, old_reaction: [], new_reaction: [{ type: "emoji", emoji: "👍" }] } }], ["advance", 10], ["disconnect"]) }],
  ["rate limited", { rate: { messagesPerMinute: 2 }, steps: D(...connect, ["push", text("1")], ["push", text("2")], ["push", text("3")], ["push", command("/status")], ["advance", 60_000], ["push", text("4")], ["advance", 10], ["disconnect"]) }],
  ["one chat waits, another goes", { steps: D(...connect, ["push", text("slow1")], ["push", text("second")], ["push", text("other", 456, 456)], ["advance", 10], ["release", "slow1"], ["advance", 10], ["disconnect"]) }],
  ["confirmation by click", { steps: D(...connect, ["confirm", "123", "Deploy *now*?", ["Yes", "No"], "123", "details_here"], ["push", click(`${U}:1`)], ["advance", 10], ["push", click(`${U}:0`)], ["advance", 10], ["disconnect"]) }],
  ["confirmation asked in a turn", { steps: D(...connect, ["push", text("ask proceed?")], ["advance", 10], ["push", click(`${U}:0`)], ["advance", 10], ["disconnect"]) }],
  ["confirmation wrong user", { steps: D(...connect, ["confirm", "123", "q", ["A", "B"], "123"], ["push", click(`${U}:0`, 456)], ["push", click(`${U}:7`)], ["push", click(`${U}:x`)], ["push", click("confirm_nothing:0")], ["push", click("other:data")], ["push", click(`${U}:1`, 123, null)], ["advance", 10], ["disconnect"]) }],
  ["confirmation times out", { steps: D(...connect, ["confirm", "123", "q", ["A"]], ["advance", 300_000], ["push", click(`${U}:0`)], ["advance", 10], ["disconnect"]) }],
  ["confirmation then disconnect", { steps: D(...connect, ["confirm", "123", "q", ["A"]], ["disconnect"]) }],
  ["confirmation send fails", { responses: { sendMessage: [{ ok: false, error_code: 400, description: "n" }, { ok: false, error_code: 400, description: "m" }] }, steps: D(["confirm", "123", "q", ["A"]]) }],
  ["confirmation long", { steps: D(["confirm", "123", ["q ", 3000], ["A", "B"], "123", "d"], ["advance", 300_000]) }],
  [
    "photo",
    {
      paths: { small: "photos/s.jpg", big: "photos/big.jpg" },
      files: { "photos/big.jpg": { data: jpg, mimeType: "image/jpeg" } },
      steps: D(...connect, ["push", message({ photo: [{ file_id: "small" }, { file_id: "big" }], caption: "look" })], ["push", message({ photo: [{ file_id: "big" }] })], ["advance", 10], ["disconnect"]),
    },
  ],
  [
    "documents",
    {
      paths: { a: "documents/a.txt", b: "documents/b.png", c: "documents/c.bin" },
      files: {
        "documents/a.txt": { data: txt, mimeType: "text/plain" },
        "documents/b.png": { data: png, mimeType: "image/png" },
        "documents/c.bin": { data: txt, mimeType: "application/octet-stream" },
        undefined: { data: txt, mimeType: "text/plain" },
      },
      steps: D(
        ...connect,
        ["push", message({ document: { file_id: "a", file_name: "a.txt", mime_type: "text/plain" } })],
        ["push", message({ document: { file_id: "b" }, caption: "c" })],
        ["push", message({ document: { file_id: "b", file_name: "fake.jpg", mime_type: "image/jpeg" } })],
        ["push", message({ document: { file_id: "c", file_name: "c.bin", mime_type: "application/x-msdownload" } })],
        ["push", message({ document: { file_id: "nopath", file_name: "n.txt", mime_type: "text/plain" } })],
        ["push", message({ document: { file_id: "gone", file_name: "g.txt" }, caption: "keep this" })],
        ["advance", 10],
        ["disconnect"],
      ),
    },
  ],
  [
    "video voice audio",
    {
      paths: { v: "videos/v.mp4", o: "voice/o.oga", m: "music/m.mp3" },
      files: {
        "videos/v.mp4": { data: txt, mimeType: "video/mp4", size: 999_999_999 },
        "voice/o.oga": { data: txt, mimeType: "audio/ogg" },
        "music/m.mp3": { fail: "reset by peer" },
      },
      steps: D(...connect, ["push", message({ video: { file_id: "v", mime_type: "video/mp4" } })], ["push", message({ voice: { file_id: "o" } })], ["push", message({ audio: { file_id: "m" }, caption: "song" })], ["advance", 10], ["disconnect"]),
    },
  ],
  ["getFile refused", { responses: { getFile: [{ ok: false, error_code: 400, description: "file is too big" }] }, steps: D(...connect, ["push", message({ document: { file_id: "x", file_name: "big.zip" }, caption: "c" })], ["advance", 10], ["disconnect"]) }],
  ["media over the rate", { rate: { messagesPerMinute: 1 }, steps: D(...connect, ["push", text("1")], ["push", message({ voice: { file_id: "o" } })], ["advance", 10], ["disconnect"]) }],
  ["other updates", { steps: D(...connect, ["push", message({ sticker: { file_id: "s" } })], ["push", { edited_message: message({ text: "e" }).message }], ["push", { channel_post: { message_id: 1, date: 1, chat: chat(-1, "channel"), text: "p" } }], ["advance", 10], ["disconnect"]) }],
  ["disconnect while a turn runs", { steps: D(...connect, ["push", text("slow1")], ["push", text("queued")], ["advance", 10], ["disconnect"], ["release", "slow1"], ["advance", 10]) }],
].map(([n, i]) => [`telegram ${n}`, "telegram", i] as Case);

// Answers and updates of shapes Telegram does not promise, and calls that run into each other.
const api = (result: unknown) => ({ ok: true, result });
const code = (error_code: unknown, more: object = {}) => ({ ok: false, error_code, description: "no", ...more });
const three = <T>(value: T) => [value, value, value];
const odd: Case[] = [
  ["connects together", { steps: [{ do: ["connect"], now: true }, { do: ["connect"], now: true }, ...D(["advance", 10], ["healthy"], ["disconnect"])] }],
  ["connects together, getMe refused", { responses: { getMe: [code(401)] }, steps: [{ do: ["connect"], now: true }, { do: ["connect"], now: true }, ...D(["advance", 10], ["healthy"])] }],
  ["connect and disconnect together", { steps: [{ do: ["connect"], now: true }, { do: ["disconnect"], now: true }, ...D(["advance", 10], ["healthy"], ["disconnect"], ["advance", 10])] }],
  ["getMe without a result", { responses: { getMe: [{ ok: true }] }, steps: D(["connect"], ["healthy"], ["connect"], ["healthy"], ["disconnect"]) }],
  ["getMe null", { responses: { getMe: [api(null)] }, steps: D(["connect"], ["healthy"]) }],
  ["bot without a name", { responses: { getMe: [api({ id: 1 })] }, steps: D(...connect, ["push", command("/start")], ["push", command("/start@undefined")], ["advance", 10], ["disconnect"]) }],
  ["command without text", { steps: D(...connect, ["push", message({ entities: [{ type: "bot_command", offset: 0, length: 6 }], photo: [{ file_id: "q" }] })], ["push", message({ text: null, caption: "/start", entities: [{ type: "bot_command", offset: 0, length: 6 }] })], ["advance", 10], ["disconnect"]) }],
  ["feedback on a null message", { steps: D(...connect, ["push", message({ text: "/feedback up", entities: [{ type: "bot_command", offset: 0, length: 9 }], reply_to_message: { message_id: null } })], ["advance", 10], ["disconnect"]) }],
  ["polls without a result", { responses: { getUpdates: [{ ok: true }, { ok: true }, api([]), api(null)] }, steps: D(["connect"], ["advance", 10], ["healthy"], ["disconnect"]) }],
  ["update without an id", { responses: { getUpdates: [api([text("noid")])] }, steps: D(...connect, ["disconnect"]) }],
  ["update null", { responses: { getUpdates: [api([null])] }, steps: D(...connect, ["healthy"], ["disconnect"]) }],
  ["sent messages of any shape", { responses: { sendMessage: [api(null), { ok: true }, api({}), api({ message_id: null }), api({ message_id: "8" }), api(null), api({ message_id: "9" }), api({ message_id: 1.5 })] }, steps: D(...Array.from({ length: 5 }, () => ["start", "1"]), ...three(["sendMarkdown", "1", "a", "run"])) }],
  ["refusals of any shape", { responses: { sendMessage: [{}, { ok: 0 }, code("429"), code(null, { description: null }), code(400, { description: 5 })] }, steps: D(...Array.from({ length: 5 }, () => ["sendText", "1", "a"])) }],
  ["file paths null", { files: { null: { data: png, mimeType: "image/png" } }, responses: { getFile: three(api({ file_path: null })) }, steps: D(...connect, ["push", message({ photo: [{ file_id: "x" }] })], ["push", message({ video: { file_id: "x" } })], ["push", message({ document: { file_id: "x" } })], ["advance", 10], ["disconnect"]) }],
  ["files null", { responses: { getFile: [api(null), { ok: true }] }, steps: D(...connect, ["push", message({ voice: { file_id: "x" } })], ["push", message({ document: { file_id: "x", file_name: "n" }, caption: "c" })], ["advance", 10], ["disconnect"]) }],
].map(([n, i]) => [`telegram ${n}`, "telegram", i] as Case);
odd.push(["hub attachments with an address or a size", "hub", { members: [{ name: "a", caps: [], claims: "1" }, { name: "b", caps: [], claims: "2" }], steps: D(["sendAttachment", "1", { type: "image", name: "n", size: 0 }], ["sendAttachment", "2", { type: "image", name: "n", size: 1.5, url: "" }], ["sendAttachment", "1", { type: "file", name: "", url: "http://u", size: 3 }]) }]);

export const scenarios: Case[] = [...chunk, ...npm, ...buffer, ...queue, ...store, ...hub, ...cli, ...telegram, ...odd];

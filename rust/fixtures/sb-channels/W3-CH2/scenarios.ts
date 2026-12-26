// The scenarios of the recording. All names, ids and texts are invented.
import type { Case } from "./types.js";

type Step = { do: unknown[]; now?: boolean };

export function scenarios(): Case[] {
  const cases: Case[] = [];
  const S = (...steps: unknown[][]): Step[] => steps.map((s) => ({ do: s }));
  const now = (...steps: unknown[][]): Step[] => steps.map((s) => ({ do: s, now: true }));
  const add = (name: string, input: object) => cases.push([name, "scenario", input]);
  const adv = (ms: number) => ["advance", ms];
  const long = (n: number, c = "x") => c.repeat(n);
  const words = (n: number) => Array.from({ length: n }, (_, i) => `word${i}`).join(" ");

  // ---- connecting ----
  add("connect and disconnect", { steps: S(["health"], ["connect"], ["health"], ["disconnect"], ["health"]) });
  add("connect registers guild commands", { guildId: "g1", commands: true, steps: S(["connect"], adv(10), ["disconnect"]) });
  add("connect registers global commands", { commands: true, steps: S(["connect"], adv(10)) });
  add("empty guild id is global", { guildId: "", commands: true, steps: S(["connect"], adv(10)) });
  add("registration fails", { commands: true, plans: { put: ["Missing Access"] }, steps: S(["connect"], adv(10), ["health"]) });
  add("no user after login", { commands: true, user: null, steps: S(["connect"], adv(10)) });
  add("user without a name", { user: { id: "app1", tag: null }, steps: S(["connect"], ["ready"]) });
  add("login fails", { plans: { login: ["An invalid token was provided."] }, steps: S(["connect"], ["health"]) });
  add("destroy fails", { plans: { destroy: ["gone"] }, steps: S(["connect"], ["disconnect"], ["health"]) });
  add("not ready is not healthy", { ready: false, steps: S(["connect"], ["health"]) });
  add("claims", { steps: S(...["1203456789012345678", "81384788765712384", "123456789", "-1001234567890", "12345678901234567", "123456789012345678901", "1234567890123456x", "cli-local", ""].map((id) => ["claims", id])) });

  // ---- client events ----
  add("client events", {
    steps: S(["ready"], ["error", "socket hang up"], ["warn", "slow down"], ["shardDisconnect", 4000, 0], ["shardDisconnect", null, 1], ["shardReconnecting", 0], ["shardResume", 0, 7], ["health"]),
  });
  add("invalidated logs in again", { steps: S(["connect"], ["invalidated"], ["health"], adv(999), adv(1), ["health"]) });
  add("invalidated twice schedules once", { steps: S(["invalidated"], ["invalidated"], adv(1000), ["health"]) });
  add("relogin backs off and gives up", {
    plans: { login: Array(12).fill("no route") },
    steps: S(["invalidated"], adv(1000), adv(2000), adv(4000), adv(8000), adv(16000), adv(32000), adv(60000), adv(60000), adv(60000), adv(60000), ["invalidated"], adv(60000)),
  });
  add("ready cancels the pending relogin", { plans: { login: ["no route"] }, steps: S(["invalidated"], ["ready"], adv(5000), ["invalidated"], adv(1000)) });
  add("disconnect cancels the relogin", { steps: S(["invalidated"], ["disconnect"], adv(5000), ["invalidated"], adv(5000)) });
  add("disconnect while relogin hangs", { plans: { login: ["hang"] }, steps: S(["invalidated"], adv(1000), ["disconnect"], ["release", "login"], ["health"]) });
  add("disconnect while relogin fails", { plans: { login: ["hang"] }, steps: S(["invalidated"], adv(1000), ["disconnect"], ["release", "login", "closed"], adv(5000)) });

  // ---- text ----
  add("send text", { steps: S(["connect"], ["sendText", "c1", "Hello"], adv(100)) });
  add("send before connect waits for the interval", { steps: S(["sendText", "c1", "a"], adv(99), adv(1)) });
  add("send long text in chunks", { steps: S(["connect"], ["sendText", "c1", long(5000)], adv(1000)) });
  add("send long words", { steps: S(["sendText", "c1", words(700)], adv(1000)) });
  add("send astral text at the cut", { steps: S(["sendText", "c1", long(1999, "a") + "😀" + long(10, "b")], adv(1000)) });
  add("send empty and blank", { steps: S(["sendText", "c1", ""], ["sendText", "c1", "   \n "], adv(100)) });
  add("send to a channel that is not text", { channels: { c1: "nontext" }, steps: S(["connect"], ["sendText", "c1", "hi"], adv(100), adv(1000), adv(2000), adv(100)) });
  add("send to a missing channel", { channels: { c1: "missing" }, steps: S(["connect"], ["sendText", "c1", "hi"], adv(100), adv(1000), adv(2000)) });
  add("send to an unknown channel", { steps: S(["connect"], ["sendText", "zz", "hi"], adv(100), adv(1000), adv(2000)) });
  add("send retries and keeps order", { plans: { "send:c1": ["flaky", "flaky"] }, steps: S(["connect"], ["sendText", "c1", "one"], ["sendText", "c1", "two"], adv(100), adv(1000), adv(2000), adv(100)) });
  add("send gives up after three", { plans: { "send:c1": ["x1", "x2", "x3"] }, steps: S(["connect"], ["sendText", "c1", "one"], ["sendText", "c1", "two"], adv(100), adv(1000), adv(2000), adv(100)) });
  add("retry while disconnected is rejected", { plans: { "send:c1": ["x1"] }, steps: S(["sendText", "c1", "one"], adv(100), adv(1000), adv(1000)) });
  add("rate limited with a wait", { plans: { "send:c1": [{ message: "You are being rate limited", status: 429, retryAfter: 700 }] }, steps: S(["connect"], ["sendText", "c1", "one"], adv(100), adv(500), adv(200), adv(100)) });
  add("rate limited without a wait", { plans: { "send:c1": [{ message: "429", status: 429 }] }, steps: S(["connect"], ["sendText", "c1", "one"], adv(100), adv(4900), adv(200), adv(100)) });
  add("another status is a plain failure", { plans: { "send:c1": [{ message: "Missing Permissions", status: 403, retryAfter: 9000 }] }, steps: S(["connect"], ["sendText", "c1", "one"], adv(100), adv(1000), adv(100)) });
  add("queued too long times out", { plans: { "send:c1": ["hang"] }, steps: S(["connect"], ["sendText", "c1", "one"], ["sendText", "c1", "two"], adv(100), adv(31000), ["release", "send:c1"], adv(200)) });
  add("batch of five a pass", { steps: S(["connect"], ...[1, 2, 3, 4, 5, 6, 7].map((i) => ["sendText", "c1", `m${i}`]), adv(100), adv(100)) });
  add("disconnect rejects what waits", { plans: { "send:c1": ["x1"] }, steps: S(["connect"], ["sendText", "c1", "one"], adv(100), ["sendText", "c1", "two"], ["disconnect"], adv(5000)) });
  add("disconnect during a send", { plans: { "send:c1": ["hang"] }, steps: S(["connect"], ["sendText", "c1", "one"], ["sendText", "c1", "two"], adv(100), ["disconnect"], ["release", "send:c1"], adv(500)) });

  // ---- markdown ----
  add("markdown is formatted and recorded", { steps: S(["connect"], ["sendMarkdown", "c1", "# Title\n\n\n\n1.first\n>quote\n```cs\n  code  \n```", "run-1"], adv(100)) });
  add("long markdown records each message", { steps: S(["connect"], ["sendMarkdown", "c1", "a ".repeat(1500), "run-2"], ["sendMarkdown", "c1", "a notice"], adv(1000)) });
  add("markdown without a feedback port", { feedback: false, steps: S(["connect"], ["sendMarkdown", "c1", "**b**", "run-3"], adv(100)) });
  add("markdown that formats to nothing", { steps: S(["sendMarkdown", "c1", "  \n\n\n ", "run-4"], adv(100)) });

  // ---- typing and threads ----
  add("typing", { channels: { c1: "text", v: "voice", d: "dm", n: "nontext", m: "missing" }, steps: S(["typing", "c1"], ["typing", "v"], ["typing", "d"], ["typing", "n"], ["typing", "m"], ["typing", "zz"]) });
  add("typing fails", { plans: { "typing:c1": ["no"] }, steps: S(["typing", "c1"]) });
  add("create thread", { steps: S(["connect"], ["createThread", "c1", "Topic", null], ["createThread", "c1", long(150, "t"), 60], adv(500)) });
  add("thread name cut inside a pair", { steps: S(["createThread", "c1", long(99, "a") + "😀", null], adv(200)) });
  add("thread where there are none", { channels: { v: "voice", n: "nontext", t: "thread" }, steps: S(["connect"], ["createThread", "v", "T", null], adv(100), adv(1000), adv(2000), ["createThread", "n", "T", null], adv(100), adv(1000), adv(2000), ["createThread", "t", "T", null], adv(100), adv(1000), adv(2000)) });
  add("send in thread", { channels: { t: "thread", c1: "text" }, steps: S(["sendInThread", "t", "Thread message", false], ["sendInThread", "t", "# H", true], ["sendInThread", "t", "# H", false], ["sendInThread", "t", long(4100), false], adv(1000)) });
  add("send in what is no thread", { channels: { c1: "text", m: "missing" }, steps: S(["sendInThread", "c1", "x", false], ["sendInThread", "m", "x", false], ["sendInThread", "zz", "x", false], ["sendInThread", "c1", "  ", false], adv(100)) });
  add("send in thread fails half way", { channels: { t: "thread" }, plans: { "send:t": ["ok", "boom"] }, steps: S(["sendInThread", "t", long(4100), false], adv(1000)) });

  // ---- confirmations ----
  const ID = "confirm_000000010000";
  const click = (custom: string, extra: object = {}) => ["interaction", { type: "button", id: "i1", channel: "c1", user: "u1", customId: custom, ...extra }];
  const ask = (options: string[] = ["Yes", "No"], details: string | null = null, user: string | null = null, question = "Proceed?") => ["confirm", "c1", question, options, details, user];
  add("confirm and click", { steps: S(["connect"], ask(), adv(100), click(`${ID}:1`), ["health"]) });
  add("confirm with details", { steps: S(ask(["A"], "because", "u1"), adv(100), click(`${ID}:0`)) });
  add("confirm wrong index then right", { steps: S(ask(), adv(100), click(`${ID}:2`), click(`${ID}:999`), click(`${ID}:1000`), click(`${ID}`), click(`:0`), click(`${ID}:x`), click(`${ID}:0`), click(`${ID}:0`)) });
  add("confirm from another channel and user", { steps: S(ask(["Yes"], null, "u1"), adv(100), click(`${ID}:0`, { channel: "c2" }), click(`${ID}:0`, { user: "u2" }), click(`${ID}:0`, { user: "stranger" }), click(`${ID}:0`, { user: "stranger", roles: ["r1"] }), click(`${ID}:0`)) });
  add("confirm empty user id binds nobody", { steps: S(ask(["Yes"], "", ""), adv(100), click(`${ID}:0`, { user: "u2" })) });
  add("confirm unanswered", { steps: S(["connect"], ask(), adv(100), adv(119900), adv(1), click(`${ID}:0`)) });
  add("confirm timeout before the send", { plans: { "send:c1": ["hang"] }, steps: S(["connect"], ask(), adv(100), adv(120000), ["release", "send:c1"], adv(100)) });
  add("confirm that cannot be sent", { channels: { c1: "nontext" }, steps: S(["connect"], ask(), adv(100), adv(1000), adv(2000), click(`${ID}:0`)) });
  add("confirm send fails then works", { plans: { "send:c1": ["flaky"] }, steps: S(["connect"], ask(), adv(100), adv(1000), adv(100), click(`${ID}:0`)) });
  add("confirm empty option", { steps: S(["connect"], ask(["a", ""]), adv(100), adv(1000), adv(2000)) });
  add("confirm empty question", { steps: S(["connect"], ask(["a"], null, null, ""), adv(100), adv(1000), adv(2000)) });
  add("confirm no options", { steps: S(["connect"], ask([]), adv(100)) });
  add("confirm many long options", { steps: S(ask(Array.from({ length: 28 }, (_, i) => `${i} ${long(100, "o")}`), long(3000, "d"), null, "Plan step. ".repeat(600)), adv(100), click(`${ID}:27`)) });
  add("confirm cut inside a pair", { steps: S(ask([long(78, "a") + "😀😀"], long(1022, "d") + "😀😀", null, long(4094, "q") + "😀😀"), adv(100), click(`${ID}:0`)) });
  add("confirm pending at disconnect", { steps: S(["connect"], ask(), ask(["B"]), adv(100), ["disconnect"], adv(100)) });
  add("confirm queued at disconnect", { steps: now(ask(), ["disconnect"]) });
  add("confirm update fails", { plans: { "iupdate:i1": ["expired"] }, steps: S(ask(), adv(100), click(`${ID}:0`)) });
  add("unauthorized click reply fails", { plans: { "ireply:i1": ["expired"] }, steps: S(click(`${ID}:0`, { user: "stranger" })) });
  add("an interaction of another kind", { steps: S(["interaction", { type: "modal", id: "i1", channel: "c1", user: "u1" }]) });

  // ---- streaming ----
  add("stream", { steps: S(["connect"], ["startStream", "c1"], ["update", 0, "Hel"], ["update", 0, "Hello"], adv(1000), ["update", 0, "Hello wo"], ["finalize", 0, "# Hello world"], ["update", 0, "late"], ["finalize", 0, "again"], adv(2000)) });
  add("stream preview is cut", { steps: S(["startStream", "c1"], adv(100), ["update", 0, long(2500)], ["update", 0, ""], adv(1000), ["finalize", 0, long(4500)], adv(1000)) });
  add("stream starts with empty text", { steps: S(["startStream", "c1"], adv(100), ["update", 0, ""], adv(1000)) });
  add("stream in no text channel", { channels: { c1: "nontext", m: "missing" }, steps: S(["startStream", "c1"], ["startStream", "m"], ["startStream", "zz"], adv(500)) });
  add("stream placeholder fails", { plans: { "send:c1": ["no"] }, steps: S(["startStream", "c1"], adv(500)) });
  add("stream preview edit fails", { plans: { "edit:m1": ["gone"] }, steps: S(["startStream", "c1"], adv(100), ["update", 0, "a"], adv(1000)) });
  add("stream final edit fails", { plans: { "edit:m1": ["gone"] }, steps: S(["startStream", "c1"], adv(100), ["finalize", 0, long(4100)], adv(1000)) });
  add("stream final edit and send fail", { plans: { "edit:m1": ["gone"], "send:c1": ["ok", "no"] }, steps: S(["startStream", "c1"], adv(100), ["finalize", 0, "done"], adv(1000), ["finalize", 0, "again"]) });
  add("stream overflow send fails", { plans: { "send:c1": ["ok", "no"] }, steps: S(["startStream", "c1"], adv(100), ["finalize", 0, long(4100)], adv(1000), ["update", 0, "x"]) });
  add("stream finalized with nothing", { steps: S(["startStream", "c1"], adv(100), ["finalize", 0, "  "], adv(100), ["finalize", 0, "x"], adv(100)) });
  add("unknown stream", { steps: S(["update", 3, "a"], ["finalize", 3, "b"]) });
  add("disconnect ends streams", { plans: { "edit:m1": ["gone"] }, steps: S(["connect"], ["startStream", "c1"], adv(100), ["startStream", "c1"], adv(100), ["update", 0, "a"], ["update", 0, "b"], ["disconnect"], adv(3000)) });
  add("stream started during disconnect is ended too", { plans: { "edit:m1": ["hang"] }, steps: S(["connect"], ["startStream", "c1"], adv(100), ["disconnect"], ["startStream", "c1"], adv(100), ["release", "edit:m1"], adv(100)) });

  // ---- messages ----
  const msg = (extra: object = {}) => ["message", { id: "d1", channel: "c1", author: "u1", content: "hello", at: 5, ...extra }];
  add("message reaches the handler", { steps: S(msg(), msg({ reference: "d0" })) });
  add("message from a bot", { steps: S(msg({ bot: true })) });
  add("message from a stranger", { steps: S(msg({ author: "stranger" }), msg({ author: "stranger", roles: ["zz"] }), msg({ author: "stranger", roles: ["zz", "r1"] })) });
  add("stranger reply fails", { plans: { "reply:d1": ["no"] }, steps: S(msg({ author: "stranger" })) });
  add("slash text is ignored", { steps: S(msg({ content: "/status" }), msg({ content: " /status" }), msg({ content: "" })) });
  add("no handler", { noHandler: true, steps: S(msg()) });
  add("handler throws", { handler: ["throw:ECONNREFUSED 10.0.0.1", "throw:429 rate limit", "throw:boom"], steps: S(msg(), msg(), msg()) });
  add("typing fails before the handler", { plans: { "typing:c1": ["no"] }, steps: S(msg()) });
  add("error reply fails", { handler: ["throw:boom"], plans: { "reply:d1": ["closed"] }, steps: S(msg()) });
  add("channel without typing", { steps: S(msg({ noTyping: true }), msg({ textBased: false })) });
  add("long message is cut", { steps: S(msg({ content: long(15799) + "😀" + long(400) })) });
  add("handler replies", { handler: ["send:pong"], steps: S(msg(), adv(200)) });

  const file = (name: string | null, contentType: string | null, size: number, url = `https://cdn.invalid/${name}`) => ({ name, url, contentType, size });
  const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]).toString("base64");
  const pdf = Buffer.from("%PDF-1.4 invented").toString("base64");
  const down = (name: string, data: string, mimeType: string) => ({ [`https://cdn.invalid/${name}`]: { data, mimeType } });
  add("image with bytes", { downloads: down("a.png", png, "image/png"), steps: S(msg({ attachments: [file("a.png", "image/png", 10)] })) });
  add("image without bytes", { steps: S(msg({ attachments: [file("a.png", "image/png", 10)] })) });
  add("image whose bytes lie", { downloads: down("a.png", pdf, "image/png"), steps: S(msg({ attachments: [file("a.png", "image/png", 10)] })) });
  add("image download throws", { plans: { "download:https://cdn.invalid/a.png": ["timeout"] }, steps: S(msg({ attachments: [file("a.png", "image/png", 10)] })) });
  add("video is not downloaded", { steps: S(msg({ attachments: [file("c.mp4", "video/mp4", 999)] })) });
  add("document with bytes", { downloads: down("g.pdf", pdf, "application/pdf"), steps: S(msg({ content: "build it", attachments: [file("g.pdf", "application/pdf", 17)] })) });
  add("document without bytes", { steps: S(msg({ attachments: [file("g.pdf", "application/pdf", 17)] })) });
  add("document whose bytes lie", { downloads: down("g.pdf", png, "application/pdf"), steps: S(msg({ attachments: [file("g.pdf", "application/pdf", 17)] })) });
  add("document with no url", { steps: S(msg({ attachments: [file("g.pdf", "application/pdf", 17, "")] })) });
  add("refused types", { steps: S(msg({ attachments: [file("a.zip", "application/zip", 5), file(null, null, 5), file("big.png", "image/png", 99999999999)] })) });
  add("one refused stops all", { steps: S(msg({ content: "see", attachments: [file("a.png", "image/png", 10), file("b.docx", "application/vnd.invented", 10)] })) });
  add("refusal reply fails", { plans: { "reply:d1": ["no"] }, steps: S(msg({ attachments: [file("a.zip", "application/zip", 5)] })) });
  add("attachments without a handler", { noHandler: true, steps: S(msg({ attachments: [file("a.png", "image/png", 10)] })) });

  // ---- reactions ----
  const react = (extra: object = {}) => ["reaction", { message: "d9", channel: "c1", user: "u1", emoji: "👍", ...extra }];
  add("reactions", { steps: S(react(), react({ emoji: "👎" }), react({ emoji: "thumbsup" }), react({ emoji: "thumbsdown" }), react({ emoji: "🎉" }), react({ emoji: null }), react({ bot: true })) });
  add("reaction without a port", { feedback: false, steps: S(react()) });
  add("partial reaction", { steps: S(react({ partial: true }), react({ partial: true, emoji: "🎉" })) });
  add("partial reaction that cannot be fetched", { plans: { "reaction.fetch:d9": ["Unknown Message"] }, steps: S(react({ partial: true })) });
  add("reaction from members", { steps: S(react({ user: "x", guild: true, cached: { x: ["r1"] } }), react({ user: "y", guild: true, members: { y: ["r1"] } }), react({ user: "z", guild: true, members: { z: ["no"] } }), react({ user: "w", guild: true }), react({ user: "v" })) });

  // ---- slash commands ----
  const slash = (command: string, options: [string, number, unknown][] = [], extra: object = {}) =>
    ["interaction", { type: "chat", id: "i1", channel: "c1", user: "u1", command, options: options.map(([name, type, value]) => ({ name, type, value })), ...extra }];
  add("ask", { steps: S(slash("ask", [["question", 3, "What is it?"]])) });
  add("analyze", { steps: S(slash("analyze")) });
  add("generate", { steps: S(slash("generate", [["type", 3, "module"], ["name", 3, "Inventory"]]), slash("generate", [["type", 3, "system"], ["name", 3, "Spawn"], ["description", 3, "spawns things"]]), slash("generate", [["type", 3, "system"], ["name", 3, "Spawn"], ["description", 3, ""]])) });
  add("autonomous", { steps: S(slash("autonomous", [["action", 3, "on"], ["hours", 4, 24]]), slash("autonomous", [["action", 3, "off"], ["hours", 4, 0]]), slash("autonomous", [["action", 3, "status"]])) });
  add("model", { steps: S(slash("model", [["action", 3, "list"]]), slash("model", [["action", 3, "opal"], ["model", 3, "opal-2"]]), slash("model", [["action", 3, "opal"], ["model", 3, ""]])) });
  add("search", { steps: S(slash("search", [["query", 3, "pool"]]), slash("search", [["query", 3, "pool"], ["type", 3, "code"]])) });
  add("status and help", { steps: S(["connect"], slash("status"), slash("help"), adv(100)) });
  add("status without a user and with a queue", { user: null, ping: -1, plans: { "send:c1": ["x"] }, steps: S(["connect"], ["sendText", "c1", "a"], ["sendText", "c1", "b"], adv(100), slash("status")) });
  add("unknown command", { steps: S(slash("reload"), slash("nothing")) });
  add("slash from a stranger", { steps: S(slash("ask", [["question", 3, "q"]], { user: "stranger" }), slash("ask", [["question", 3, "q"]], { user: "stranger", roles: ["r1"] })) });
  add("missing required option", { steps: S(slash("ask"), slash("generate", [["type", 3, "module"]]), slash("thread")) });
  add("option of another type", { steps: S(slash("ask", [["question", 4, 5]]), slash("autonomous", [["action", 3, "on"], ["hours", 3, "2"]])) });
  add("required option without a value", { steps: S(slash("ask", [["question", 3, null]])) });
  add("defer fails", { plans: { "idefer:i1": ["expired"] }, steps: S(slash("ask", [["question", 3, "q"]])) });
  add("edit fails", { plans: { "iedit:i1": ["expired"] }, steps: S(slash("ask", [["question", 3, "q"]])) });
  add("slash without a handler", { noHandler: true, steps: S(slash("ask", [["question", 3, "q"]])) });
  add("slash handler throws", { handler: ["throw:boom"], steps: S(slash("ask", [["question", 3, "q"]])) });
  add("slash handler throws while a stream starts", { handler: ["throw:boom"], steps: [...S(["connect"], adv(100)), { do: ["startStream", "c1"], now: true }, ...S(slash("ask", [["question", 3, "q"]]))] });
  add("slash handler throws and the answer fails", { handler: ["throw:boom"], plans: { "iedit:i1": ["expired"] }, steps: S(slash("ask", [["question", 3, "q"]])) });
  add("reply while handled", { handler: ["send:Direct answer"], steps: S(slash("ask", [["question", 3, "q"]]), adv(200), adv(200)) });
  add("long markdown reply while handled", { handler: ["markdown:" + "b ".repeat(1600)], steps: S(slash("ask", [["question", 3, "q"]]), adv(200), adv(1000)) });
  add("later reply goes to the channel", { steps: S(slash("ask", [["question", 3, "q"]]), ["sendText", "c1", "later"], adv(200)) });
  add("two commands wait", { handler: ["hang", "hang"], steps: S(slash("ask", [["question", 3, "one"]]), slash("ask", [["question", 3, "two"]], { id: "i2" }), ["sendText", "c1", "first"], adv(200), ["release", "handler"], adv(200), ["sendText", "c1", "second"], adv(200)) });
  add("replies reach the oldest first", { handler: ["hang", "hang", "hang"], steps: S(slash("ask", [["question", 3, "one"]]), slash("ask", [["question", 3, "two"]], { id: "i2" }), slash("ask", [["question", 3, "other"]], { id: "i3", channel: "c2" }), ["sendText", "c1", "a"], ["sendText", "c1", "b"], ["sendText", "c1", "c"], adv(200), ["disconnect"], ["release", "handler"]), channels: { c1: "text", c2: "text" } });
  add("same token twice", { handler: ["hang", "hang"], steps: S(slash("ask", [["question", 3, "one"]]), slash("ask", [["question", 3, "two"]]), ["sendText", "c1", "a"], ["sendText", "c1", "b"], adv(200), ["release", "handler"], adv(100)) });
  add("thread command", { channels: { c1: "text", "t-c1": "thread" }, steps: S(["connect"], slash("thread", [["topic", 3, "Design"]]), adv(200), slash("thread", [["topic", 3, "Design"], ["initial_message", 3, "# start"]]), adv(200), slash("thread", [["topic", 3, "Design"], ["initial_message", 3, ""]]), adv(200)) });
  add("thread command fails", { channels: { c1: "voice" }, steps: S(["connect"], slash("thread", [["topic", 3, "Design"]]), adv(200), adv(1000), adv(2000)) });
  add("thread command cannot send", { channels: { c1: "text" }, steps: S(["connect"], slash("thread", [["topic", 3, "Design"], ["initial_message", 3, "x"]]), adv(200)) });
  add("thread command cannot answer", { plans: { "iedit:i1": ["expired", "expired"] }, channels: { c1: "voice" }, steps: S(["connect"], slash("thread", [["topic", 3, "Design"]]), adv(200), adv(1000), adv(2000)) });

  // ---- pure functions ----
  const pure = (op: string, input: object) => cases.push([`${op} ${cases.length}`, op, input]);
  for (const text of [
    "", "plain", "# A\n## B\n###### C\n####### D\n#no", "#   \nnext", "1.a\n2.  b\n3.\nc", ">a\n>   b\n>\n>> c", "<!-- spoiler -->x<!-- /spoiler -->", "<!--SPOILER-->a\nb<!--/Spoiler-->",
    "---\n-----\n***\n___\n--", "a\n\n\n\nb\n\n\n", "  lead and trail  \u00a0\ufeff", "```\n  x  \n```", "```cs\n\n  y\n\n```\ntext ```js\nz``` end", "```not closed\nabc", "``` cs\nq\n```", "```cs\n# inside\n```", "a\r\n# b\r\n1.c\r\n", "x\u2028# y\u2028> z", "# $1 $& $$",
  ]) pure("format", { text });
  for (const [text, max, ellipsis] of [
    ["short", 2000, true], [long(10), 10, true], [long(11), 10, true], [long(11), 10, false], [long(5), 3, true], [long(5), 2, true], [long(5), 0, true], [long(5), -1, true], [long(5), 4, true], [long(5), 2.5, true], [long(5), 0, false], ["😀😀😀😀", 5, true], ["", 0, true], [long(2001), 2000, true],
  ] as const) pure("truncate", { text, max, ellipsis });
  pure("commands", {});
  pure("reload", {});

  // ---- rate limiter ----
  const limit = (name: string, config: object, steps: Step[]) => cases.push([name, "limiter", { config, steps }]);
  const small = { requestsPerSecond: 10, minDelayMs: 10, burstSize: 3, cooldownMs: 100 };
  const acq = (n: number) => Array.from({ length: n }, () => ({ do: ["acquire"], now: true }));
  limit("limiter burst", small, acq(8));
  limit("limiter defaults", {}, acq(12));
  limit("limiter refills", small, [...acq(3), ...S(adv(250)), ...acq(3)]);
  limit("limiter cooldown", small, [...S(["limit", 200]), ...acq(2), ...S(adv(100), adv(100))]);
  limit("limiter cooldown grows", small, [...S(["limit", null], ["limit", null], ["limit", null], adv(299), adv(1), ["limit", null]), ...acq(5)]);
  limit("limiter dispose", small, [...acq(6), ...S(["dispose"]), ...acq(2)]);
  limit("limiter dispose during cooldown", small, [...S(["limit", 5000]), ...acq(2), ...S(["dispose"], adv(100))]);
  limit("limiter no burst", { requestsPerSecond: 10, burstSize: 0 }, acq(2));
  limit("limiter fractions", { requestsPerSecond: 3, minDelayMs: 0, burstSize: 1.5 }, acq(5));

  return cases;
}

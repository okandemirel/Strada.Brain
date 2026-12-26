// The hand-written cases. Every name and id in them is invented.
export type Case = [name: string, op: string, input: unknown];

const D = (...steps: unknown[][]) => steps.map((s) => ({ do: s }));
const b64 = (bytes: number[] | string) => Buffer.from(bytes as never).toString("base64");
const png = b64([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
const txt = b64("plain words");

const allow = { allowedWorkspaces: ["T1"], allowedUserIds: ["U1", "U2"] };
const msg = (text: unknown, more: Record<string, unknown> = {}) => ({ type: "message", user: "U1", team: "T1", channel: "C123", text, ts: "1700000100.000200", ...more });
const on = (...steps: unknown[][]) => ({ config: allow, steps: D(["connect"], ...steps) });
const file = (name: string, mimetype: string, more: Record<string, unknown> = {}) => ({ id: `F-${name}`, name, mimetype, size: 12, url_private: `https://files.example.invalid/${name}`, ...more });

const P = "confirm_000000010000";
const P2 = "confirm_000000020000";
const click = (action_id: string, more: Record<string, unknown> = {}) => ({
  actions: [{ action_id }],
  channel: { id: "C123" },
  user: { id: "U1", team_id: "T1" },
  team: { id: "T1" },
  message: { ts: "1700000000.000001" },
  ...more,
});
const reaction = (name: string, more: Record<string, unknown> = {}) => ({ user: "U1", reaction: name, item: { channel: "C123", ts: "1700000000.000009" }, ...more });
const added = (name: string, more: Record<string, unknown> = {}, team = "T1") => ["event", "reaction_added", reaction(name, more), { team_id: team }];
const removed = (name: string) => ["event", "reaction_removed", reaction(name)];
const slash = (name: string, text: string, more: Record<string, unknown> = {}) => ["command", name, { user_id: "U1", team_id: "T1", channel_id: "C123", trigger_id: "tr1", text, ...more }];
const rate = { fail: "slow down", statusCode: 429, retryAfter: 2 };
const limited = { fail: "sdk limit", code: "slack_sdk_rate_limit_error" };

const channels: [string, unknown][] = [
  ["connect socket mode", on(["healthy"], ["disconnect"], ["healthy"])],
  ["connect http mode", { config: { ...allow, socketMode: false }, steps: D(["connect"], ["disconnect"]) }],
  ["connect http port and host", { config: { ...allow, socketMode: false, port: 3111, host: "0.0.0.0" }, steps: D(["connect"]) }],
  ["connect http bind host env", { config: { ...allow, socketMode: false }, env: { BIND_HOST: "::1" }, steps: D(["connect"]) }],
  ["connect no app token", { config: { ...allow, appToken: "" }, steps: D(["connect"]) }],
  ["app constructor throws", { config: allow, appThrows: "no token", steps: D(["connect"], ["healthy"], ["sendText", "C123", "x"]) }],
  ["start fails", { config: allow, plans: { start: [{ fail: "invalid_auth" }] }, steps: D(["connect"], ["healthy"], ["sendText", "C123", "x"], ["advance", 200], ["disconnect"]) }],
  ["auth test fails at connect", { config: allow, plans: { "auth.test": [{ fail: "nope" }] }, steps: D(["connect"], ["message", msg("<@UBOT> hi")]) }],
  ["no stop on receiver", { config: allow, noStop: true, steps: D(["connect"], ["disconnect"]) }],
  ["not connected", { config: allow, steps: D(["sendText", "C123", "a"], ["sendMarkdown", "C123", "a"], ["typing", "C123"], ["confirm", "C123", "q"], ["modal", "tr", {}], ["upload", "C123", txt, "a.txt"], ["start", "C123"], ["update", "C123", "s", "t"], ["finalize", "C123", "s", "t"], ["healthy"], ["disconnect"]) }],
  ["claims", { config: allow, steps: D(["claims", "C123ABC"], ["claims", "D1X"], ["claims", "G12:1700000000.000100"], ["claims", "W99"], ["claims", "c123"], ["claims", "C1"], ["claims", "X123"], ["claims", "C123:abc"], ["claims", "123"], ["claims", ""]) }],

  ["send text", on(["sendText", "C123", "hello <b> & co"], ["advance", 100], ["sendText", "C123:1700000000.000100", "in thread"], ["advance", 100], ["sendText", "C123", ""], ["advance", 100])],
  ["send long text", on(["sendText", "C123", ["word ", 17000]], ["advance", 100])],
  ["send markdown", on(["sendMarkdown", "C123", "# Head\n**bold** *it* ~~no~~ [l](https://x.invalid) `a<b`\n```js\nif (a && b) {}\n```\n- one\n> q & <", "run1"], ["advance", 100], ["sendMarkdown", "C123:1700000000.000100", "plain"], ["advance", 100])],
  ["markdown long with attribution", on(["sendMarkdown", "C123", ["line of text\n", 7000], "run2"], ["advance", 100])],
  ["markdown answer without ts", { config: allow, plans: { "chat.postMessage": [{ ok: { ok: true } }] }, steps: D(["connect"], ["sendMarkdown", "C123", "a", "r"], ["advance", 100]) }],
  ["markdown no feedback port", { config: allow, noFeedback: true, steps: D(["connect"], ["sendMarkdown", "C123", "a", "r"], ["advance", 100]) }],
  ["send fails and retries", { config: allow, plans: { "chat.postMessage": [{ fail: "boom" }, { fail: "boom" }, { fail: "boom" }, { fail: "last" }] }, steps: D(["connect"], ["sendText", "C123", "a"], ["advance", 100], ["advance", 2000], ["advance", 5000], ["advance", 10000], ["advance", 30000]) }],
  ["send rate limited", { config: allow, plans: { "chat.postMessage": [rate, limited] }, steps: D(["connect"], ["sendText", "C123", "a"], ["advance", 100], ["sendText", "C123", "b"], ["advance", 1000], ["advance", 3000], ["advance", 6000], ["advance", 20000]) }],
  ["many sends hit the limiter", on(...Array.from({ length: 8 }, (_, i) => ["sendText", "C123", `m${i}`]), ["advance", 100], ["advance", 5000])],
  ["disconnect rejects queued", { config: allow, plans: { "chat.postMessage": [{ hang: "h", then: null }] }, steps: D(["connect"], ["sendText", "C123", "a"], ["sendText", "C123", "b"], ["disconnect"], ["release", "h"], ["advance", 200]) }],

  ["upload file", on(["upload", "C123", txt, "a.txt"], ["advance", 100], ["upload", "C123:1700000000.000100", png, "p.png", { initialComment: "see", title: "T" }], ["advance", 100], ["upload", "C123", txt, "b.txt", { threadTs: "1700000000.000300" }], ["advance", 100])],
  ["upload fails", { config: allow, plans: { "files.uploadV2": [{ fail: "a" }, rate] }, steps: D(["connect"], ["upload", "C123", txt, "a.txt"], ["advance", 100], ["advance", 2000], ["advance", 6000]) }],
  ["uploads hit the limiter", on(...Array.from({ length: 4 }, (_, i) => ["upload", "C123", txt, `f${i}`]), ["advance", 100], ["advance", 60000])],
  ["open modal", on(["modal", "tr1", { type: "modal", blocks: [] }], ["generateModal", "tr2", "cb"])],
  ["modal fails", { config: allow, plans: { "views.open": [{ fail: "expired" }] }, steps: D(["connect"], ["modal", "tr1", { type: "modal" }]) }],

  ["message forwarded", on(["message", msg("hello <@UBOT> there <@UBOT>")], ["message", msg("in thread", { thread_ts: "1700000000.000100" })], ["message", msg("shared", { subtype: "file_share" })])],
  ["message ignored", on(["message", msg("x", { bot_id: "B9" })], ["message", msg("x", { subtype: "message_changed" })], ["message", msg("")], ["message", msg("<@UBOT>  ")], ["message", msg(undefined)])],
  ["message refused", on(["message", msg("x", { team: "T9" })], ["message", msg("x", { team: undefined })], ["message", msg("x", { user: "U9" })], ["message", msg("x", { user: undefined })])],
  ["no allowlists", { config: {}, steps: D(["connect"], ["message", msg("x")]) }],
  ["message without channel", on(["message", msg("x", { channel: undefined })])],
  ["say fails", { config: allow, plans: { say: [{ fail: "cannot say" }] }, steps: D(["connect"], ["message", msg("x", { user: "U9" })]) }],
  ["handler throws", on(["message", msg("boom")], ["message", msg("boom secret=abc")])],
  ["handler and say throw", { config: allow, plans: { say: [{ fail: "cannot say" }] }, steps: D(["connect"], ["message", msg("boom")]) }],
  ["no handler", { config: allow, noHandler: true, steps: D(["connect"], ["message", msg("x")]) }],
  ["odd timestamps", on(["message", msg("a", { ts: undefined })], ["message", msg("b", { ts: "abc" })], ["message", msg("c", { ts: "" })])],
  ["long message is limited", on(["message", msg("y".repeat(200000))])],
  ["files accepted", { config: allow, downloads: { "https://files.example.invalid/a.png": { data: png, mimeType: "image/png" }, "https://files.example.invalid/n.txt": { data: txt } }, steps: D(["connect"], ["message", msg("see", { subtype: "file_share", files: [file("a.png", "image/png"), file("n.txt", "text/plain")] })], ["message", msg("", { files: [file("a.png", "image/png")] })]) }],
  ["file not fetched", on(["message", msg("pic", { files: [file("a.png", "image/png")] })], ["message", msg("doc", { files: [file("d.pdf", "application/pdf")] })], ["message", msg("no url", { files: [file("a.png", "image/png", { url_private: undefined, size: undefined })] })])],
  ["files rejected", { config: allow, downloads: { "https://files.example.invalid/a.png": { data: txt, mimeType: "image/png" } }, steps: D(["connect"], ["message", msg("t", { thread_ts: "1700000000.000100", files: [file("a.png", "image/png"), { id: "F1" }, { id: "F2", name: "<x>&" }, file("v.exe", "application/x-msdownload"), file("big.png", "image/png", { size: 999999999 })] })], ["message", msg("t2", { files: [{ id: "F3", mimetype: "image/png" }] })]) }],
  ["download throws", { config: allow, downloads: { "https://files.example.invalid/a.png": { fail: "net down" } }, steps: D(["connect"], ["message", msg("t", { files: [file("a.png", "image/png")] })]) }],
  ["downloads in parallel", { config: allow, downloads: { "https://files.example.invalid/a.png": { hang: "a", then: { data: png } }, "https://files.example.invalid/b.png": { data: png } }, steps: D(["connect"], ["message", msg("t", { files: [file("a.png", "image/png"), file("b.png", "image/png")] })], ["release", "a"]) }],

  ["confirm approve", on(["confirm", "C123", "Proceed?"], ["action", click(`${P}_opt0`)])],
  ["confirm options and details", on(["confirm", "C123:1700000000.000100", "Which <one>?", ["a_b", "c&d"], "U1", "details > here"], ["action", click(`${P}_opt1`)])],
  ["confirm empty options", on(["confirm", "C123", "q", []], ["action", click(`${P}_opt1`)])],
  ["confirm long question", on(["confirm", "C123", ["q<&", 1500], null, null, ["d>", 2500]])],
  ["confirm wrong user then right", on(["confirm", "C123", "q", null, "U2"], ["action", click(`${P}_opt0`)], ["action", click(`${P}_opt0`, { channel: { id: "C999" }, user: { id: "U2", team_id: "T1" } })], ["action", click(`${P}_opt1`, { user: { id: "U2", team_id: "T1" } })])],
  ["confirm refused clicker", on(["confirm", "C123", "q"], ["action", click(`${P}_opt0`, { user: { id: "U9", team_id: "T1" } })], ["action", click(`${P}_opt0`, { user: { id: "U1", team_id: "T9" } })], ["action", click(`${P}_opt0`, { user: { id: "U1" }, team: null })], ["action", click(`${P}_opt0`, { user: { id: "U9" }, channel: undefined })], ["action", click(`${P}_opt0`, { user: { id: "U1" } })])],
  ["confirm bad option", on(["confirm", "C123", "q"], ["action", click(`${P}_opt7`)], ["action", click(`${P}`)], ["action", click("confirm_other_opt0")], ["action", click(`${P}_opt0`, { message: undefined })])],
  ["confirm click without channel", on(["confirm", "C123", "q"], ["action", click(`${P}_opt0`, { channel: undefined })])],
  ["confirm update fails", { config: allow, plans: { "chat.update": [{ fail: "gone" }] }, steps: D(["connect"], ["confirm", "C123", "q"], ["action", click(`${P}_opt0`)]) }],
  ["confirm ack fails", { config: allow, plans: { ack: [{ fail: "late" }] }, steps: D(["connect"], ["confirm", "C123", "q"], ["action", click(`${P}_opt0`)]) }],
  ["confirm times out", on(["confirm", "C123", "q"], ["advance", 299999], ["advance", 1], ["action", click(`${P}_opt0`)])],
  ["confirm then disconnect", on(["confirm", "C123", "q"], ["confirm", "D5", "r"], ["disconnect"], ["advance", 400000])],
  ["confirm without ts", { config: allow, plans: { "chat.postMessage": [{ ok: { ok: true } }] }, steps: D(["connect"], ["confirm", "C123", "q"]) }],
  ["confirm rate limited", { config: allow, plans: { "chat.postMessage": [rate, limited, rate, rate] }, steps: D(["connect"], ["confirm", "C123", "q"], ["advance", 2000], ["advance", 5000], ["advance", 2000], ["advance", 2000]) }],
  ["confirm rate then ok", { config: allow, plans: { "chat.postMessage": [limited] }, steps: D(["connect"], ["confirm", "C123", "q"], ["advance", 5000], ["action", click(`${P}_opt0`)]) }],
  ["confirm from a handler", on(["message", msg("ask me")], ["action", click(`${P}_opt0`)])],
  ["two confirms", on(["confirm", "C123", "one"], ["confirm", "C123", "two"], ["action", click(`${P2}_opt1`)], ["action", click(`${P}_opt0`)])],

  ["streaming", on(["start", "C123:1700000000.000100"], ["update", "C123", "stream_000000010000", "a"], ["update", "C123", "stream_000000010000", "ab"], ["advance", 500], ["update", "C123", "stream_000000010000", ""], ["advance", 500], ["finalize", "C123", "stream_000000010000", "**done**"], ["update", "C123", "stream_000000010000", "late"], ["finalize", "C123", "stream_000000010000", "late"])],
  ["streaming long update and finalize", on(["start", "C123"], ["update", "C123", "stream_000000010000", ["long ", 800]], ["finalize", "C123", "stream_000000010000", ["paragraph words\n\n", 500]])],
  ["streaming unknown id", on(["update", "C123", "stream_x", "a"], ["finalize", "C123", "stream_x", "a"])],
  ["streaming empty final", on(["start", "C123"], ["finalize", "C123", "stream_000000010000", ""])],
  ["streaming start without ts", { config: allow, plans: { "chat.postMessage": [{ ok: { ok: true } }] }, steps: D(["connect"], ["start", "C123"]) }],
  ["streaming update fails", { config: allow, plans: { "chat.update": [{ fail: "bad block" }, rate, { fail: "final gone" }] }, steps: D(["connect"], ["start", "C123"], ["update", "C123", "stream_000000010000", "a"], ["advance", 600], ["update", "C123", "stream_000000010000", "b"], ["advance", 2000], ["finalize", "C123", "stream_000000010000", "c"]) }],
  ["streaming chunk fails", { config: allow, plans: { "chat.postMessage": [null, { fail: "chunk one" }, limited] }, steps: D(["connect"], ["start", "C123"], ["finalize", "C123", "stream_000000010000", ["abcdefgh\n", 1000]], ["advance", 5000]) }],
  ["streaming after disconnect", on(["start", "C123"], ["disconnect"], ["update", "C123", "stream_000000010000", "a"], ["connect"], ["finalize", "C123", "stream_000000010000", "b"])],

  ["reactions", on(added("+1"), added("+1"), added("thumbsdown"), added("-1"), added("thumbsup"), added("eyes"), removed("+1"), added("+1"), added("+1", { user: "UBOT" }), added("+1", { user: "U9" }), added("+1", { user: "U2" }, "T9"))],
  ["reaction without target", on(added("+1", { item: {} }), added("+1", { item: { channel: "C1" } }), added("+1", { item: { ts: "1.2" } }), added("+1", { item: undefined }), ["event", "reaction_removed", { user: "U1", reaction: "+1" }])],
  ["reaction no port", { config: allow, noFeedback: true, steps: D(["connect"], added("+1")) }],
  ["reaction dedup is bounded", on(...Array.from({ length: 501 }, (_, i) => added("+1", { item: { channel: "C1", ts: `1.${i}` } })), added("+1", { item: { channel: "C1", ts: "1.0" } }), added("+1", { item: { channel: "C1", ts: "1.2" } }))],

  ["app error", on(["error", "broke"], ["error", `token ${"xo"}xb-123456789012-123456789012-abcdefghijklmnopqrstuvwx`])],

  ["health check", { config: allow, plans: { "auth.test": [null, { fail: "blip" }, null, { hang: "h" }] }, steps: D(["connect"], ["advance", 30000], ["healthy"], ["advance", 30000], ["healthy"], ["advance", 30000], ["disconnect"], ["release", "h"], ["healthy"]) }],

  ["commands", on(slash("/strada-help", ""), slash("/strada-ask", ""), slash("/strada-ask", "  how <a> & b  "), slash("/strada-ask", "q".repeat(300)), slash("/strada-analyze", " "), slash("/strada-analyze", "PROJECT"), slash("/strada-analyze", "Assets/A<B>.cs"))],
  ["command generate", on(slash("/strada-generate", ""), slash("/strada-generate", "component"), slash("/strada-generate", "widget<> x"), slash("/strada-generate", "Component  Player   Health"), slash("/strada-generate", "MODULE a&b"))],
  ["command routed", on(slash("/strada-autonomous", ""), slash("/strada-autonomous", " on 24 "), slash("/strada-model", ""), slash("/strada-model", "openai"), slash("/strada-model", "z".repeat(200000)))],
  ["command routed without handler", { config: allow, noHandler: true, steps: D(["connect"], slash("/strada-autonomous", "off"), slash("/strada-model", "x")) }],
  ["command refused", on(slash("/strada-help", "", { team_id: "T9" }), slash("/strada-ask", "q", { user_id: "U9" }), slash("/strada-autonomous", "on", { user_id: "U9" }), slash("/strada-model", "x", { team_id: undefined }))],
  ["command handler throws", { config: allow, plans: { ack: [{ fail: "ack late" }], respond: [null] }, steps: D(["connect"], slash("/strada-help", ""), ["message", msg("x")]) }],
  ["command respond throws", { config: allow, plans: { respond: [{ fail: "r1" }, { fail: "r2" }] }, steps: D(["connect"], slash("/strada-ask", "q")) }],
  ["command routed handler throws", on(slash("/strada-model", "boom"), slash("/strada-autonomous", "boom", { user_id: "U1" }))],
];

/** The same step, with the next one in the same turn. */
const now = (...step: unknown[]) => ({ do: step, now: true });
const after = (...steps: ({ do: unknown[]; now?: boolean } | unknown[])[]) => ({ config: allow, steps: [{ do: ["connect"] }, ...steps.map((s) => (Array.isArray(s) ? { do: s } : s))] });
const typing = now("typing", "C123");
const refused = now("message", msg("x", { user: "U9" }));
const react = now("event", "reaction_added", reaction("+1"), { team_id: "T1" });
const S1 = "stream_000000010000";
const overlapped: [string, unknown][] = [
  ["overlap confirm", after(now("confirm", "C123", "q"), typing, typing, refused, react, ["typing", "C123"])],
  ["overlap click", after(["confirm", "C123", "q"], now("action", click(`${P}_opt0`)), typing, typing, refused, ["typing", "C123"])],
  ["overlap start", after(now("start", "C123"), typing, typing, refused, react, ["typing", "C123"])],
  ["overlap update", after(["start", "C123"], now("update", "C123", S1, "a"), typing, typing, refused, ["typing", "C123"])],
  ["overlap finalize", after(["start", "C123"], now("finalize", "C123", S1, ["abcdefgh\n", 700]), typing, typing, refused, typing, typing, ["typing", "C123"])],
  ["overlap finalize and confirm", after(["start", "C123"], now("finalize", "C123", S1, ["abcdefgh\n", 700]), now("confirm", "C123", "q"), now("confirm", "D1X", "r"), ["start", "C123"])],
  ["overlap sends", after(now("sendText", "C123", "a"), now("sendMarkdown", "C123", "b", "r"), now("upload", "C123", txt, "f"), now("modal", "tr", {}), typing, ["advance", 500])],
  ["overlap streams and confirms", after(now("start", "C123"), now("confirm", "C123", "one"), now("start", "D1X"), now("confirm", "D1X", "two"), ["typing", "C123"])],
  ["overlap commands", after(now("command", "/strada-ask", { user_id: "U1", team_id: "T1", channel_id: "C1", text: "q" }), now("command", "/strada-model", { user_id: "U1", team_id: "T1", channel_id: "C1", text: "m" }), now("command", "/strada-help", { user_id: "U9", team_id: "T1", channel_id: "C1", text: "" }), now("confirm", "C123", "q"), typing, ["typing", "C123"])],
  ["overlap disconnect", after(now("start", "C123"), now("confirm", "C123", "q"), now("sendText", "C123", "a"), now("disconnect"), typing, ["typing", "C123"])],
  ["overlap messages", after(now("message", msg("a")), now("message", msg("boom")), now("message", msg("ask")), refused, typing, ["typing", "C123"])],
  ["overlap connect", { config: allow, steps: [now("connect"), now("sendText", "C123", "early"), typing, typing, typing, { do: ["advance", 100] }, now("disconnect"), typing, typing, { do: ["typing", "C123"] }] }],
  ["hanging answers", { config: allow, plans: { ack: [{ hang: "a" }], respond: [{ hang: "r" }], stop: [{ hang: "s" }], "files.uploadV2": [{ hang: "u" }] }, steps: D(["connect"], ["command", "/strada-ask", { user_id: "U1", team_id: "T1", channel_id: "C1", text: "q" }], ["release", "a"], ["release", "r"], ["upload", "C123", txt, "f"], ["advance", 100], ["release", "u"], ["disconnect"], ["release", "s"]) }],
];

const limiterCase = (name: string, tiers: unknown, steps: unknown[]): Case => [`limiter ${name}`, "limiter", { tiers, steps }];
const A = (method: string, tier: number) => ({ acquire: method, tier });
const W = (advance: number) => ({ advance });
const limiters: Case[] = [
  limiterCase("burst then wait", {}, [...Array.from({ length: 8 }, () => A("chat.postMessage", 1)), W(1000), W(5000), W(60000)]),
  limiterCase("tiers are apart", {}, [A("a", 2), A("a", 2), A("a", 2), A("a", 2), A("b", 3), A("c", 4), W(3000), W(30000)]),
  limiterCase("times out", { tier1: { requestsPerMinute: 1, burstAllowance: 1 } }, [A("x", 1), A("x", 1), A("y", 1), W(29999), W(1), W(31000), W(60000)]),
  limiterCase("hour limit", { tier3: { requestsPerHour: 2 } }, [A("v", 3), A("v", 3), A("v", 3), W(31000), W(3600000), A("v", 3)]),
  limiterCase("minute limit", { tier4: { requestsPerMinute: 3, burstAllowance: 50 } }, [A("m", 4), A("m", 4), A("m", 4), A("m", 4), W(20000), W(40000), W(100)]),
];
const stream = (name: string, rate: number | null, steps: unknown[]): Case => [`stream limiter ${name}`, "streamLimiter", { rate, steps }];
const S = { should: true };
const G = { acquire: true };
const streams: Case[] = [
  stream("two a second", 2, [S, G, S, G, W(499), S, W(1), S, W(500), S]),
  stream("default", null, [G, G, G, W(1000), W(1000), W(1000)]),
  stream("fast", 10, [S, G, G, W(100), S, W(100)]),
];

const texts = [
  "", "a & b < c > d", "&amp; &lt;", "**b** __c__ *d* _e_ ~~f~~", "***x***", "# H1\n## H2\n### H3\n#### H4", "[a](u) ![i](v) [<](>)", "`*not*` ```\n**not** <\n``` after **yes**", "```unclosed **x**", "- a\n* b\n+ c\n1. d", "> quote **b**\n>> more", "a*b*c", "* not italic *", "😀 **😀** \ud800", "|t|\n|-|", "<@U1> <#C1|n> <!here> <https://x|y>", "\r\n**a**\r\n", "** **", "~x~", "$1 $& **$2**", "\u0000CODE0\u0000 `c`",
];
const pureCases: Case[] = [
  ...texts.flatMap((text, i): Case[] => [
    [`mrkdwn ${i}`, "mrkdwn", { text }],
    [`escape ${i}`, "escape", { text }],
  ]),
  ["truncate short", "truncate", { text: "short" }],
  ["truncate long", "truncate", { text: ["a", 3100] }],
  ["truncate exact", "truncate", { text: ["a", 3000] }],
  ["truncate pairs", "truncate", { text: ["a😀", 1500] }],
  ["help", "help", {}],
  ["help named", "help", { name: "Bot & <co>" }],
  ["confirmation", "confirmation", { question: "q?", prefix: "p" }],
  ["confirmation all", "confirmation", { question: "a<b", details: "c&d", prefix: "p", options: ["yes", "no", "maybe", "x".repeat(100), "four"] }],
  ["confirmation empty details", "confirmation", { question: "", details: "", prefix: "p", options: [] }],
  ["confirmation huge", "confirmation", { question: ["&", 4000], details: ["😀<", 3000], prefix: "p", options: ["o".repeat(74) + "😀😀"] }],
  ["processing", "processing", { text: "Working <on> it" }],
  ["processing long", "processing", { text: ["w", 4000] }],
  ["streaming block", "streaming", { text: "a & b" }],
  ["streaming block long", "streaming", { text: ["s<", 4000] }],
  ["streaming block pairs", "streaming", { text: ["😀", 1600] }],
  ["modal", "modal", { title: "A title that is much too long to fit", blocks: 2, callback: "cb" }],
  ["modal many", "modal", { title: "t", blocks: 60, submit: "Go", callback: "cb" }],
  ["modal full", "modal", { title: "a".repeat(23) + "😀", blocks: 50, submit: "", callback: "" }],
  ["text input", "textInput", { id: "b", label: "L" }],
  ["text input all", "textInput", { id: "b", label: ["l", 200], placeholder: ["p", 200], multiline: true, initial: "v", required: true }],
  ["text input empty placeholder", "textInput", { id: "", label: "", placeholder: "", initial: "" }],
  ["split short", "split", { text: "abc" }],
  ["split empty", "split", { text: "" }],
  ["split paragraphs", "split", { text: "aaaa\n\nbbbb\n\ncccc", max: 8 }],
  ["split lines", "split", { text: "aaaaaa\nbb\ncccccccc", max: 8 }],
  ["split hard", "split", { text: "abcdefghijklmnop", max: 5 }],
  ["split early break", "split", { text: "a\nbcdefghij  \n\n  k", max: 6 }],
  ["split pairs", "split", { text: "a😀😀😀", max: 2 }],
  ["split default", "split", { text: ["0123456789\n", 700] }],
  ["compose", "compose", { channel: "C1", thread: "1.2" }],
  ["compose top", "compose", { channel: "C1" }],
  ["compose empty thread", "compose", { channel: "C1", thread: "" }],
  ...["C1", "C1:1.2", "C1:abc", ":1.2", "a:b:3.4", "C1:1.2.3", "C1:", "C1:１.２"].map((id, i): Case => [`parse ${i}`, "parse", { id }]),
  ...[null, "", "  ", "1", "65535", "65536", "0", "-1", "3000.5", "abc", " 8080 ", "0x10", "1e3", "Infinity", "NaN", "+5", "1_000", "\u00a0 90 ", "\"q\""].map((raw, i): Case => [`port ${i}`, "port", { raw }]),
];

/** A field left out is left out, not the recorder's marker for `undefined`. */
const bare = (input: unknown) => JSON.parse(JSON.stringify(input));

export const scenarios: Case[] = [...pureCases, ...limiters, ...streams, ...[...channels, ...overlapped].map(([n, i]): Case => [n, "channel", bare(i)])];

// The servers and steps `record-held-out.ts` asks. All data is invented.
type Json = any;
type Step = Record<string, Json>;
type Headers = [string, string][];

const AGENT = "0a1b2c3d-1111-4222-8333-abcdefABCDEF";
const JSON_TYPE: Headers = [["Content-Type", "application/json"]];
const OPERATOR: Headers = [["X-Strada-Operator-Token", "{OPERATOR}"]];
const PAGE: Headers = [["Origin", "http://127.0.0.1:{PORT}"]];
const as = (id: string, token = `t-${id}`): Headers => [["X-Strada-Profile-Id", id], ["X-Strada-Profile-Token", token]];
const long = (n: number, c = "x") => c.repeat(n);
/** A string of the UTF-8 bytes of `text`, one character a byte. */
const utf8 = (text: string) => Buffer.from(text).toString("latin1");
const body = (value: Json) => utf8(typeof value === "string" ? value : JSON.stringify(value));

/** The bytes of a request, one character a byte. `{PORT}`, `{OPERATOR}`, `{OLD}` and `{JOB}` are filled in. */
function wire(method: string, path: string, headers: Headers = [], sent?: string, last = true): string {
  const host = headers.some(([name]) => name.toLowerCase() === "host") ? [] : [["Host", "127.0.0.1:{PORT}"]];
  return [`${method} ${path} HTTP/1.1`, ...[...host, ...headers].map(([k, v]) => `${k}: ${v}`),
    ...(sent === undefined ? [] : [`Content-Length: ${sent.length}`]), ...(last ? ["Connection: close"] : []), "", ""].join("\r\n") + (sent ?? "");
}
const ask = (...parts: string[]): Step => ({ wire: parts });
const get = (path: string, headers: Headers = []) => ask(wire("GET", path, headers));
const send = (path: string, value: Json, headers: Headers) => ask(wire("POST", path, [...JSON_TYPE, ...headers], body(value)));
const operate = (path: string, value: Json, more: Headers = []) => send(path, value, [...OPERATOR, ...more]);
const own = (path: string, value: Json, who: Headers = []) => send(path, value, [...PAGE, ...who]);
/** A request whose body follows in `finish`: held once the server has said to go on with it. */
const hold = (name: string, path: string, value: Json, headers: Headers, given = 0): Step => {
  const sent = body(value);
  const all = wire("POST", path, [...JSON_TYPE, ...headers, ["Expect", "100-continue"]], sent);
  const cut = all.length - sent.length + given;
  return { hold: name, wire: [all.slice(0, cut)], rest: all.slice(cut) };
};
const finish = (name: string): Step => ({ finish: name });
/** A held request that leaves its connection open for the `more` that follow its body. */
const holdOpen = (name: string, path: string, value: Json, headers: Headers, ...more: string[]): Step => {
  const step = hold(name, path, value, headers);
  return { ...step, wire: [step.wire[0].replace("Connection: close\r\n", "")], rest: step.rest + more.join("") };
};
const table = (change: Json): Step => ({ table: change });
const returns = (value?: Json) => (value === undefined ? {} : { returns: value });
const read = (sql: string): Step => ({ sql });
const write = (sql: string): Step => ({ sql, write: true });

const approval = (id: string) =>
  `INSERT INTO approval_queue (id, tool_name, params, trigger_name, status, created_at, expires_at) VALUES ('${id}', 'tool', '{}', NULL, 'pending', 1, 4100000000000)`;
const daemon = {
  services: ["digest", "notifications", "control", "engine", "readiness", "souls"],
  breakers: [["nightly", 3], ["b c", 0]],
  database: ["p1", "p2", "p3", "a/b", "é"].map(approval),
  table: {
    "heartbeat.fireNow": returns({ status: "submitted", taskId: "task_9" }), "digest.sendDigest": returns({ markdown: "m", delivered: true }), "digest.previewDigest": returns("m"),
    "notifications.notify": returns({ deliveredTo: ["dashboard"] }), "notifications.getHistory": returns([]), "control.stopAgent": returns(), "control.startAgent": returns(), "control.setBudgetCap": returns(),
    "engine.undo": returns(), "engine.runCycle": returns({ status: "completed", processed: 0 }), "engine.preview": returns({ clusters: [] }),
    "readiness.checkReadiness": returns({ ready: true, testPassed: true, gitClean: true, branchMatch: true, timestamp: 2, cached: false }),
    "souls.getProfiles": returns(["default", "calm"]), "souls.getActiveProfile": returns("calm"), "souls.getContent": returns("c"), "souls.getChannelOverrides": returns({}), "souls.saveProfile": returns(true), "souls.deleteProfile": returns(true),
  },
};

const commands: [string, Json][] = [
  ["/api/daemon/trigger", { name: "weekly" }], ["/api/daemon/circuit/reset", { name: "nightly" }], ["/api/daemon/circuit/reset", { name: "b c" }], ["/api/daemon/budget/reset", {}],
  ["/api/daemon/digest/send", {}], ["/api/daemon/notify", { level: "critical", message: "now" }], [`/api/agents/${AGENT}/stop`, { force: false }], [`/api/agents/${AGENT}/stop`, {}], [`/api/agents/${AGENT}/start`, {}],
  [`/api/agents/${AGENT}/budget`, { usd: 0.75 }], ["/api/delegations/tier", { type: "analysis", tier: "standard" }], ["/api/consolidation/run", {}], ["/api/consolidation/undo", { logId: "l" }],
  ["/api/deployment/check", {}], ["/api/daemon/approvals/p1/approve", {}], ["/api/daemon/approvals/p2/deny", {}],
];

const origins = ["http://127.0.0.1:{PORT}", "http://localhost:4321", "http://127.0.0.1:4321", "http://[::1]:4321", "HTTP://LocalHost:4321", "http://localhost:4321/page?x=1#y", "http://user:pw@localhost:4321", "http://127.1:4321",
  "http://2130706433:4321", "http://localhost.:4321", "http://localhost:04321", "http://localhost", "http://localhost:", "https://localhost", "https://localhost:4321", "ws://localhost", "wss://localhost", "ftp://localhost:4321", "ftp://localhost",
  "//localhost:4321", "http:localhost:4321", "http:\\\\localhost:4321", "localhost:4321", "null", "NULL", "", "http://localhost:4321, http://localhost:4321", "http://localhost:4322", "http://portal.example", "http://portal.example:4321",
  "http://localhost:99999", "http://loc%61lhost:4321", "http://[0:0:0:0:0:0:0:1]:4321", "http://[::ffff:127.0.0.1]:4321", "http://127.0.0.2:4321", "http://\uff4c", "file:///x", "about:blank", "http://localhost:4321\t"];
const hosts = ["portal.example", "PORTAL.example:5", "portal.example.", "sub.portal.example", "only.example", "only.example:81", "only.example:081", "only.example:82", "full.example", "full.example:1", "spaced.example", "bad", "bad host", "", " localhost",
  "localhost:", "localhost:123456", "user@localhost", "localhost/x", "[::1]:{PORT}", "[::1%25lo]", "[g::1]", "::1", "0177.0.0.1", "1.2.3", "169.254.0.1:80", "[2001:DB8::1]", "xn--p1ai", "loc\xe9", "localhost,localhost"];
const tokens = [" {OPERATOR}", "{OPERATOR} ", "\t{OPERATOR}\t", "", "{OPERATOR},", "{OPERATOR}\xe9", "Bearer {OPERATOR}", "x{OPERATOR}", "\"{OPERATOR}\""];
const oddCommandPaths = ["/api/daemon/trigger#x", "//api/daemon/trigger", "/api/daemon//trigger", "/api/daemon/Trigger", "/api/daemon/trigge%72", "/api/daemon/trigger;x", "/api/daemon/trigger?", "http://127.0.0.1:{PORT}/api/daemon/trigger", "/api/x/../daemon/trigger",
  "/api/daemon/approvals/a%2Fb/approve", "/api/daemon/approvals/p3?x/approve", "/api/daemon/approvals/%/approve", "/api/daemon/approvals/%C3%A9/deny", "/api/daemon/approvals/\xe9/deny", "/api/daemon/approvals/p3/approve/", "/api/daemon/approvals//approve", "/api/daemon/approvals/p3/Deny",
  `/api/agents/${AGENT.toUpperCase()}/start`, `/api/agents/${AGENT}/stop/`, `/api/agents/${AGENT} /stop`.replace(" ", "+"), `/api/agents/g${AGENT.slice(1)}/start`, "/api/agents/x/stop"];
const guarded = ["/api/settings/", "/api/settings", "/api/settings/nothing", "/api/config", "/api/configx", "/api/config/", "/api/providers/switch", "/api/providers/switcher", "/api/routing/preset?x", "/api/budget/config", "/api/budget/configs", "/api/budget", "/api/models/refresh",
  "/api/personality/switch", "/api/personality/profiles", "/api/personality/profiles/calm", "/api/personality", "/api/vaults", "/api/vaultsx", "/api/vaults/v/search", "/api/daemon/start", "/api/daemon/startx", "/api/Daemon/start", "/api/daemon/start/", "/api//daemon/start", "/api/daemon/./start", "/api/daemon/%73top",
  "/api/skills/install", "/api/skills/install/", "/api/skills/a/b/enable", "/api/skills//enable", "/api/skills/x/enable?y", "/api/skills/x/enabled", "/api/agents/x/stop", "/api/agents/x/stopped", "/api/agents", "/api/update", "/api/updates", "/api/user/autonomous", "/api/user/autonomous/", "/api/user/autonomousx?chatId=1",
  "/api/consolidation", "/api/consolidation/runner", "/api/consolidation/undo", "/api/daemon/approvals", "/api/daemon/approvals/", "/api/deployment/check/now", "/api/mcp/reconnect", "/api/mcp/reconnect/x", "/api/daemon/trigger", "/api/daemon/notify", "/api/daemon", "/api/", "/api/%64aemon/stop", "/api/unknown"];

const operator: Step[] = [
  ...commands.map(([path, value]) => operate(path, value)),
  read("SELECT id, status, decided_by FROM approval_queue ORDER BY id"), read("SELECT trigger_name, state, consecutive_failures, cooldown_ms FROM circuit_breaker_state ORDER BY trigger_name"),
  // An Origin takes the credential away, or leaves it.
  ...origins.map((origin) => operate("/api/daemon/budget/reset", {}, [["Origin", utf8(origin)]])),
  ...origins.map((origin) => send("/api/daemon/trigger", { name: "t" }, [["Origin", utf8(origin)], ...as("p-owner")])),
  ...origins.map((origin) => send("/api/daemon/trigger", { name: "t" }, [["Referer", utf8(origin)], ...as("p-owner")])),
  operate("/api/daemon/budget/reset", {}, [["Referer", "http://elsewhere.example/"]]), operate("/api/daemon/budget/reset", {}, [["Origin", "http://localhost:4321"], ["Origin", "http://elsewhere.example"]]),
  operate("/api/daemon/budget/reset", {}, [["Origin", "http://elsewhere.example"], ...as("p-owner")]), operate("/api/daemon/budget/reset", {}, as("p-guest")), operate("/api/daemon/budget/reset", {}, as("p-owner", "wrong")),
  send("/api/daemon/trigger", { name: "t" }, [["Origin", "http://elsewhere.example"], ["Referer", "http://localhost:4321/"], ...as("p-owner")]),
  ...hosts.flatMap((host) => [operate("/api/daemon/budget/reset", {}, [["Host", host]]), get("/nothing", [["Host", host]])]),
  ask("GET /nothing HTTP/1.0\r\n\r\n"), ask("GET /nothing HTTP/1.1\r\nConnection: close\r\n\r\n"), ask("POST /api/daemon/budget/reset HTTP/1.0\r\nX-Strada-Operator-Token: {OPERATOR}\r\nContent-Type: application/json\r\n\r\n"),
  ...tokens.flatMap((token) => [send("/api/daemon/budget/reset", {}, [["X-Strada-Operator-Token", token]]), send("/api/daemon/budget/reset", {}, [["x-strada-OPERATOR-token", token], ...PAGE, ...as("p-owner")])]),
  send("/api/daemon/budget/reset", {}, [...OPERATOR, ...OPERATOR]), send("/api/daemon/budget/reset", {}, [["X-Strada-Operator-Token", ""], ...OPERATOR]), send("/api/daemon/budget/reset", {}, [["Authorization", "Bearer {OPERATOR}"]]),
  ...oddCommandPaths.map((path) => operate(path, {})),
  ...["PUT", "PATCH", "DELETE", "OPTIONS", "HEAD", "GET", "QUERY", "PURGE", "M-SEARCH", "post", "NOPE"].map((method) => ask(wire(method, "/api/daemon/budget/reset", [...OPERATOR, ...JSON_TYPE], method === "HEAD" || method === "GET" ? undefined : "{}"))),
  operate("/api/daemon/stop", {}), operate("/api/user/autonomous?chatId=c", { enabled: true }), get("/api/daemon/audit", OPERATOR), get("/api/daemon/jobs/{JOB}", OPERATOR), operate("/api/webhook", {}),
];
const ownership = (guests: Headers[]): Step[] => guarded.flatMap((path) => guests.map((who) => own(path, {}, who)));
const profiles: Headers[] = [[["X-Strada-Profile-Id", " p-owner "], ["X-Strada-Profile-Token", "\tt-p-owner"]], [["X-Strada-Profile-Id", "P-Owner"], ["X-Strada-Profile-Token", "t-p-owner"]], [["X-Strada-Profile-Id", "p-owner"]], [["X-Strada-Profile-Token", "t-p-owner"]],
  [...as("p-owner"), ...as("p-guest")], [...as("p-guest"), ...as("p-owner")], [["X-Strada-Profile-Id", "p-owner"], ["X-Strada-Profile-Id", "p-owner"], ["X-Strada-Profile-Token", "t-p-owner"]], [["X-Strada-Profile-Id", ""], ["X-Strada-Profile-Token", ""]], as("p-owner", ""),
  as("p-guest", "wrong"), as("p-stranger"), as("p-gu\xe9st"), [["X-Strada-Profile-Id", long(300)], ["X-Strada-Profile-Token", "x"]]];

const SECRET = "t\u00f6ken = 1";
const bearers = [SECRET, `Bearer ${SECRET}`, `Bearer  ${SECRET}`, `BEARER ${SECRET}`, `Bearer Bearer ${SECRET}`, `Bearer ${SECRET} `, `Bearer\t${SECRET}`, `Bearer ${utf8(SECRET)}`, utf8(SECRET), "Bearer", "Bearer x", "", `Bearer ${SECRET}x`, `Basic ${SECRET}`, `Bearer ${SECRET}, Bearer x`];
const bearer: Step[] = [
  ...bearers.flatMap((value) => [get("/api/daemon/jobs/none", [["Authorization", value]]), ask(wire("POST", "/api/daemon/budget/reset", [["Authorization", value], ...JSON_TYPE], "{}"))]),
  ...["GET", "HEAD", "OPTIONS", "PUT", "DELETE"].flatMap((method) => ["/api/daemon", "/api/webhook", "/api/", "/api", "/apix", "/API/daemon", "/%61pi/daemon", "/nothing"].map((path) => ask(wire(method, path)))),
  ...["", "?x", "/x", "x"].map((tail) => send(`/api/webhook${tail}`, {}, [])), send("/api/webhook", {}, [["Authorization", `Bearer ${SECRET}`]]), send("/api/webhook", {}, [["X-Webhook-Secret", "s"]]),
  operate("/api/daemon/budget/reset", {}), operate("/api/daemon/budget/reset", {}, [["Authorization", "Bearer wrong"]]), operate("/api/daemon/budget/reset", {}, [["Origin", "http://elsewhere.example"]]),
  operate("/api/daemon/budget/reset", {}, [["Origin", "http://elsewhere.example"], ["Authorization", `Bearer ${SECRET}`]]), send("/api/daemon/budget/reset", {}, [["Origin", "http://elsewhere.example"], ["Authorization", `Bearer ${SECRET}`], ...as("p-owner")]),
  send("/api/daemon/budget/reset", {}, [["Authorization", `Bearer ${SECRET}`], ...as("p-guest")]), operate("/api/daemon/jobs/none", {}), get("/api/daemon/jobs/none", OPERATOR), ask(wire("POST", "/health", [], "{}")), ask(wire("DELETE", "/")), get("/?x"), get("/health/"), get("/ready?x"), ...["/", "/health"].flatMap((path) => ["GET", "HEAD", "PUT"].map((method) => ask(wire(method, path)))),
];

const kinds = (who: Headers[]): Step[] => ["/api/daemon/budget/reset", "/api/budget/config", "/api/skills/x/enable", "/api/user/autonomous?chatId=c", "/api/monitor/x"].flatMap((path) => who.map((w) => own(path, {}, w)));
const everyone: Headers[] = [[], as("p-owner"), as("p-guest"), as("p-owner", "wrong")];

const large = (total: number) => { const pad = '{"name":"n","pad":""}'; return pad.slice(0, -2) + long(total - pad.length) + '"}'; };
const chunked = (path: string, pieces: string[], headers: Headers): string[] =>
  [wire("POST", path, [...headers, ...JSON_TYPE, ["Transfer-Encoding", "chunked"]]), ...pieces.map((p) => `${p.length.toString(16)};x=1\r\n${p}\r\n`), "0\r\nTrailer: a\r\n\r\n"];
const split = body({ name: "caf\u00e9 \u2192 \u{1F600}" });
const next = (path: string, headers: Headers = []) => wire("GET", path, headers);
const bodies: Step[] = [
  // Bytes cut wherever a read may end.
  ask(...[...wire("POST", "/api/daemon/trigger", [...OPERATOR, ...JSON_TYPE], split)].reduce((parts, c, at, all) => { if (at < all.length - split.length) parts[0] += c; else parts.push(c); return parts; }, [""])),
  ask(...chunked("/api/daemon/trigger", [split.slice(0, 13), split.slice(13, 14), split.slice(14)], OPERATOR)), ask(...chunked("/api/daemon/trigger", [], OPERATOR)),
  ...[4095, 4096, 4097].flatMap((n) => [operate("/api/daemon/trigger", large(n)), ask(...chunked("/api/daemon/trigger", [large(n).slice(0, 4000), large(n).slice(4000)], OPERATOR))]),
  ...[12_288, 12_289].map((n) => own("/api/personality/profiles", large(n), as("p-owner"))),
  own("/api/settings/rate-limits", large(4097), as("p-owner")), own("/api/settings/voice", large(4096), as("p-owner")), own("/api/budget/config", large(4097), as("p-owner")), own("/api/personality/switch", large(4097), as("p-owner")), own("/api/user/autonomous?chatId=c", large(4097), as("p-owner")),
  // One connection, several requests: answered in turn, a body nobody read included.
  ask(wire("POST", "/api/daemon/budget/reset", OPERATOR, "not read", false) + wire("POST", "/api/daemon/budget/reset", [...OPERATOR, ...JSON_TYPE], "{}", false) + next("/api/daemon/jobs/x")),
  ask(wire("POST", "/api/daemon/stop", [], long(3000), false) + wire("GET", "/nothing", [["Host", "elsewhere.example"]], undefined, false) + next("/nothing")),
  ask(wire("POST", "/api/consolidation/run", [...OPERATOR, ...JSON_TYPE], "{}", false) + wire("POST", "/api/daemon/digest/send", [...OPERATOR, ...JSON_TYPE], "{", false) + wire("HEAD", "/api/settings/voice", [], undefined, false) + next("/api/settings/voice")),
  ask(wire("POST", "/api/daemon/trigger", [...OPERATOR, ...JSON_TYPE], large(5000), false) + next("/nothing")),
  ask(wire("POST", "/nothing", [], "{}", false) + wire("OPTIONS", "/api/daemon/trigger", [], undefined, false) + next("/api/settings/rate-limits")),
  // A client that leaves in the middle of a body has asked nothing.
  { ...ask(wire("POST", "/api/daemon/trigger", [...OPERATOR, ...JSON_TYPE], '{"name":"gone"}').slice(0, -4)), leave: true }, { ...ask(...chunked("/api/daemon/trigger", ['{"name":"gone"}'], OPERATOR).slice(0, 2)), leave: true },
  ask(wire("POST", "/api/daemon/budget/reset", [...OPERATOR, ...JSON_TYPE, ["Content-Length", "2"]], "{}")), ask(wire("POST", "/api/daemon/budget/reset", [...OPERATOR, ...JSON_TYPE, ["Expect", "something"]], "{}")),
];

const switchTo = (profile: Json, more: Json = {}) => own("/api/personality/switch", { profile, ...more });
const mode = (query: string, value: Json) => own(`/api/user/autonomous?${query}`, value);
const PREFS = "SELECT chat_id, active_persona, preferences FROM user_profiles ORDER BY chat_id";
const people: Step[] = [
  get("/api/user/autonomous?chatId=new"), read(PREFS), { advance: 60_000 }, get("/api/user/autonomous?chatId=new"), mode("chatId=new", { enabled: false, hours: 5 }), get("/api/user/autonomous?chatId=new"), read(PREFS),
  mode("chatId=c%00d", { enabled: true, hours: 1.5 }), get("/api/user/autonomous?chatId=c%00d"), mode("chatId=x&userId=%E3%80%80u%E2%80%83&conversationId=v", { enabled: true }), get("/api/user/autonomous?chatId=y&userId=u"), get("/api/user/autonomous?chatId=u"),
  mode("chatId=x&userId=%20&conversationId=%0A", { enabled: true, hours: 168 }), mode("chatId=%20x%20", { enabled: true, durationHours: 1 }), mode(`chatId=${long(128, "%C4%B0")}`, { enabled: false }), mode(`chatId=${long(129, "%C4%B0")}`, { enabled: false }), mode(`chatId=c&userId=${long(127, "%20")}ab`, { enabled: false }),
  ...['{"enabled":true,"hours":1,"durationHours":168}', '{"enabled":true,"durationHours":"","hours":2}', '{"enabled":true,"durationHours":false}', '{"enabled":true,"hours":167.99999999999997}', '{"enabled":true,"hours":-0}', '{"enabled":true,"hours":3,"hours":4}', '{"ENABLED":true}', '[true]', '{"enabled":{}}', '{"enabled":true,"hours":{}}']
    .map((text) => mode("chatId=t", text)),
  read(PREFS), write("UPDATE user_profiles SET preferences = '{\"autonomousMode\":true,\"autonomousExpiresAt\":1000000000000,\"kept\":[1]}' WHERE chat_id = 'u'"), get("/api/user/autonomous?chatId=u"), read(PREFS),
  write("UPDATE user_profiles SET preferences = '{\"autonomousMode\":\"yes\"}' WHERE chat_id = 'u'"), get("/api/user/autonomous?chatId=u"), write("UPDATE user_profiles SET preferences = '{\"autonomousMode\":true,\"autonomousExpiresAt\":\"soon\"}' WHERE chat_id = 'u'"), get("/api/user/autonomous?chatId=u"),
  write("UPDATE user_profiles SET preferences = 'not json' WHERE chat_id = 'u'"), get("/api/user/autonomous?chatId=u"), get("/api/personality?chatId=u"), mode("chatId=u", { enabled: true }), switchTo("calm", { userId: "u" }), read(PREFS),
  switchTo("calm", { chatId: "\u3000w\u00a0" }), get("/api/personality?chatId=w"), get("/api/personality?chatId=%20w"), switchTo("default", { chatId: "w" }), get("/api/personality?chatId=w"), switchTo("calm", { conversationId: "conv", userId: "\ufeff" }), switchTo("calm", { chatId: "c", userId: "u1", conversationId: "c1" }), switchTo("calm\u2028", { chatId: "ls" }),
  switchTo("calm", { chatId: " ".repeat(200) }), switchTo("calm", { chatId: long(128, "\u{1F600}").slice(0, 128) }), switchTo("calm", { chatId: long(65, "\u{1F600}") }), switchTo("constructor", { chatId: "c" }), switchTo("Calm", { chatId: "c" }), switchTo("\u0130", { chatId: "c" }),
  read(PREFS), write("INSERT INTO user_profiles (chat_id, active_persona, first_seen_at, last_seen_at, updated_at) VALUES ('gone', 'removed-persona', 1, 1, 1)"), get("/api/personality?chatId=gone"),
  // What the request's own moment decides, and what the end of its body does.
  hold("late", "/api/user/autonomous?chatId=late", { enabled: true, hours: 2 }, PAGE, 5), { advance: 7_200_000 }, mode("chatId=late", { enabled: false }), finish("late"), get("/api/user/autonomous?chatId=late"),
  hold("one", "/api/personality/switch", { profile: "calm", chatId: "race" }, PAGE), hold("two", "/api/personality/switch", { profile: "default", chatId: "race" }, PAGE), finish("two"), finish("one"), get("/api/personality?chatId=race"),
  hold("list", "/api/personality/switch", { profile: "calm", chatId: "list" }, PAGE), table({ "souls.getProfiles": returns(["default"]) }), finish("list"), table({ "souls.getProfiles": returns(["default", "calm"]) }),
  hold("full", "/api/personality/switch", { profile: "calm", chatId: "x" }, PAGE), write("CREATE TRIGGER no_change BEFORE UPDATE ON user_profiles BEGIN SELECT RAISE(ABORT, 'profiles are \"closed\"'); END"), switchTo("calm", { chatId: "w" }), mode("chatId=w", { enabled: true }), finish("full"),
  write("ALTER TABLE user_profiles RENAME TO gone_profiles"), get("/api/personality?chatId=w"), get("/api/user/autonomous?chatId=w"), mode("chatId=w", { enabled: true }), switchTo("calm", { chatId: "w" }), get("/api/personality"),
];

const LIMITS = "SELECT key, scope, value FROM settings_overrides ORDER BY key, scope";
const limit = (value: Json) => own("/api/settings/rate-limits", value);
const voice = (query: string, value: Json) => own(`/api/settings/voice${query}`, value);
const settings: Step[] = [
  get("/api/settings/rate-limits"), limit({ tokensPerDay: 12345, messagesPerHour: 0 }), read(LIMITS), get("/api/settings/rate-limits"), limit({ messagesPerHour: 60, tokensPerDay: "many" }), limit({ tokensPerDay: "9e3", messagesPerMinute: "+4" }), limit({ messagesPerMinute: "1_0" }), limit({ messagesPerMinute: "0b11" }), limit({ messagesPerMinute: "\u00a07\ufeff" }),
  limit({ messagesPerMinute: 2 ** 53 }), limit({ messagesPerMinute: 2 ** 53 - 1 }), limit({ messagesPerMinute: 1_000_001 }), limit({ tokensPerDay: 1e15 }), limit({ tokensPerDay: 1e12 }), limit({ messagesPerHour: 1e-7 }), limit('{"MessagesPerHour":3}'), limit('{"messagesPerHour":3,"messagesPerHour":4}'), limit('[{"messagesPerHour":9}]'), limit('"messagesPerHour"'.replace(/^/, " [").replace(/$/, "]")), get("/api/settings/rate-limits"), read(LIMITS),
  own("/api/settings/rate-limits?x=1", { messagesPerHour: 5 }), own("/api/settings/rate-limits/", {}), ask(wire("PUT", "/api/settings/rate-limits", PAGE, "{}")), ask(wire("DELETE", "/api/settings/rate-limits", PAGE)), get("/api/settings/rate-limitsx"), get("/api/settings"),
  // The limiter the request met is the one that is told.
  hold("old", "/api/settings/rate-limits", { messagesPerMinute: 11 }, PAGE), { limits: { messagesPerMinute: 21, messagesPerHour: 22, tokensPerDay: 23 } }, finish("old"), get("/api/settings/rate-limits"), read(LIMITS), limit({ messagesPerHour: 31 }), get("/api/settings/rate-limits"),
  hold("a", "/api/settings/rate-limits", { messagesPerMinute: 1 }, PAGE, 9), limit({ messagesPerMinute: 2 }), finish("a"), get("/api/settings/rate-limits"),
  write("CREATE TRIGGER second BEFORE UPDATE ON settings_overrides WHEN NEW.key = 'rate_limit_tokens_per_day' BEGIN SELECT RAISE(ABORT, 'the second row'); END"), limit({ messagesPerMinute: 77, tokensPerDay: 78 }), get("/api/settings/rate-limits"), read(LIMITS), limit({ messagesPerMinute: 79 }), write("DROP TRIGGER second"),
  ...["?chatId=%F0%9F%98%80", "?chatId=a%26b&chatId=c", "?x=1", "?chatId", "?chatId=global", "?CHATID=q", "?chatId=a%00b", "?chatId=%", "#x", "/", "?#chatId=z"].flatMap((q) => [voice(q, { enabled: true, language: q }), get(`/api/settings/voice${q}`)]),
  ...['{"speed":"0x10","enabled":[]}', '{"speed":"1,5","enabled":-0}', '{"speed":1e400}', '{"speed":".5"}', '{"speed":{"a":1}}', '{"language":"\\u0000","speed":"\\ufeff2"}', '{"language":[[],[null],[1,[2]]]}', '{"language":false,"inputEnabled":null,"outputEnabled":true}', '{"browserSttEnabled":false,"inputEnabled":{},"language":-0}', '[1]', '{"enabled":"\\u0000"}', '{"language":1e-7}', '{"language":123456789012345680000}']
    .flatMap((text) => [voice("?chatId=w", text), get("/api/settings/voice?chatId=w")]),
  ...["PUT", "DELETE", "OPTIONS", "QUERY"].map((method) => ask(wire(method, "/api/settings/voice?chatId=w", PAGE))), read(LIMITS),
  write("CREATE TRIGGER speeds BEFORE UPDATE ON settings_overrides WHEN NEW.key = 'voice_speed' BEGIN SELECT RAISE(ABORT, 'no \"speed\"'); END"), voice("?chatId=w", { enabled: true, language: "first", speed: 3, inputEnabled: true }), get("/api/settings/voice?chatId=w"),
  ...['{"dailyLimitUsd":-1.0,"warnPct":0.5,"subLimits":{"daemonDailyUsd":0,"agentDefaultUsd":0.5,"verificationPct":1}}', '{"warnPct":0.09999999999999999}', '{"warnPct":0.9900000000000001}', '{"subLimits":{"daemonDailyUsd":null}}', '{"subLimits":{"daemonDailyUsd":-1,"verificationPct":-1},"warnPct":5}', '{"warnPct":5,"subLimits":"x","dailyLimitUsd":-9}',
    '{"interactiveTokenBudget":"1","taskReservationUsd":-1}', '{"interactiveTokenBudget":0,"taskReservationUsd":0}', '{"interactiveTokenBudget":-1.5}', '{"monthlyLimitUsd":1e-7,"dailyLimitUsd":1e300}', '[{"dailyLimitUsd":1}]', '{"monthlyLimitUsd":{}}', '{"monthlyLimitUsd":[]}', '{"dailyLimitUsd":false}', '{"warnPct":""}', '{"subLimits":{"__proto__":{"verificationPct":9}}}']
    .flatMap((text) => [own("/api/budget/config", text), get("/api/budget")]),
  ask(wire("PUT", "/api/budget/config", PAGE, "{}")), get("/api/budget/config?x"), own("/api/budget/config?x", {}),
  ...["?days=7x", "?days=0x1F", "?days=+3", "?days=%2B3", "?days=-0", "?days=Infinity", "?days=29.99", "?days=%E3%80%8012", "?DAYS=2", "?days=2#&days=9", "/%zz?days=4"].map((q) => get(`/api/budget/history${q}`)),
];

const job = (path: string) => [operate(path, {}), get("/api/daemon/jobs/{JOB}")];
const jobs: Step[] = [
  ...job("/api/consolidation/run"), ...job("/api/deployment/check"), { advance: 1 }, ...job("/api/consolidation/run"),
  table({ "engine.runCycle": { hangs: true } }), ...job("/api/consolidation/run"), ...job("/api/deployment/check"), ...job("/api/consolidation/run"), { advance: 7_200_000 }, operate("/api/consolidation/run", {}), get("/api/daemon/jobs/{JOB}"),
  // The table holds fifty: the oldest finished ones make room, the running one stays.
  { keep: "first" }, ...job("/api/deployment/check").slice(0, 1), { keep: "second" }, ...Array.from({ length: 47 }, () => operate("/api/deployment/check", {})), get("/api/daemon/jobs/{second}"), operate("/api/deployment/check", {}), get("/api/daemon/jobs/{second}"),
  operate("/api/deployment/check", {}), get("/api/daemon/jobs/{second}"), get("/api/daemon/jobs/{first}"), get("/api/daemon/jobs/{JOB}"),
  // A body that ends after another start meets that one.
  table({ "readiness.checkReadiness": { hangs: true } }), hold("late", "/api/deployment/check", {}, OPERATOR), operate("/api/deployment/check", { propose: true }), finish("late"), get("/api/daemon/jobs/{JOB}"),
  { restart: true }, get("/api/daemon/jobs/{JOB}"), operate("/api/deployment/check", {}), send("/api/daemon/budget/reset", {}, [["X-Strada-Operator-Token", "{OLD}"]]), operate("/api/daemon/budget/reset", {}),
];

// What a stop leaves to finish, and what it no longer opens.
const stopping: Step[] = [
  hold("closing", "/api/daemon/trigger", { name: "after" }, OPERATOR, 3), holdOpen("open", "/api/daemon/budget/reset", {}, OPERATOR),
  holdOpen("operator next", "/api/daemon/trigger", { name: "first" }, OPERATOR, wire("POST", "/api/daemon/trigger", [...OPERATOR, ...JSON_TYPE], '{"name":"second"}')),
  holdOpen("page next", "/api/daemon/trigger", { name: "first" }, [...PAGE, ...as("p-owner")], wire("POST", "/api/daemon/trigger", [...PAGE, ...as("p-owner"), ...JSON_TYPE], '{"name":"second"}')),
  holdOpen("read next", "/api/consolidation/run", {}, OPERATOR, next("/api/settings/rate-limits")),
  // The port of the origin a stopped server takes for its own.
  ...["http://127.0.0.1:0", "http://localhost:1", "http://localhost:80"].map((origin, i) =>
    holdOpen(`port ${i}`, "/api/daemon/trigger", { name: "first" }, OPERATOR, wire("POST", "/api/daemon/trigger", [["Origin", origin], ...as("p-owner"), ...JSON_TYPE], '{"name":"second"}'))),
  { stopping: true }, ...[0, 1, 2].map((i) => finish(`port ${i}`)), finish("closing"), finish("open"), finish("operator next"), finish("page next"), finish("read next"), { stopped: true },
];

const life = (credential: string, more: Json = {}) => ({ name: `credential ${credential}${more.tamper ?? ""}`, setup: { identity: "shared", credential, ...daemon, ...more }, steps: [{ credential: true }, operate("/api/daemon/budget/reset", {}), { clash: true }, operate("/api/daemon/budget/reset", {})] });

export const servers = [
  { name: "operator", setup: { identity: "shared", ports: [4321, 80], hosts: ["portal.example", "only.example:81", "https://full.example:9/x", " spaced.example ", "bad host"], ...daemon }, steps: operator },
  { name: "guest", setup: { identity: "shared", ...daemon }, steps: [...ownership([[], as("p-guest")]), ...profiles.map((who) => own("/api/daemon/budget/reset", {}, who))] },
  { name: "bearer", setup: { identity: "shared", token: SECRET, ...daemon }, steps: bearer },
  ...["sole", "ownerless", "guests", "broken", "half"].map((identity) => ({ name: identity, setup: { identity, ...daemon }, steps: [...kinds(everyone), operate("/api/daemon/budget/reset", {})] })),
  { name: "bodies", setup: { identity: "shared", ...daemon, users: true, services: [...daemon.services, "budget"] }, steps: bodies },
  { name: "people", setup: { identity: "none", ...daemon, users: true, config: { autonomousDefaultEnabled: true, autonomousDefaultHours: 0.4 } }, steps: people },
  { name: "settings", setup: { identity: "none", ...daemon, services: ["budget"], limits: { messagesPerMinute: 3, messagesPerHour: 0, tokensPerDay: 500 } }, steps: settings },
  { name: "jobs", setup: { identity: "none", ...daemon }, steps: jobs },
  { name: "stopping", setup: { identity: "shared", ...daemon }, steps: stopping },
  life("fresh"), life("stale"), life("directory"), life("below a file"), life("none"), life("fresh", { tamper: " " }), life("fresh", { tamper: "removed" }), life("fresh", { tamper: "same" }),
];

// The servers and requests `record-held-out.ts` asks. All data is invented.
type Json = any;
type Step = Record<string, Json>;

const JSON_TYPE: [string, string] = ["Content-Type", "application/json"];
const get = (path: string, headers: Json[] = []): Step => ({ method: "GET", path, headers });
const post = (path: string, body?: Json, headers: Json[] = [JSON_TYPE]): Step =>
  ({ method: "POST", path, headers, ...(body === undefined ? {} : { body: typeof body === "string" ? body : JSON.stringify(body) }) });
const bytes = (path: string, hex: string): Step => ({ method: "POST", path, headers: [JSON_TYPE], hex });
const set = (table: Record<string, Json>): Step => ({ table });
const returns = (value?: Json) => (value === undefined ? {} : { returns: value });
const throws = (message: string) => ({ throws: message });
const read = (db: string, sql: string): Step => ({ db, sql });
const write = (db: string, sql: string): Step => ({ db, sql, write: true });

// Bodies that are odd as JSON, whatever the route reads from them.
const ODD = ["", " ", "\t\r\n ", "null", "0", "-0", "false", "true", "\"\"", "\"text\"", "[]", "[{}]", "1e999", "{",
  "{\"a\":1}", "{\"__proto__\":{\"a\":1}}", "{\"constructor\":1}", "{\"a\":1,\"b\":2}", "{\"b\":1,\"1\":2}", "nul", "{}x", "'x'", "{\"a\":NaN}"];
const RAW = ["efbbbf7b7d", "7b226e616d65223a22ff227d", "7b226e616d65223a22c3227d", "7b226e616d65223a22eda080227d", "7b226e616d65223a2200227d"];

const AGENT = "123e4567-e89b-42d3-a456-426614174000";
const long = (n: number, c = "x") => c.repeat(n);
const cap = "\u{1F600}";

function commandBodies(path: string, own: string[]): Step[] {
  return [...ODD, ...own].map((body) => post(path, body));
}

const control: Step[] = [
  ...commandBodies("/api/daemon/trigger", [
    '{"name":"nightly"}', '{"name":""}', '{"name":5}', '{"name":null}', '{"name":["a"]}', '{"name":{}}', '{"name":true}',
    '{"name":"nightly","x":1}', '{"name":"nightly","x":1,"y":2}', '{"x":1}', '{"name":"a","name":"nightly"}',
    `{"name":"${long(200)}"}`, `{"name":"${long(201)}"}`, `{"name":"${cap.repeat(100)}"}`, `{"name":"${cap.repeat(100)}a"}`,
    '{"name":"\\ud800"}', '{"name":"q\\"\\\\\\u0000\\u2028é"}', '{"name":"nightly","__proto__":1}',
  ]),
  ...RAW.map((hex) => bytes("/api/daemon/trigger", hex)),
  set({ "heartbeat.fireNow": returns({ status: "refused", gate: "not_due", reason: "not due yet" }) }),
  post("/api/daemon/trigger", { name: "nightly" }),
  set({ "heartbeat.fireNow": returns({ status: "not_found" }) }), post("/api/daemon/trigger", { name: "a'b" }),
  set({ "heartbeat.fireNow": returns({ status: "approval" }) }), post("/api/daemon/trigger", { name: "nightly" }),
  set({ "heartbeat.fireNow": throws("the loop broke") }), post("/api/daemon/trigger", { name: "nightly" }),
  ...["APPLICATION/JSON", "application/json;charset=x", " application/json ; a=b", "application/jsonx", "text/json", "", ";application/json",
    "application/json,text/plain"].map((type) => post("/api/daemon/trigger", { name: 1 }, [["Content-Type", type]])),
  post("/api/daemon/trigger", { name: 1 }, []),
  post("/api/daemon/trigger", { name: 1 }, [["Content-Type", "text/plain"], JSON_TYPE]),
  post("/api/daemon/trigger", { name: 1 }, [JSON_TYPE, ["Content-Type", "text/plain"]]),
  post("/api/daemon/trigger", undefined, [JSON_TYPE]),
  post("/api/daemon/trigger?x=1", { name: "nightly" }), post("/api/daemon/trigger/", { name: "nightly" }),

  post("/api/daemon/circuit/reset", { name: "nightly" }), post("/api/daemon/circuit/reset", { name: "none'" }),
  post("/api/daemon/circuit/reset", { name: 1 }),
  read("daemon", "SELECT trigger_name, state, consecutive_failures, cooldown_ms, last_failure_time FROM circuit_breaker_state"),

  ...commandBodies("/api/daemon/budget/reset", ['{"a":1,"__proto__":2}']), ...RAW.map((hex) => bytes("/api/daemon/budget/reset", hex)),

  ...commandBodies("/api/daemon/digest/send", []).slice(0, 4),
  set({ "digest.sendDigest": returns({ markdown: "x", delivered: false, reason: "no channel" }) }), post("/api/daemon/digest/send", {}),
  set({ "digest.sendDigest": returns({ markdown: "x", delivered: false }) }), post("/api/daemon/digest/send", {}),
  set({ "digest.sendDigest": throws("digest \"broke\"") }), post("/api/daemon/digest/send", {}),
  get("/api/daemon/digest/preview"), get("/api/daemon/digest/preview?x"),
  set({ "digest.previewDigest": throws("no preview") }), get("/api/daemon/digest/preview"),

  ...commandBodies("/api/daemon/notify", [
    '{"level":"high","message":"hi"}', '{"message":"hi","level":"low"}', '{"level":"HIGH","message":"hi"}', '{"level":1,"message":""}',
    '{"level":"high","message":""}', '{"level":"high","message":5}', '{"level":null,"message":null,"z":1}', '{"level":["high"],"message":"x"}',
    `{"level":"silent","message":"${long(1000)}"}`, `{"level":"critical","message":"${long(1001)}"}`, `{"level":"high","message":"${cap.repeat(500)}b"}`,
    '{"level":"medium","message":"\\ud83d \\udc00 é"}',
  ]),
  set({ "notifications.notify": returns({ deliveredTo: [], missed: "chat \ud800 is off" }) }), post("/api/daemon/notify", { level: "low", message: "m" }),
  set({ "notifications.notify": returns({ deliveredTo: ["dashboard"], missed: "chat" }) }), post("/api/daemon/notify", { level: "low", message: "m" }),
  set({ "notifications.notify": throws("router down") }), post("/api/daemon/notify", { level: "low", message: "m" }),

  ...["", "?", "?limit=5", "?limit=5.9", "?limit=%35", "?limit=+7", "?limit=%2B7", "?limit=-3", "?limit=0", "?limit=1000", "?limit=1001",
    "?limit=1e3", "?limit=0x10", "?limit=12abc", "?limit=", "?limit=a&limit=4", "?limit=3&limit=a", "?LIMIT=2", "?limit=%C2%A08", "?limit=99999999999999999999999",
    "?a=1#limit=2", "?limit=4#&limit=9", "?limit=\xe9", "?%6Cimit=6", "?limit=%zz", "?limit=2;level=low", "?level=low", "?level=", "?level=LOW", "?level=low&level=x",
    "?level=high&limit=2", "?level=l%6fw", "?level=low%00"].flatMap((q) => [get(`/api/daemon/notifications${q}`)]),
  ...["", "?limit=1", "?limit=abc", "?limit=%31"].map((q) => get(`/api/daemon/audit${q}`)),
  set({ "notifications.getHistory": throws("history gone") }), get("/api/daemon/notifications"),
  get("/api/daemon/audit/"), get("/api/daemon/notifications/x"),

  ...commandBodies(`/api/agents/${AGENT}/stop`, ['{"force":true}', '{"force":false}', '{"force":1}', '{"force":null}', '{"force":"true"}', '{"force":true,"x":1}']),
  set({ "control.stopAgent": throws("Agent is busy") }), post(`/api/agents/${AGENT}/stop`, { force: true }),
  post(`/api/agents/${AGENT}/start`, {}), post(`/api/agents/${AGENT}/start`, { a: 1 }),
  set({ "control.startAgent": throws("") }), post(`/api/agents/${AGENT}/start`, {}),
  ...commandBodies(`/api/agents/${AGENT}/budget`, ['{"usd":2.5}', '{"usd":0}', '{"usd":-0}', '{"usd":-1}', '{"usd":1e999}', '{"usd":-1e999}', '{"usd":"1"}',
    '{"usd":null}', '{"usd":1e-7}', '{"usd":123456789012345680000000}', '{"usd":0.1,"usd":0.30000000000000004}', '{"usd":5e-324}']),
  set({ "control.setBudgetCap": throws("Agent not found: x") }), post(`/api/agents/${AGENT}/budget`, { usd: 1 }),
  ...[AGENT.toUpperCase(), "123", `${AGENT}0`, "%31", AGENT.replace("4", "%34"), AGENT.replace("-42", "-12")].flatMap((id) => [post(`/api/agents/${id}/stop`, {}), post(`/api/agents/${id}/budget`, { usd: 1 })]),
  get(`/api/agents/${AGENT}/stop`), post(`/api/agents/${AGENT}/stop?x=1`, {}), post(`/api/agents/${AGENT}/restart`, {}),

  ...commandBodies("/api/delegations/tier", ['{"type":"code_review","tier":"cheap"}', '{"type":"","tier":"cheap"}', '{"type":"a","tier":"Cheap"}', '{"tier":3}',
    `{"type":"${long(101)}","tier":"premium"}`, `{"type":"${long(100, "é")}","tier":"premium"}`, '{"type":"b","tier":"local","z":0}']),
  { tier: "code_review" }, { tier: "b" },

  ...commandBodies("/api/consolidation/undo", ['{"logId":"log-1"}', '{"logId":""}', `{"logId":"${long(201)}"}`, '{"logId":7}']),
  set({ "engine.undo": throws("no such log: 'x'") }), post("/api/consolidation/undo", { logId: "log-2" }),
  post("/api/consolidation/run", { a: 1 }), post("/api/consolidation/run", {}), get("/api/daemon/jobs/{JOB}"), get("/api/daemon/jobs/{JOB}?x=1"),
  get("/api/daemon/jobs/{JOB}/"), get("/api/daemon/jobs/"), get("/api/daemon/jobs/%2e"),
  set({ "engine.runCycle": throws("cycle failed") }), { advance: 1500 }, post("/api/consolidation/run", {}), get("/api/daemon/jobs/{JOB}"),
  { advance: 3_599_999 }, get("/api/daemon/jobs/{JOB}"), { advance: 1 }, get("/api/daemon/jobs/{JOB}"),
  set({ "engine.runCycle": { hangs: true } }), post("/api/consolidation/run", {}), post("/api/consolidation/run", {}), get("/api/daemon/jobs/{JOB}"),
  get("/api/consolidation/preview"), get("/api/consolidation/preview?a"), set({ "engine.preview": returns({ enabled: false, clusters: 1, "2": "x" }) }), get("/api/consolidation/preview"),
  set({ "engine.preview": throws("preview failed") }), get("/api/consolidation/preview"),

  ...commandBodies("/api/deployment/check", ['{"propose":false}', '{"propose":"yes"}', '{"propose":null}', '{"propose":true,"q":1}']).filter((s) => s.body !== "{}" && s.body !== '{"propose":false}'),
  post("/api/deployment/check", {}), get("/api/daemon/jobs/{JOB}"),
  post("/api/deployment/check", { propose: false }), get("/api/daemon/jobs/{JOB}"),
  post("/api/deployment/check", { propose: true }), get("/api/daemon/jobs/{JOB}"),
  set({ "readiness.checkReadiness": returns({ ready: false, reason: "tests fail", testPassed: false, gitClean: true, branchMatch: true, timestamp: 7, cached: true }) }),
  post("/api/deployment/check", { propose: true }), get("/api/daemon/jobs/{JOB}"),
  set({ "readiness.checkReadiness": throws("git is missing") }), post("/api/deployment/check", {}), get("/api/daemon/jobs/{JOB}"),
];

const ready = { ready: true, testPassed: true, gitClean: true, branchMatch: true, timestamp: 5, cached: false };
const cli = ["heartbeat", "queue", "cli"];

// ---- reads ----------------------------------------------------------------------------------
const decision = (more: Json = {}) => ({ provider: "one", reason: "r", task: { type: "t", complexity: "c", criticality: "k" }, timestamp: 3, ...more });
const activity = ["/api/agent-activity", "/api/agent-activity?chatId=c1", "/api/agent-activity?chatId=c1&userId=%20u1%20&conversationId=v", "/api/agent-activity?chatId=&userId=%20",
  "/api/agent-activity?chatId=c1&conversationId=%09v1%0A", "/api/agent-activity?chatId=a+b%2Bc", "/api/agent-activity?userId=%EF%BB%BFz%C2%A0", "/api/agent-activity?chatId=%ED%A0%80",
  "/api/agent-activity?chatId=\xc3\xa9", "/api/agent-activity?chatId=a#b", "/api/agent-activity?chatId=a%23b", "/api/agent-activity?chatId=a\\b", "/api/agent-activity?chatId=a\tb",
  "/api/agent-activityx", "/api/agent-activity/"];
const hosts = ["127.0.0.1:99999", "127.0.0.1:", "127.0.0.1:80", "LOCALHOST", "localhost.", "[::1]", "[::1]:3", "127.1", "0x7f.1", "[::ffff:127.0.0.1]", "127.0.0.1:0", "127.0.0.1:65536", "127.0.0.1:65535",
  "127.0.0.1:1x", "10.0.0.999", "1.2.3.4.5", "256.1.1.1", "[::1", "[:::1]", "[1:2:3:4:5:6:7:8:9]", "[fe80::1%25eth0]", "[::1]x", "127.0.0.1 ", "127.0.0.1:0099999", "[::]", "0.0.0.0", "[1::2::3]"]
  .flatMap((host) => ["/api/agent-activity?chatId=h", "/api/models/scores?workload=planning"].map((p) => get(p, [["Host", host]])));

const providerList = [{ name: "one", configured: true, label: "One", defaultModel: "m-1" }, { name: "two", configured: false }];
const providers: Step[] = [
  ...["", "?withModels=true", "?withModels=TRUE", "?withModels=true&withModels=x", "?withModels=x&withModels=true", "?withModels=tru%65", "?withModels", "?withModels=true%20"]
    .map((q) => get(`/api/providers/available${q}`)),
  ...["", "?provider=one", "?provider=", "?provider=none", "?provider=tw%6f", "?provider=one&provider=two"].map((q) => get(`/api/providers/models${q}`)),
  set({ "providers.getModelCatalogFreshness": returns({ stale: true, fetchedAt: 9, name: "renamed" }) }), get("/api/providers/models"),
  set({ "providers.getModelCatalogFreshness": returns(null) }), get("/api/providers/models"),
  set({ "providers.getModelCatalogFreshness": throws("freshness failed") }), get("/api/providers/models"),
  set({ "providers.getModelCatalogFreshness": null }), get("/api/providers/models"),
  set({ "providers.listAvailableWithModels": throws("no list") }), get("/api/providers/models"), get("/api/providers/available?withModels=true"), get("/api/models/scores?workload=planning"),
  set({ "providers.listAvailableWithModels": null }), get("/api/providers/models"), get("/api/providers/models?provider=two"), get("/api/providers/available?withModels=true"), get("/api/models/scores?workload=planning"),
  ...["", "?chatId=c1", "?chatId=", "?chatId=c1&userId=u%20", "?chatId=c1&userId=%20&conversationId=v1", `?chatId=${long(128)}`, `?chatId=${long(129)}`, `?chatId=${"%F0%9F%98%80".repeat(64)}`,
    `?chatId=${"%F0%9F%98%80".repeat(64)}a`, `?chatId=c&userId=${long(129)}`, `?chatId=c&conversationId=${long(129)}`, "x?chatId=c1", "/x?chatId=c2", "?chatId=%20", "?chatId=%FF"].map((q) => get(`/api/providers/active${q}`)),
  set({ "providers.getActiveInfo": returns(null), "providers.listExecutionCandidates": null }), get("/api/providers/active?chatId=c1"),
  set({ "providers.getActiveInfo": throws("active failed") }), get("/api/providers/active?chatId=c1"),
  set({ "providers.getActiveInfo": returns({}), "providers.listExecutionCandidates": throws("pool failed") }), get("/api/providers/active?chatId=c1"),
  get("/api/rag/status"), get("/api/rag/status?x"), set({ "embedding.getStatus": throws("rag failed") }), get("/api/rag/status"),
  ...ODD.filter((b) => b !== "{}x").map((b) => post("/api/providers/switch", b)),
  ...[{ chatId: "c1", provider: "one" }, { chatId: "c1", provider: "one", model: "" }, { chatId: "c1", provider: "one", model: null }, { chatId: "c1", provider: "one", model: "a/b:c-1.0_x" },
    { chatId: "c1", provider: "one", model: "a b" }, { chatId: "c1", provider: "one", model: long(128) }, { chatId: "c1", provider: "one", model: long(129) }, { chatId: "c1", provider: "one", model: "m\n" },
    { chatId: "c1", provider: "none\"x" }, { chatId: "", provider: "one" }, { chatId: "c1" }, { provider: "one" }, { chatId: long(129), provider: "one" }, { chatId: cap.repeat(64), provider: "one" },
    { chatId: "c1", provider: "one", userId: long(129) }, { chatId: "c1", provider: "one", conversationId: long(129) }, { chatId: "c1", provider: "one", userId: " u ", conversationId: "v" },
    { chatId: "c1", provider: "one", userId: null, conversationId: " v " }, { chatId: " c1 ", provider: "one", userId: "", conversationId: "" }, { chatId: "c1", provider: "one", userId: 5 },
    { chatId: "c1", provider: "one", userId: 0 }, { chatId: "c1", provider: "one", userId: {} }, { chatId: "c1", provider: "one", conversationId: true }, { chatId: "c1", provider: "one", userId: "u", conversationId: 5 },
    { chatId: "c1", provider: "one", hardPin: true }, { chatId: "c1", provider: "one", hardPin: 1 }, { chatId: "c1", provider: "one", hardPin: "true", selectionMode: "strada-hard-pin" },
    { chatId: "c1", provider: "one", selectionMode: "other" }, { chatId: "c1", provider: "one", selectionMode: ["strada-hard-pin"] }, { chatId: "c1", provider: " one" }].map((b) => post("/api/providers/switch", b, [])),
  post("/api/providers/switch", '{"chatId":"\\ud800","provider":"\\udfff"}'),
  ...['{"chatId":"c1","provider":{"toString":1}}', '{"chatId":"c1","provider":"one","model":{"toString":1}}'].map((b) => post("/api/providers/switch", b)),
  set({ "providers.setPreference": throws("not saved") }), post("/api/providers/switch", { chatId: "c1", provider: "one" }),
  set({ "providers.listAvailable": throws("list broke") }), post("/api/providers/switch", { chatId: "c1", provider: "one" }), get("/api/providers/available"),
  get("/api/providers/intelligence?provider=one"), get("/api/providers/capabilities"),
  set({ "providers.listAvailable": returns(providerList) }),
  ...["", "?provider=", "?provider=one", "?provider=two", "?provider=nope", "?provider=a%20b", `?provider=${long(65)}`, `?provider=${long(64)}`, "x?provider=one", "?provider=one%0A"].map((q) => get(`/api/providers/intelligence${q}`)),
  get("/api/providers/capabilities"), get("/api/providers/capabilities?x"),

  ...activity.map((p) => get(p)), ...hosts,
  set({ "router.getRecentDecisions": returns([decision(), decision({ model: "" }), decision({ model: "own" }), decision({ model: null, identityKey: "z" }), decision({ provider: "two" }), decision({ provider: "gone" })]) }),
  get("/api/agent-activity?chatId=c1"),
  set({ "providers.getActiveInfo": returns({ provider: "one", providerName: "one", model: "active-m" }) }), get("/api/agent-activity?chatId=c1"),
  set({ "providers.getActiveInfo": returns({ providerName: "two", model: "" }) }), get("/api/agent-activity?chatId=c1"),
  set({ "providers.getActiveInfo": throws("active failed") }), get("/api/agent-activity?chatId=c1"),
  set({ "router.getRecentDecisions": returns([]), "router.getRecentExecutionTraces": null, "router.getRecentPhaseOutcomes": null, "router.getPhaseScoreboard": null }), get("/api/agent-activity"),
  set({ "router.getPreset": throws("preset failed") }), get("/api/agent-activity"), set({ "router.getPreset": returns("budget") }),
  set({ "router.getRecentDecisions": throws("decisions failed") }), get("/api/agent-activity"),

  ...["", "?workload=planning", "?workload=nope", "?workload=", "?workload=PLANNING", "?workload=plannin%67", "?workload=constructor"].map((q) => get(`/api/models/scores${q}`)),
  set({ "providers.listAvailableWithModels": returns([{ name: " ONE ", models: [" a ", "b", "a"] }, { name: "two" }, { name: "İx", models: null }, { name: "one", models: ["z"] }]) }), get("/api/models/scores?workload=planning"),
  set({ "router.getDynamicProfileSnapshots": throws("snap failed") }), get("/api/models/scores?workload=planning"),
  set({ "router.getDynamicModelRankings": throws("rank failed") }), get("/api/models/scores?workload=planning"),
  set({ "router.getDynamicProfileSnapshots": null }), get("/api/models/scores"),

  ...ODD.filter((b) => b !== "{}x").map((b) => post("/api/routing/preset", b)),
  ...[{ preset: "budget" }, { preset: " performance\n" }, { preset: "Budget" }, { preset: ["budget"] }, { preset: 1 }, { preset: "constructor" }].map((b) => post("/api/routing/preset", b, [])),
  set({ "router.setPreset": throws("not set") }), post("/api/routing/preset", { preset: "balanced" }),

  post("/api/models/refresh", ""), post("/api/providers/models/refresh"), { advance: 60_000 },
  set({ "providers.refreshCatalog": returns(null) }), post("/api/providers/models/refresh"), { advance: 59_999 }, post("/api/models/refresh"), { advance: 1 },
  set({ "providers.refreshCatalog": throws("refresh failed") }), post("/api/models/refresh"), { advance: 60_000 }, set({ "providers.refreshCatalog": null }), post("/api/models/refresh"), post("/api/models/refresh"),

  get("/api/mcp/status"), get("/api/mcp/status?a"), post("/api/mcp/status"), post("/api/mcp/reconnect"), post("/api/mcp/reconnect?x"), get("/api/mcp/reconnect?x"),
  set({ "tools.tryStradaMcpReconnect": returns(false), "tools.getStradaMcpRuntimeStatus": returns(null) }), post("/api/mcp/reconnect"), get("/api/mcp/status"),
  set({ "tools.getStradaMcpRuntimeStatus": throws("status failed") }), post("/api/mcp/reconnect"), get("/api/mcp/status"),
  set({ "tools.tryStradaMcpReconnect": throws("no bridge") }), post("/api/mcp/reconnect"),
  set({ "tools.getStradaMcpRuntimeStatus": null, "tools.tryStradaMcpReconnect": returns(true) }), post("/api/mcp/reconnect"), get("/api/mcp/status"),
  set({ "tools.tryStradaMcpReconnect": null }), post("/api/mcp/reconnect"),
];

const mcpStatus = { installed: true, sourcePath: "/x/y", version: "1.2.3", toolCount: 3, resourceCount: 2, promptCount: 1, bridgeConfigured: true, bridgeConnected: false, bridgeState: "down",
  availableToolCount: 1, unavailableToolCount: 2, activeEditorPort: null, activeEditorInstanceId: "id", activeEditorProjectName: null, editorSelectionSource: null, editorDiscoveryCount: 0,
  bridgeUnavailableReason: "why", lastError: "err", bridgeProtocolVersion: "2", bridgeCapabilityMethodCount: 4, installSource: null, refusedCopy: { path: "/p", reason: "no" } };

// ---- people and settings --------------------------------------------------------------------
const identityQueries = ["", "?chatId=", "?chatId=c1", "?chatId=c1&userId=%20u%20", "?chatId=c1&conversationId=v", `?chatId=${long(129)}`, `?chatId=c&userId=${long(129)}`, "?chatId=%E9", "?chatId=a+b", "?ChatId=c1", "?chatId=c1#x", "?userId=u"];
const people: Step[] = [
  ...["", "?chatId=c1", "?chatId=", "?chatId=%20", "?chatid=c1", "?chatId=c%311"].map((q) => get(`/api/personality${q}`)),
  set({ "users.getProfile": returns({ preferences: {}, activePersona: "default" }) }), get("/api/personality?chatId=c1"),
  set({ "users.getProfile": returns({ preferences: {}, activePersona: "" }) }), get("/api/personality?chatId=c1"),
  set({ "users.getProfile": returns(null) }), get("/api/personality?chatId=c1"),
  set({ "users.getProfile": throws("profile failed") }), get("/api/personality?chatId=c1"), get("/api/user/autonomous?chatId=c1"),
  set({ "users.getProfile": null }), get("/api/personality?chatId=c1"), get("/api/user/autonomous?chatId=c1"),
  set({ "souls.getContent": throws("content failed") }), get("/api/personality"), set({ "souls.getContent": returns("text \ud800") }), 
  set({ "souls.getActiveProfile": throws("active failed") }), get("/api/personality"), set({ "souls.getActiveProfile": returns("casual") }),

  ...ODD.filter((b) => b !== "{}x").map((b) => post("/api/personality/profiles", b)),
  ...[{ name: "mine", content: "text" }, { name: " mine\t", content: " " }, { name: "mine", content: "" }, { name: "default", content: "x" }, { name: "Default", content: "x" }, { name: "a b", content: "x" }, { name: "é", content: "x" },
    { name: "a\n", content: "x" }, { name: 5, content: "x" }, { name: "mine", content: 5 }, { name: "mine", content: long(10_240) }, { name: "mine", content: long(10_241) }, { name: "mine", content: cap.repeat(2_560) },
    { name: "mine", content: long(12_270) }, { name: "mine", content: long(4_096, "é") }, { name: "constructor", content: "x" }].map((b) => post("/api/personality/profiles", b, [])),
  post("/api/personality/profiles", '{"name":"mine","content":"a\\u0000b"}'),
  set({ "souls.saveProfile": returns(false) }), post("/api/personality/profiles", { name: "mine", content: "x" }),
  set({ "souls.saveProfile": throws("disk full") }), post("/api/personality/profiles", { name: "mine", content: "x" }),
  set({ "souls.saveProfile": returns(true), "souls.getProfiles": throws("profiles failed") }), post("/api/personality/profiles", { name: "mine", content: "x" }),
  ...["mine", "", "a%20b", "mine?x=1", "%6Dine", "default", "Casual", "casual", "a/b", "a%2Fb", "%", "mine#x", "?x", "%00"].map((n) => ({ method: "DELETE", path: `/api/personality/profiles/${n}`, headers: [] })),
  set({ "souls.getProfiles": returns(["default", "casual", "mine"]) }), { method: "DELETE", path: "/api/personality/profiles/mine", headers: [] },
  set({ "souls.deleteProfile": returns(false) }), { method: "DELETE", path: "/api/personality/profiles/mine", headers: [] },
  set({ "souls.deleteProfile": throws("busy") }), { method: "DELETE", path: "/api/personality/profiles/mine", headers: [] },

  ...ODD.filter((b) => b !== "{}x").map((b) => post("/api/personality/switch", b)),
  ...[{ profile: "casual", chatId: "c1" }, { profile: " casual ", chatId: " c1 " }, { profile: "casual" }, { profile: "casual", chatId: " " }, { profile: "casual", userId: " u " }, { profile: "casual", chatId: "c", userId: 5, conversationId: " v" },
    { profile: "nope", chatId: "c" }, { profile: "a b", chatId: "c" }, { profile: "casual", chatId: long(129) }, { profile: "casual", chatId: ` ${long(128)} ` }, { profile: "casual", chatId: "c", userId: cap.repeat(65) }, { profile: ["casual"], chatId: "c" },
    { profile: "casual", chatId: ["c"] }].map((b) => post("/api/personality/switch", b, [])),
  set({ "users.setActivePersona": throws("not kept") }), post("/api/personality/switch", { profile: "casual", chatId: "c1" }),
  set({ "users.setActivePersona": null }), post("/api/personality/switch", { profile: "casual", chatId: "c1" }),
  set({ "souls.getProfiles": throws("profiles failed") }), post("/api/personality/switch", { profile: "casual", chatId: "c1" }),

  ...identityQueries.map((q) => get(`/api/user/autonomous${q}`)),
  set({ "users.isAutonomousMode": returns({ enabled: true }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.isAutonomousMode": returns({ enabled: true, expiresAt: 5, remainingMs: 1.5 }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.isAutonomousMode": returns({ enabled: false, expiresAt: 5 }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.getProfile": returns({ preferences: { autonomousMode: false } }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.getProfile": returns({ preferences: { autonomousMode: "yes", autonomousExpiresAt: 3 } }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.getProfile": returns({ preferences: {} }) }), get("/api/user/autonomous?chatId=c1"),
  set({ "users.setAutonomousMode": throws("not saved") }), get("/api/user/autonomous?chatId=c1"), set({ "users.setAutonomousMode": returns() }),
  set({ "users.isAutonomousMode": throws("state failed") }), get("/api/user/autonomous?chatId=c1"),
  ...identityQueries.map((q) => post(`/api/user/autonomous${q}`, { enabled: true }, [])),
  ...ODD.filter((b) => b !== "{}x").map((b) => post("/api/user/autonomous?chatId=c1", b)),
  ...['{"enabled":false}', '{"enabled":1}', '{"enabled":"true"}', '{"enabled":true,"hours":1}', '{"enabled":true,"hours":0.5}', '{"enabled":true,"hours":168}', '{"enabled":true,"hours":168.1}', '{"enabled":true,"hours":2.5}',
    '{"enabled":true,"hours":"2"}', '{"enabled":true,"hours":null}', '{"enabled":true,"durationHours":null}', '{"enabled":true,"durationHours":null,"hours":3}', '{"enabled":true,"durationHours":2,"hours":999}',
    '{"enabled":true,"durationHours":0,"hours":3}', '{"enabled":true,"hours":1e999}', '{"enabled":false,"hours":4}', '{"enabled":true,"hours":1.0000001}', '{"enabled":true,"hours":[2]}', '{"enabled":true,"hours":false}'].map((b) => post("/api/user/autonomous?chatId=c1&userId=%20", b, [])),
  set({ "users.setAutonomousMode": throws("not saved") }), post("/api/user/autonomous?chatId=c1", { enabled: true }),
];

const settings: Step[] = [
  get("/api/settings/rate-limits"), get("/api/settings/rate-limits?x"), { method: "HEAD", path: "/api/settings/rate-limits", headers: [] },
  ...ODD.map((b) => post("/api/settings/rate-limits", b)),
  ...['{"messagesPerMinute":5}', '{"messagesPerMinute":"7"}', '{"messagesPerMinute":" 8 "}', '{"messagesPerMinute":""}', '{"messagesPerMinute":" "}', '{"messagesPerMinute":null}', '{"messagesPerMinute":true}', '{"messagesPerMinute":[3]}',
    '{"messagesPerMinute":[]}', '{"messagesPerMinute":{}}', '{"messagesPerMinute":-1}', '{"messagesPerMinute":-0}', '{"messagesPerMinute":1.5}', '{"messagesPerMinute":"0x10"}', '{"messagesPerMinute":"1e2"}', '{"messagesPerMinute":1e999}', '{"messagesPerMinute":"abc\\ud800"}',
    '{"messagesPerMinute":9007199254740993}', '{"messagesPerMinute":1e21}', '{"dailyBudgetUsd":1.25,"monthlyBudgetUsd":"2.5"}', '{"dailyBudgetUsd":-0.5}', '{"tokensPerDay":1000000,"messagesPerHour":-3}', '{"messagesPerHour":2,"messagesPerMinute":"x"}',
    '{"dailyBudgetUsd":"Infinity"}', '{"dailyBudgetUsd":0.1234567890123}', '{"tokensPerDay":"12px"}', '{"other":1}'].map((b) => post("/api/settings/rate-limits", b, [])),
  get("/api/settings/rate-limits"), read("daemon", "SELECT key, scope, value FROM settings_overrides ORDER BY key, scope"),
  ...["", "?chatId=c1", "?chatId=", "?chatId=%20x", "?chatId=\xff"].map((q) => get(`/api/settings/voice${q}`)),
  ...ODD.map((b) => post("/api/settings/voice", b)),
  ...['{"enabled":true,"language":"tr","speed":1.25}', '{"enabled":"false","language":null,"speed":null}', '{"enabled":0,"language":["a",["b",null]],"speed":"fast"}', '{"enabled":"","language":{},"speed":[1.5]}',
    '{"enabled":null,"language":1e21,"speed":1e-7}', '{"language":{"toString":1,"valueOf":2},"enabled":false}', '{"language":{"toString":1}}', '{"language":[{"toString":null}],"enabled":true}', '{"speed":{"toString":1,"valueOf":null},"language":"kept"}',
    '{"inputEnabled":true,"outputEnabled":false,"browserSttEnabled":"true"}', '{"inputEnabled":1,"browserSttEnabled":true}', '{"language":"\\ud800é"}', '{"speed":-0}', '{"speed":true}', '{"speed":" 2.5x"}', '{"speed":"Infinity"}', '{"speed":"-.5e1"}', '{"speed":""}']
    .flatMap((b) => [post("/api/settings/voice?chatId=v1", b, []), get("/api/settings/voice?chatId=v1")]),
  read("daemon", "SELECT key, scope, value FROM settings_overrides ORDER BY key, scope"),
  { method: "HEAD", path: "/api/settings/voice?chatId=v1", headers: [] }, { method: "PUT", path: "/api/settings/voice", headers: [] }, { method: "PATCH", path: "/api/settings/voice", headers: [], body: "{}" },
  write("daemon", "UPDATE settings_overrides SET value = 'broken' WHERE key LIKE '%_enabled'"), get("/api/settings/voice?chatId=v1"),

  get("/api/budget"), get("/api/budget?x"), post("/api/budget", {}), get("/api/budget/"),
  ...["", "?days=1", "?days=0", "?days=31", "?days=30.9", "?days=-4", "?days=x", "?days=", "?days=%2010", "?days=1e1", "/x?days=2", "x", "?days=5&days=6"].map((q) => get(`/api/budget/history${q}`)),
  post("/api/budget/history", {}),
  ...ODD.map((b) => post("/api/budget/config", b)),
  ...['{"dailyLimitUsd":5}', '{"dailyLimitUsd":-1}', '{"dailyLimitUsd":-0.5}', '{"dailyLimitUsd":-2}', '{"dailyLimitUsd":0}', '{"dailyLimitUsd":-0}', '{"dailyLimitUsd":"5"}', '{"dailyLimitUsd":null}', '{"dailyLimitUsd":1e999}', '{"dailyLimitUsd":-1e999}', '{"monthlyLimitUsd":"x","dailyLimitUsd":true}',
    '{"warnPct":0.1}', '{"warnPct":0.99}', '{"warnPct":1}', '{"warnPct":0}', '{"warnPct":"a"}', '{"subLimits":{}}', '{"subLimits":[]}', '{"subLimits":null}', '{"subLimits":{"daemonDailyUsd":-1}}', '{"subLimits":{"agentDefaultUsd":3,"x":1}}', '{"subLimits":{"verificationPct":1.01}}',
    '{"subLimits":{"verificationPct":0.5,"daemonDailyUsd":"q"}}', '{"interactiveTokenBudget":-1}', '{"interactiveTokenBudget":-2}', '{"interactiveTokenBudget":1.5}', '{"taskReservationUsd":-1}', '{"taskReservationUsd":2}', '{"dailyLimitUsd":10,"monthlyLimitUsd":4}', '{"dailyLimitUsd":-1,"monthlyLimitUsd":-1}',
    '{"unknown":1,"dailyLimitUsd":2}', '{"__proto__":{"dailyLimitUsd":3}}', '{"dailyLimitUsd":0.1234567,"monthlyLimitUsd":1e21}'].map((b) => post("/api/budget/config", b, [])),
  get("/api/budget"),
];

// ---- the system routes ----------------------------------------------------------------------
const usage = (table: Record<string, Json>, ...paths: string[]): Step[] => [set(table), ...paths.map((p) => get(p))];
const task = (id: string, chatId: string, channelType: string, status: string, createdAt: number, updatedAt: number) => ({ id, chatId, channelType, title: id, status, createdAt, updatedAt });
const system: Step[] = [
  ...["/api/agents", "/api/delegations", "/api/consolidation", "/api/deployment", "/api/agents?x", "/api/sessions", "/api/sessions?x", "/api/tools", "/api/channels", "/api/memory", "/api/metrics", "/api/metrics?x", "/api/identity", "/api/maintenance", "/api/chain-resilience", "/api/config", "/api/system/boot", "/health", "/ready"].map((p) => get(p)),
  post("/api/deployment", {}), post("/api/agents", {}), post("/api/sessions", {}),
  ...usage({ "usages.getAllAgentUsages": throws("usages failed") }, "/api/agents"), ...usage({ "usages.getAllAgentUsages": returns([]), "usages.getGlobalUsage": throws("global failed") }, "/api/agents"),
  ...usage({ "usages.getGlobalUsage": returns({ usedUsd: 1 }), "agents.getActiveCount": throws("count failed") }, "/api/agents"), ...usage({ "agents.getAllAgents": throws("agents failed") }, "/api/agents"),
  ...usage({ "delegationLog.getStats": throws("stats failed") }, "/api/delegations"), ...usage({ "delegations.getActiveDelegations": throws("active failed") }, "/api/delegations"),
  ...usage({ "consolidation.getStats": returns({ enabled: "own", "3": 1 }) }, "/api/consolidation"), ...usage({ "consolidation.getStats": throws("x") }, "/api/consolidation"),
  ...usage({ "deployment.getHistory": throws("x") }, "/api/deployment"), ...usage({ "deployment.getStats": throws("x") }, "/api/deployment"),
  ...usage({ "sessions.getSessions": returns([["b", 5, 0], ["a", 5, 2]]), "tasks.listAllActiveTasks": returns([]) }, "/api/sessions"),
  ...usage({ "tasks.listAllActiveTasks": throws("tasks failed") }, "/api/sessions"), ...usage({ "sessions.getSessions": throws("sessions failed") }, "/api/sessions"),
  ...usage({ "tasks.countActiveForegroundTasks": returns(0) }, "/api/metrics"), ...usage({ "tasks.countActiveForegroundTasks": throws("count failed") }, "/api/metrics"),
  ...usage({ "tools.getAllTools": throws("tools failed") }, "/api/tools"),
  ...usage({ "memory.getHealth": throws("x"), "memory.getDecayStats": throws("x"), "channel.isHealthy": returns(false) }, "/api/memory", "/api/maintenance", "/api/channels", "/health", "/ready"),
  ...usage({ "memory.getHealth": returns({ healthy: false, issues: ["a", "b"], storageUsagePercent: 99.5, indexHealth: "critical" }), "memory.getDecayStats": null }, "/api/memory", "/api/maintenance", "/ready"),
];

const instinct = (id: string, name: string, type: string, status: string, action: Json, more = "NULL", updated = 20) =>
  `INSERT INTO instincts (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, created_at, updated_at, cooling_started_at) VALUES ('${id}', '${name}', '${type}', '${status}', 0.5, 't', '${typeof action === "string" ? action : JSON.stringify(action)}', '[]', '{"timesSuggested":1,"timesApplied":1,"timesFailed":0,"successRate":1,"averageExecutionMs":1}', 10, ${updated}, ${more})`;
const chain = { toolSequence: ["a", "b"], parameterMappings: [], successRate: 0.75, occurrences: 4 };
const v2 = (steps: Json[]) => ({ version: 2, toolSequence: ["a", "b"], steps, parameterMappings: [], isFullyReversible: true, successRate: 1, occurrences: 2 });
const step = (stepId: string, dependsOn: string[], more: Json = {}) => ({ stepId, toolName: stepId, dependsOn, reversible: true, compensatingAction: { toolName: "undo", inputMapping: {} }, ...more });
const WEEK = 604_800_000;
// The libraries below the dashboard read the machine's own clock: far ahead of it, or long past.
const AHEAD = 4_000_000_000_000;
const PAST = 1_000_000_000_000;
const thisWeek = Math.floor(AHEAD / WEEK) * WEEK;
const longWeek = Math.floor(PAST / WEEK) * WEEK;
const metric = (id: string, session: string, type: string, status: string, at: number, instincts = 0) =>
  `INSERT INTO task_metrics (id, session_id, task_type, task_description, completion_status, paor_iterations, tool_call_count, instinct_ids, instinct_count, started_at, completed_at, duration_ms) VALUES ('${id}', '${session}', '${type}', 'd', '${status}', 3, 7, '[]', ${instincts}, ${at - 5}, ${at}, 5)`;

const stored: Step[] = [
  ...["/api/chain-resilience", "/api/learning/health", "/api/learning/health?x"].map((p) => get(p)),
  ...["", "?limit=1", "?limit=0", "?limit=-1", "?limit=-2", "?limit=1.9", "?limit=x", "?limit=501", "?limit=", "?limit=%31&limit=9"].map((q) => get(`/api/learning/decisions${q}`)),
  ...["", "?type=interactive", "?type=Interactive", "?type=", "?status=success", "?status=nope", "?session=s1", "?session=", "?session=s1&type=background&status=failure", "?since=1h", "?since=1d", "?since=7d", "?since=0h", "?since=30m", "?since=1w", "?since=x%22", "?since=", "?since=1H", "?since=-1h", "?since=1.5h", "?since=%201h", "?since=99999999999999999999d",
    "?type=nope&status=nope&since=q", "x", "/any?session=s2"].map((q) => get(`/api/agent-metrics${q}`)),
  ...["", "?session=s1", "?session=", "?session=none", "?rootId=goal_1_aaaaaaaa", "?rootId=goal_1_aaaaaaaa&session=none", "?rootId=", "?rootId=x", "x?session=s1", "/z?rootId=goal_1_bbbbbbbb"].map((q) => get(`/api/goals${q}`)),
  write("learning", "DROP TABLE instinct_weekly_counters"), get("/api/agent-metrics"), write("learning", "DROP TABLE intervention_log"), get("/api/learning/decisions"),
  write("learning", "ALTER TABLE instincts RENAME TO gone"), get("/api/agent-metrics"), get("/api/chain-resilience"), get("/api/learning/health"),
  write("metrics", "ALTER TABLE task_metrics RENAME TO gone"), get("/api/agent-metrics"), write("goals", "ALTER TABLE goal_nodes RENAME TO gone"), get("/api/goals?session=s1"), get("/api/goals?rootId=goal_1_aaaaaaaa"),
];

// ---- the daemon's own routes ----------------------------------------------------------------
const approval = (id: string, status: string, expires: number, trigger = "NULL", at = 100) =>
  `INSERT INTO approval_queue (id, tool_name, params, trigger_name, status, created_at, expires_at) VALUES ('${id}', 'tool', '{"a":1}', ${trigger}, '${status}', ${at}, ${expires})`;
const later = AHEAD;
const decide = (id: string, verb: string, who: Json[] = []) => post(`/api/daemon/approvals/${id}/${verb}`, "{}", who);
const as = (id: string, token = `t-${id}`) => [["x-strada-profile-id", id], ["x-strada-profile-token", token]];
const daemon: Step[] = [
  get("/api/daemon"), get("/api/daemon?x"), get("/api/daemonx"), get("/api/triggers"), get("/api/triggers?x"), post("/api/triggers", {}),
  decide("a1", "approve"), decide("a1", "approve"), decide("a1", "deny"), decide("a2", "deny"), decide("a3", "approve"), decide("a4", "approve"), decide("nope", "deny"), decide("a%315", "deny"), decide("a5", "Approve"), decide("", "approve"), decide("a5", "approve?x"), decide("a5/x", "approve"),
  read("daemon", "SELECT id, status, decided_by FROM approval_queue ORDER BY id"), read("daemon", "SELECT tool_name, params_summary, decision, decided_by, trigger_name FROM audit_log ORDER BY id"),
  set({ "heartbeat.isRunning": returns(false) }), post("/api/daemon/stop", ""), post("/api/daemon/start", "not json"), post("/api/daemon/start?x", ""),
  set({ "heartbeat.start": throws("cannot start") }), post("/api/daemon/start", ""),
  set({ "heartbeat.isRunning": returns(true) }), post("/api/daemon/start", ""), post("/api/daemon/stop", ""), set({ "heartbeat.stop": throws("cannot stop") }), post("/api/daemon/stop", ""),
  set({ "heartbeat.getDaemonStatus": returns({ running: false, intervalMs: 5, triggerCount: 0, budgetUsage: { usedUsd: 0.1, pct: 0, scope: "system" } }) }), get("/api/daemon"),
  set({ "heartbeat.getDaemonStatus": throws("status failed") }), get("/api/daemon"),
  ...[{ currentVersion: "1", latestVersion: "2", available: true }, { currentVersion: "1", latestVersion: null, available: false }, { currentVersion: "1", latestVersion: "2", available: true, heldBack: "it failed" }, { currentVersion: "1", latestVersion: null, available: false, error: "offline" }, { currentVersion: "1", latestVersion: "2", available: true, heldBack: "", error: "" }]
    .flatMap((r) => [{ advance: 60_000 }, set({ "updater.requestImmediateCheck": returns(r) }), post("/api/update", "x")]),
  { advance: 500 }, post("/api/update"), { advance: 59_500 }, set({ "updater.requestImmediateCheck": throws("check failed") }), post("/api/update"), post("/api/update?x"),
];
const HOOK = ["X-Webhook-Secret", "the-hook-secret"];
const hook = (body: string, more: Json[] = []) => post("/api/webhook", body, [HOOK, ...more]);
const webhook: Step[] = [
  ...ODD.map((b) => hook(b)),
  ...['{"action":"go"}', '{"action":""}', '{"action":"go","trigger":"second"}', '{"action":"go","trigger":"none\'"}', '{"action":"go","trigger":""}', '{"action":"go","trigger":0}', '{"action":"go","trigger":7}', '{"action":"go","trigger":["second"]}', '{"action":"go","trigger":[1,[2,null]]}', '{"action":"go","trigger":{}}',
    '{"action":"go","trigger":{"toString":1}}', '{"action":"go","trigger":true}', '{"action":"go","trigger":1e21}', '{"action":"go","context":{"b":1,"1":{"x":[null]}}}', '{"action":"\\ud800","trigger":"first"}', '{"action":"go","trigger":"\\ud800"}'].map((b) => hook(b)),
  { hook: "first" }, hook('{"action":"src \\ud800"}', [["X-Webhook-Source", "gi\xe9t"]]), { hook: "first" }, hook('{"action":"src"}', [["X-Webhook-Source", ""]]), { hook: "first" },
  hook('{"action":"src"}', [["X-Webhook-Source", "a"], ["X-Webhook-Source", "b"]]), { hook: "first" }, hook(`{"action":"${long(65_600)}"}`),
  post("/api/webhook?a=b", '{"action":"q"}', [HOOK]), post("/api/webhook", '{"action":"q"}', [["Authorization", "Bearer the-hook-secret"]]), post("/api/webhook", '{"action":"q"}', []), post("/api/webhook", '{"action":"q"}', [["x-webhook-secret", "a"], ["x-webhook-secret", "the-hook-secret"]]),
  { hook: "first" }, { hook: "second" },
];

const shared: Step[] = [
  decide("a1", "approve", as("p-owner")), decide("a2", "deny", as("p-owner")), decide("a5", "deny", as("p-guest")), decide("a5", "deny", as("p-owner", "wrong")), decide("a5", "approve", as("p-owner")),
  read("daemon", "SELECT id, status, decided_by FROM approval_queue ORDER BY id"),
  ...[[], as("p-owner"), as("p-guest"), as("p-guest", "bad")].flatMap((who) => ["/api/goals?session=s1", "/api/goals?session=p-owner", "/api/goals?rootId=goal_1_bbbbbbbb", "/api/goals"].map((p) => get(p, who))),
];

// ---- skills ---------------------------------------------------------------------------------
const install = (body: string) => post("/api/skills/install", body, []);
const flip = (name: string, verb: string) => post(`/api/skills/${name}/${verb}`, "");
const skills: Step[] = [
  get("/api/skills"), get("/api/skills?x"), get("/api/skillsx"), post("/api/skills", ""), set({ "skills.getEntries": returns([]) }), get("/api/skills"), get("/api/skills/registry"),
  set({ "skills.getEntries": returns([{ manifest: { name: "alpha", version: "1.0.0", description: "d" }, status: "active", tier: "managed", path: "/a" }]) }),
  ...["", "?q=ALPHA", "?q=", "?q=tag-b", "?q=nothing", "?q=second%20one", "?q=%C4%B0", "?refresh=false&q=a", "x?q=beta", "/y"].map((q) => get(`/api/skills/registry${q}`)),
  set({ "skills.getEntries": throws("entries failed") }), get("/api/skills/registry"), get("/api/skills"),
  ...ODD.map((b) => install(b)),
  ...['{"name":""}', '{"name":5}', '{"name":["a"]}', '{"name":"a/b"}', '{"name":"..","repo":"x"}', '{"name":"missing"}', '{"name":"missing","repo":""}', '{"name":"missing","repo":null}', '{"name":"missing","repo":{"toString":1}}', '{"name":"A B"}', '{"name":"\\ud800"}', '{"name":"alpha","repo":"ftp://x"}', '{"name":"alpha","repo":"--upload-pack=x"}'].map((b) => install(b)),
  { file: "skills.json" }, flip("alpha", "disable"), { file: "skills.json" }, flip("beta", "enable"), flip("al%70ha", "enable"), flip("a%2Fb", "enable"), flip("..", "disable"), flip("%", "disable"), flip("a b", "enable"), flip("", "enable"), flip("alpha", "enable?x"), flip("__proto__", "enable"), flip(long(300), "enable"),
  { file: "skills.json" }, get("/api/skills/alpha/enable"),
];
const registry = { version: 1, skills: {
  alpha: { repo: "https://git.example/alpha", description: "First Alpha", tags: ["tag-a"], version: "1.0.0" }, "10": { repo: "r", description: "second one", tags: ["Tag-B", "x"], version: "2", author: "me", extra: { z: 1 }, name: "own", installed: "own" },
  beta: { description: "ALPHA friend", tags: [], repo: "b", version: "3" } } };

const longAgo = 2_000_000_000_000;
export const servers = [
  { name: "control", setup: { services: [...cli, "digest", "notifications", "control", "tiers", "engine", "readiness"], breakers: [["nightly", 3]],
    databases: { daemon: [1, 2, 3].map((i) => `INSERT INTO audit_log (tool_name, params_summary, decision, decided_by, trigger_name, timestamp) VALUES ('t${i}', ${i === 1 ? "NULL" : "'p'"}, 'approved', ${i === 2 ? "NULL" : "'me'"}, ${i === 3 ? "NULL" : "'n'"}, ${i})`) },
    table: { "heartbeat.fireNow": returns({ status: "submitted", taskId: "task_1" }), "digest.sendDigest": returns({ markdown: "x", delivered: true }), "digest.previewDigest": returns("**p** \ud800"),
      "notifications.notify": returns({ deliveredTo: ["dashboard", "chat"] }), "notifications.getHistory": returns([{ id: 1, urgency: "low", title: "T", message: "M \ud800", deliveredTo: ["a"], createdAt: 5 }]),
      "control.stopAgent": returns(), "control.startAgent": returns(), "control.setBudgetCap": returns(), "engine.undo": returns(), "engine.preview": returns({ clusters: [], estimatedCostPerCluster: 0.01, totalEstimatedCost: 0 }),
      "engine.runCycle": returns({ status: "completed", processed: 1, remaining: 0, clustersFound: 1, costUsd: 0.5 }), "readiness.checkReadiness": returns(ready) } }, steps: control },
  { name: "bare control", setup: { services: [...cli, "readiness"], databases: { daemon: [] }, table: { "heartbeat.fireNow": returns({ status: "not_found" }), "readiness.checkReadiness": returns(ready) } }, steps: [
    post("/api/daemon/trigger", { name: "x" }), get("/api/daemon/audit"), get("/api/daemon/notifications?level=x"), get("/api/daemon/digest/preview"), get("/api/consolidation/preview"),
    ...["daemon/digest/send", "daemon/notify", `agents/${AGENT}/stop`, `agents/${AGENT}/start`, `agents/${AGENT}/budget`, "delegations/tier", "consolidation/run", "consolidation/undo", "daemon/circuit/reset"].map((p) => post(`/api/${p}`, "not json", [])),
  ] },
  { name: "providers", setup: { services: ["providers", "embedding", "router", "tools"], table: {
    "providers.listAvailable": returns(providerList), "providers.listAvailableWithModels": returns([{ name: "one", configured: true, models: ["a"] }, { name: "two", configured: true, models: [], stale: "own" }]),
    "providers.listExecutionCandidates": returns([{ name: "one" }]), "providers.getModelCatalogFreshness": returns({ stale: false }), "providers.getActiveInfo": returns({ provider: "one", model: "m-9" }), "providers.setPreference": returns(),
    "providers.refreshCatalog": returns({ modelsUpdated: 3, source: "s", errors: [] }), "embedding.getStatus": returns({ state: "active", verified: true, n: 1.5 }), "router.getRecentDecisions": returns([decision()]),
    "router.getRecentExecutionTraces": returns([{ a: 1 }]), "router.getRecentPhaseOutcomes": returns([{ b: 2 }]), "router.getPhaseScoreboard": returns([{ c: 3 }]), "router.getPreset": returns("balanced"), "router.setPreset": returns(),
    "router.getDynamicModelRankings": returns([{ provider: "one", key: "k", score: 0.5 }]), "router.getDynamicProfileSnapshots": returns([{ key: "k" }]), "tools.getStradaMcpRuntimeStatus": returns(mcpStatus), "tools.tryStradaMcpReconnect": returns(true) } }, steps: providers },
  { name: "people", setup: { services: ["souls", "users"], config: { autonomousDefaultEnabled: true, autonomousDefaultHours: 2.9 }, table: {
    "souls.getContent": returns("the soul"), "souls.getActiveProfile": returns("casual"), "souls.getProfiles": returns(["default", "casual", "mine"]), "souls.getChannelOverrides": returns({ web: "casual", "7": "x" }), "souls.saveProfile": returns(true), "souls.deleteProfile": returns(true),
    "users.getProfile": returns({ preferences: {}, activePersona: "formal" }), "users.setActivePersona": returns(), "users.setAutonomousMode": returns(), "users.isAutonomousMode": returns({ enabled: false }) } }, steps: people },
  { name: "settings", setup: { services: ["budget"], databases: { daemon: [] }, limits: { messagesPerMinute: 1, dailyBudgetUsd: 2.5 } }, steps: settings },
  { name: "stored limits", setup: { databases: { daemon: ["INSERT INTO settings_overrides (key, scope, value, updated_at) VALUES ('rate_limit_messages_per_minute', 'global', '12', 1), ('rate_limit_messages_per_hour', 'global', 'x', 1), ('rate_limit_tokens_per_day', 'global', ' 5 ', 1), ('rate_limit_daily_budget_usd', 'global', '-1', 1), ('rate_limit_monthly_budget_usd', 'global', '', 1)"] } }, steps: [
    get("/api/settings/rate-limits"), post("/api/settings/rate-limits", { messagesPerHour: 9 }), get("/api/settings/rate-limits"), read("daemon", "SELECT key, scope, value FROM settings_overrides ORDER BY key, scope"),
    write("daemon", "CREATE TRIGGER no BEFORE UPDATE ON settings_overrides BEGIN SELECT RAISE(ABORT, 'read only here'); END"), post("/api/settings/rate-limits", { tokensPerDay: 1 }), post("/api/settings/rate-limits", { monthlyBudgetUsd: 1, messagesPerMinute: 2 }), get("/api/settings/rate-limits"),
    write("daemon", "DROP TABLE settings_overrides"), get("/api/settings/rate-limits"), get("/api/settings/voice"), post("/api/settings/rate-limits", { messagesPerHour: 9 }), post("/api/settings/voice", { enabled: true })] },
  { name: "system", setup: { services: ["agents", "usages", "delegationLog", "consolidation", "deployment", "tools", "sessions", "tasks", "memory", "channel"], channelName: "web\"x", memoryStats: { totalEntries: 4, hasAnalysisCache: true },
    toolCalls: [["read", 5, true], ["read", 7.5, false, "boom"], ["10", 1, false], ["write", 0, false, "password=hunter2hunter2 at step"], ["é", 2, false, ""]], retentionDays: 3, resilience: { rollbackEnabled: true, parallelEnabled: false, maxParallelBranches: 2, compensationTimeoutMs: 1.5 },
    config: { z: 1, port: 3000, "2": "two", nested: { deep: null }, list: ["a", 1], webSecret: "abcdefghijkl", empty: "", unicodeToken: "ab\u{1F600}cd\u{1F600}ef" }, table: {
      "agents.getAllAgents": returns([{ id: "a1", status: "active", budgetUsed: "own", z: 1 }, { id: "a2" }]), "agents.getActiveCount": returns(1), "usages.getAllAgentUsages": returns([["a1", 0.25]]), "usages.getGlobalUsage": returns({ usedUsd: 0.25, pct: 2.5, limitUsd: 10 }),
      "delegations.getActiveDelegations": returns([{ subAgentId: "s", type: "t", startedAt: 1_000_000_000_000 }, { subAgentId: "s2", type: "t", startedAt: longAgo, elapsedMs: "own" }]), "delegationLog.getHistory": returns([{ id: 1 }]), "delegationLog.getStats": returns([{ type: "t", count: 1 }]),
      "consolidation.getStats": returns({ perTier: { working: { clustered: 1, pending: 0, total: 1 } }, lifetimeSavings: 2, totalRuns: 1, totalCostUsd: 0.1 }), "deployment.getStats": returns({ totalDeployments: 1 }), "deployment.getHistory": returns([{ id: "d" }]),
      "tools.getAllTools": returns([{ name: "read", parameters: { b: 1, a: 2 } }]), "sessions.getSessions": returns([["c1", 50, 3], ["c2", 70, 0]]), "tasks.countActiveForegroundTasks": returns(3), "tasks.listAllActiveTasks": returns([task("t1", "c1", "web", "executing", 40, 60), task("t2", "c1", "web", "planning", 45, 55),
        task("t3", "c3", "", "pending", 1, 70), task("t4", "c4", "daemon", "executing", 1, 99), task("t5", "c2", "cli", "blocked", 80, 10), task("t6", "c5", "telegram", "executing", 2, 90)]),
      "memory.getHealth": returns({ healthy: true, issues: [], storageUsagePercent: 10, indexHealth: "healthy" }), "memory.getDecayStats": returns({ enabled: true, tiers: { working: { entries: 1, avgScore: 0.5, atFloor: 0, lambda: 0.1 } }, exemptDomains: ["i"], totalExempt: 1 }), "channel.isHealthy": returns(true) } }, steps: system },
  { name: "stored", setup: { databases: {
    learning: [instinct("i1", "one", "tool_chain", "active", chain), instinct("i2", "two", "tool_chain", "permanent", v2([step("a", []), step("b", [])]), "NULL", 30), instinct("i3", "three", "tool_chain", "active", v2([step("a", []), step("b", ["a"])]), "5"), instinct("i4", "four", "tool_chain", "proposed", chain),
      instinct("i5", "five", "tool_chain", "active", "not json"), instinct("i6", "six", "tool_chain", "active", { ...chain, toolSequence: ["a"] }), instinct("i7", "seven", "error_fix", "deprecated", "fix"), instinct("i8", "eight", "tool_chain", "active", { ...chain, occurrences: 1.5 }), instinct("i9", "nine", "tool_chain", "active", "null"),
      `INSERT INTO instinct_weekly_counters (week_start, event_type, count) VALUES (${thisWeek}, 'promoted', 2), (${thisWeek}, 'cooling_recovered', 1), (${thisWeek - WEEK}, 'deprecated', 3), (${longWeek}, 'promoted', 9)`,
      "INSERT INTO intervention_log (id, instinct_id, tool_name, tier, action_taken, user_id, created_at) VALUES ('l1', 'i1', 'read', 'warn', 'none', NULL, 1), ('l2', 'i2', 'write', 'enforce', 'blocked', 'u', 2), ('l3', 'i1', 'read', 'warn', 'none', 'u', 3)",
      "INSERT INTO feedback (id, type, content, created_at) VALUES ('f1', 'thumbs_up', NULL, 1), ('f2', 'teaching', 'do \"x\"', 2)"],
    metrics: [metric("m1", "s1", "interactive", "success", AHEAD, 2), metric("m2", "s1", "background", "failure", PAST), metric("m3", "s2", "subtask", "partial", PAST + 1, 1)],
    goals: ["INSERT INTO goal_trees VALUES ('goal_1_aaaaaaaa', 's1', 'build \"it\"', 'executing', 1, 2, NULL), ('goal_1_bbbbbbbb', 'p-owner', 'other', 'pending', 3, 4, 'plan'), ('goal_1_cccccccc', 's1', 'done', 'completed', 5, 6, NULL)",
      "INSERT INTO goal_nodes (id, root_id, parent_id, task, depends_on, depth, status, result, error, created_at, updated_at, started_at, completed_at, retry_count) VALUES ('goal_1_aaaaaaaa', 'goal_1_aaaaaaaa', NULL, 'root', '[]', 0, 'executing', NULL, NULL, 1, 1, NULL, NULL, 0), ('n1', 'goal_1_aaaaaaaa', 'goal_1_aaaaaaaa', 'first', '[]', 1, 'completed', 'ok', NULL, 1, 1, 2, 3, 1), ('n2', 'goal_1_aaaaaaaa', 'goal_1_aaaaaaaa', 'second', '[\"n1\"]', 1, 'failed', '', 'bad', 1, 1, 0, NULL, 2), ('n3', 'goal_1_aaaaaaaa', 'goal_1_aaaaaaaa', 'third', '[\"n1\",\"n2\"]', 1, 'skipped', NULL, NULL, 1, 1, NULL, NULL, 0), ('goal_1_bbbbbbbb', 'goal_1_bbbbbbbb', NULL, 'r', '[]', 0, 'pending', NULL, NULL, 1, 1, NULL, NULL, 0)"],
  } }, steps: stored },
  { name: "daemon", setup: { services: ["heartbeat", "looping", "queue", "updater"], breakers: [["nightly", 2], ["hourly", 0]], manifest: "## can \"do\"", notices: ["a", "", "a", "b"], historyDepth: 2,
    triggers: [["nightly", "cron", "active", longAgo], ["hourly", "file-watch", "paused", null], ["7", "webhook", "disabled", 0]],
    databases: { daemon: [approval("a1", "pending", later, "'nightly'", 1), approval("a2", "pending", later, "NULL", 2), approval("a3", "approved", later), approval("a4", "pending", 5), approval("a5", "pending", later),
      "INSERT INTO trigger_fire_history (trigger_name, result, duration_ms, timestamp) VALUES ('nightly', 'success', 5, 1), ('nightly', 'failure', NULL, 2), ('nightly', 'deduplicated', 0, 3), ('7', 'success', 1.5, 4)"] },
    table: { "heartbeat.isRunning": returns(true), "heartbeat.start": returns(), "heartbeat.stop": returns(), "heartbeat.getDaemonStatus": returns({ running: true, intervalMs: 60_000, triggerCount: 3, budgetUsage: { usedUsd: 0.5, limitUsd: 10, pct: 5, scope: "system" } }) } }, steps: daemon },
  { name: "webhook", setup: { services: [], webhooks: ["first", "second"] }, steps: webhook },
  { name: "no hooks", setup: { services: [], webhooks: [] }, steps: [hook("{}"), hook('{"action":"go"}'), hook('{"action":"go","trigger":"x"}')] },
  { name: "shared", setup: { identity: "shared", services: ["queue"], databases: { goals: [
    "INSERT INTO goal_trees VALUES ('goal_1_bbbbbbbb', 'p-owner', 'other', 'pending', 3, 4, NULL), ('goal_1_dddddddd', 's1', 'free', 'pending', 3, 4, NULL)",
    "INSERT INTO goal_nodes (id, root_id, parent_id, task, depends_on, depth, status, created_at, updated_at) VALUES ('goal_1_bbbbbbbb', 'goal_1_bbbbbbbb', NULL, 'r', '[]', 0, 'pending', 1, 1), ('goal_1_dddddddd', 'goal_1_dddddddd', NULL, 'r', '[]', 0, 'pending', 1, 1)"],
    daemon: [approval("a1", "pending", later), approval("a2", "pending", later), approval("a5", "pending", later)] } }, steps: shared },
  { name: "skills", setup: { services: ["skills"], home: { "skill-registry.json": JSON.stringify(registry), "skills.json": '{"note":1,"entries":{"alpha":{"enabled":true,"env":{"A":"b"}},"bad":3,"odd":{"x":1}},"unreadable":"x"}' }, table: { "skills.getEntries": returns([
    { manifest: { name: "alpha", version: "1.0.0", description: "d", author: "me", homepage: "https://a.example", triggers: ["x"] }, status: "gated", tier: "bundled", path: "/a", gateReason: "needs x", body: "text" }, { manifest: { name: "b", version: "0", description: "" }, status: "disabled", tier: "workspace", path: "/b" }]) } }, steps: skills },
  { name: "broken skills file", setup: { services: [], home: { "skills.json": "[1" } }, steps: [flip("alpha", "enable")] },
];

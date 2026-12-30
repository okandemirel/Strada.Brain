// Records the original's answers: a route probe over invented stores (method, path, caller, status,
// headers, body), the frames the monitor bridge forwards for a scripted goal run, and canvas rows.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-web/W10-WEB2/record.ts \
//     rust/fixtures/sb-web/W10-WEB2/cases.json
//
// The handlers are called directly with a readable stream for the request, so nothing listens.
import { mkdirSync, mkdtempSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import Database from "better-sqlite3";

const src = "../../../../src";
const { createLogger } = await import(`${src}/utils/logger.js`);
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-web2-")));
createLogger("error", join(root, "record.log"));
const { setInstanceIdentityStore } = await import(`${src}/channels/web/instance-authorization.js`);
const { handleVaultRoutes } = await import(`${src}/dashboard/server-vault-routes.js`);
const { handleMonitorRoute, MonitorActivityLog } = await import(`${src}/dashboard/monitor-routes.js`);
const { handleCanvasRoute } = await import(`${src}/dashboard/canvas-routes.js`);
const { CanvasStorage } = await import(`${src}/dashboard/canvas-storage.js`);
const { handleProjectHistoryRoutes } = await import(`${src}/dashboard/project-history-routes.js`);
const { handleWorkspaceRoute } = await import(`${src}/dashboard/workspace-routes.js`);
const { createMonitorBridge } = await import(`${src}/dashboard/monitor-bridge.js`);
const { createMonitorLifecycle } = await import(`${src}/dashboard/monitor-lifecycle.js`);
const { createWorkspaceBus } = await import(`${src}/dashboard/workspace-bus.js`);
const { GoalStorage } = await import(`${src}/goals/goal-storage.js`);
const { DaemonStorage } = await import(`${src}/daemon/daemon-storage.js`);
const { getProjectHistoryStore } = await import(`${src}/history/project-history.js`);
const { VaultRegistry } = await import(`${src}/vault/vault-registry.js`);
const { VaultQueryError } = await import(`${src}/vault/fts-query.js`);
const { WebhookRateLimiter } = await import(`${src}/daemon/triggers/webhook-trigger.js`);

// ---- the invented project -------------------------------------------------------------------
const project = join(root, "proj");
mkdirSync(join(project, "sub"), { recursive: true });
mkdirSync(join(project, "node_modules"), { recursive: true });
writeFileSync(join(project, "a.ts"), "const x = 1;\n");
writeFileSync(join(project, "Zeta.txt"), "z\n");
writeFileSync(join(project, "alpha.txt"), "aé\u{1F600}\n");
writeFileSync(join(project, "sub", "b.md"), "# b\n");
writeFileSync(join(project, ".env"), "SECRET=1\n");
writeFileSync(join(project, "node_modules", "x.js"), "1\n");
writeFileSync(join(project, "big.bin"), Buffer.alloc(1_048_577, 97));
mkdirSync(join(root, "outside"));
writeFileSync(join(root, "outside", "o.txt"), "o\n");
symlinkSync(join(root, "outside"), join(project, "out"));
symlinkSync(join(project, ".env"), join(project, "innocent.txt"));

// ---- identities -----------------------------------------------------------------------------
const tokens: Record<string, string> = { "p-owner": "t-owner", "p-guest": "t-guest" };
const identities = {
  verify: (id: string, token: string) => tokens[id] === token,
  ownerProfileId: () => "p-owner",
  has: (id: string) => id in tokens,
  count: () => 2,
};
const broken = () => { throw new Error("identity database is locked"); };
const brokenIdentities = { verify: broken, ownerProfileId: broken, has: broken, count: broken };

// ---- stores ---------------------------------------------------------------------------------
const node = (id: string, parent: string | null, task: string, status: string, depends: string[], depth: number) => ({
  id, parentId: parent, task, status, dependsOn: depends, depth, createdAt: 1000 + depth, updatedAt: 2000,
});
const tree = (rootId: string, session: string, task: string, created: number) => ({
  rootId, sessionId: session, taskDescription: task, createdAt: created,
  nodes: new Map([
    [rootId, node(rootId, null, task, "executing", [], 0)],
    [`${rootId}-a`, { ...node(`${rootId}-a`, rootId, "first step", "completed", [], 1), startedAt: 1100, completedAt: 1900, result: "done" }],
    [`${rootId}-b`, { ...node(`${rootId}-b`, rootId, "second step", "failed", [`${rootId}-a`], 1), error: "boom" }],
  ]),
});
const goals = new GoalStorage(join(root, "goals.db"));
goals.initialize();
goals.upsertTree(tree("goal_1_own", "p-owner", "owner work", 5000) as never, "executing");
goals.upsertTree(tree("goal_2_guest", "p-guest", "guest work \u{1F600}", 6000) as never, "executing");

const tasks = [
  { id: "task-owner", chatId: "chat-owner", channelType: "web", userId: "p-owner", title: "the owner's run", status: "executing", createdAt: 1000, updatedAt: 2000 },
  { id: "task-guest", chatId: "chat-guest", channelType: "web", userId: "p-guest", title: "x".repeat(120), status: "paused", createdAt: 1500, updatedAt: 2500, result: "r", error: "e", completedAt: 2600 },
  { id: "task-daemon", chatId: "daemon", channelType: "daemon", title: "nightly", status: "pending", createdAt: 500, updatedAt: 600 },
];
const taskManager = { listAllActiveTasks: () => tasks, listRecoverableTasks: () => [] };

const activity = new MonitorActivityLog();
activity.push({ taskId: "task-owner", action: "task_started", detail: "start", timestamp: 1000, conversationId: "p-owner" } as never);
activity.push({ taskId: "task-guest", action: "review_result", detail: "looks good", timestamp: 1100, conversationId: "p-guest" } as never);
activity.push({ action: "tick", detail: "instance", timestamp: 1200 } as never);

const canvas = new CanvasStorage(new Database(join(root, "canvas.db")));
canvas.save({ id: "sess-bad", sessionId: "sess-bad", userId: "p-owner", shapes: "not json", connections: "[]", createdAt: 1, updatedAt: 1 } as never);

const daemon = new DaemonStorage(join(root, "daemon.db"));
daemon.initialize();
const history = getProjectHistoryStore(daemon);
history.record({ id: "hist_decision_000000aaaa_0000aaaa", kind: "decision", projectId: "proj-1", summary: "owner decision", recordedAt: 1000, owner: { scope: "user", profileId: "p-owner" } } as never);
history.record({ id: "hist_delivery_000000bbbb_0000bbbb", kind: "delivery", projectId: "proj-2", summary: "shared delivery \u{1F600}", recordedAt: 2000, owner: { scope: "shared" }, version: { commitSha: "abcdef1" }, payload: { n: 1 } } as never);
history.record({ id: "hist_milestone_000000cccc_0000cccc", kind: "milestone", projectId: "proj-1", summary: "guest milestone", recordedAt: 3000, owner: { scope: "user", profileId: "p-guest" } } as never);

const symbol = { symbolId: "ts::a.ts::f", path: "a.ts", kind: "function", name: "f", display: "f()", startLine: 1, endLine: 1, doc: null };
const edge = { fromSymbol: "ts::a.ts::g", toSymbol: "ts::a.ts::f", kind: "calls", atLine: 3, resolved: "exact" };
function fakeVault(id: string, kind: string, extra: Record<string, unknown> = {}) {
  return {
    id, kind, rootPath: `/invented/${id.replace(":", "-")}`,
    init: async () => {}, dispose: async () => {},
    sync: async () => ({ changed: 2, failed: 0, durationMs: 7, canvas: { ok: false, error: "/secret/path" } }),
    query: async (q: { text: string; topK: number; langFilter?: string[]; pathGlob?: string; budgetTokens?: number; focusFiles?: string[] }) => ({
      hits: [{ chunk: { chunkId: "c1", path: "a.ts", startLine: 1, endLine: 2, content: JSON.stringify(q), tokenCount: 3 }, scores: { fts: 0.5, hnsw: null, rrf: 0.25 } }],
      budgetUsed: 3, truncated: false,
    }),
    stats: async () => ({ fileCount: 1, symbolCount: 2, chunkCount: 3, lastIndexedAt: null, dbBytes: 4096 }),
    listFiles: () => [{ path: "a.ts", blobHash: "h", mtimeMs: 1, size: 2, lang: "typescript", kind: "source", indexedAt: 3 }],
    readFile: async (p: string) => { if (p === "missing") throw new Error("no"); return "const x = 1; // \u{1F600}\n"; },
    onUpdate: () => () => {},
    ...extra,
  };
}
const registry = new VaultRegistry();
registry.register(fakeVault("generic:11111111", "framework") as never, "Named vault");
registry.register(fakeVault("self:self", "self", {
  findCallers: async () => [edge],
  findSymbolsByName: async () => [symbol],
  listBacklinks: async () => ({ wikilinks: [{ fromNote: "n.md", target: "a.ts", resolved: true, originalTarget: null }], callers: [edge] }),
  readCanvas: async () => ({ nodes: [{ id: "n" }], edges: [] }),
  regenerateCanvas: async () => {},
}) as never);

// Vaults whose calls fail.
const down = async () => { throw new Error("vault is down"); };
registry.register(fakeVault("generic:22222222", "framework", {
  sync: down, query: down, stats: down, readFile: down, findCallers: down, findSymbolsByName: down,
  listBacklinks: down, readCanvas: down, regenerateCanvas: down,
}) as never);
registry.register(fakeVault("generic:33333333", "framework", {
  query: async () => { throw new VaultQueryError("the query is not usable"); },
  findSymbolsByName: async () => [],
}) as never);

// Stores whose tables are gone.
const dropTables = (file: string) => {
  const db = new Database(file);
  db.pragma("foreign_keys = OFF");
  for (const { name } of db.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").all() as { name: string }[]) {
    db.exec(`DROP TABLE IF EXISTS "${name}"`);
  }
  db.close();
};
const goalsDown = new GoalStorage(join(root, "goals-down.db"));
goalsDown.initialize();
const canvasDown = new CanvasStorage(new Database(join(root, "canvas-down.db")));
const daemonDown = new DaemonStorage(join(root, "daemon-down.db"));
daemonDown.initialize();
getProjectHistoryStore(daemonDown).list({ limit: 1 } as never);
for (const name of ["goals-down.db", "canvas-down.db", "daemon-down.db"]) dropTables(join(root, name));

const limited = new WebhookRateLimiter(0, 60_000);
const provider = {
  name: "mock",
  capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
  chat: async () => ({ text: "a summary", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 100, outputTokens: 50, totalTokens: 150 } }),
};

// ---- one request ----------------------------------------------------------------------------
type Row = { name: string; method: string; url: string; who?: string; body?: string; without?: string; silent?: boolean };
const headersOf: Record<string, Record<string, string>> = {
  owner: { "x-strada-profile-id": "p-owner", "x-strada-profile-token": "t-owner" },
  guest: { "x-strada-profile-id": "p-guest", "x-strada-profile-token": "t-guest" },
  forged: { "x-strada-profile-id": "p-owner", "x-strada-profile-token": "wrong" },
  none: {},
};

async function send(row: Row) {
  setInstanceIdentityStore((row.without === "identity" ? brokenIdentities : identities) as never);
  const req = Readable.from(row.body === undefined ? [] : [Buffer.from(row.body)], { objectMode: false }) as never as Record<string, unknown>;
  Object.assign(req, { headers: headersOf[row.who ?? "none"], url: row.url, method: row.method, socket: { remoteAddress: "127.0.0.1" } });
  const answer: { status?: number; headers?: unknown; body?: string; destroyed?: boolean; handled?: boolean; events?: unknown[] } = {};
  // `req.destroy()` before the body ended takes the socket: whatever is written after it is lost.
  const stream = req as never as Readable;
  const destroy = stream.destroy;
  stream.destroy = function (this: Readable, error?: Error) {
    if (!this.readableEnded) answer.destroyed = true;
    return destroy.call(this, error) as never;
  };
  let finished: () => void = () => {};
  const done = new Promise<void>((resolve) => (finished = resolve));
  const res = {
    headersSent: false,
    writeHead(status: number, headers: unknown) { answer.status = status; answer.headers = headers; this.headersSent = true; },
    end(body?: string) { if (!answer.destroyed) answer.body = body ?? ""; finished(); },
    destroy() { answer.destroyed = true; answer.status = undefined; finished(); },
  };
  const bus = createWorkspaceBus();
  const events: unknown[] = [];
  if (row.without !== "consumer") bus.on("monitor:gate_response", ((e: unknown) => events.push(e)) as never);
  const ctx = {
    vaultRegistry: row.without === "registry" ? undefined : registry,
    vaultFactory: row.without === "factory" ? undefined : { create: async ({ id }: { id: string }) => { if (row.without === "maker") throw new Error("no maker"); return fakeVault(id, "framework"); } },
    daemonStorage: row.without === "daemon" ? undefined : row.without === "stores" ? daemonDown : daemon,
    llmProvider: row.who === "llm" ? provider : undefined,
    vaultSearchRateLimiter: row.without === "limit" ? limited : undefined,
  };
  const u = row.url;
  const r = req as never, w = res as never;
  const handled =
    handleVaultRoutes(u, row.method, r, w, ctx as never) ||
    handleMonitorRoute(u, row.method, r, w, row.without === "goals" ? undefined : row.without === "stores" ? goalsDown : goals, row.without === "tasks" ? undefined : taskManager as never, row.without === "bus" ? undefined : bus, activity) ||
    handleCanvasRoute(u, row.method, r, w, row.without === "canvas" ? undefined : row.without === "stores" ? canvasDown : canvas) ||
    handleProjectHistoryRoutes(u, row.method, r, w, ctx as never) ||
    handleWorkspaceRoute(u, row.method, r, w, row.without === "root" ? undefined : project);
  answer.handled = handled;
  if (handled && row.silent) {
    // A silent row ends with no answer: wait until the body is read and what follows it has run.
    if (!(req as unknown as Readable).readableEnded) await new Promise((resolve) => (req as unknown as Readable).once("end", resolve));
    for (let turn = 0; turn < 5; turn++) await new Promise((resolve) => setImmediate(resolve));
  } else if (handled) {
    let timer: NodeJS.Timeout | undefined;
    await Promise.race([done, new Promise((_, no) => (timer = setTimeout(() => no(new Error(`no answer: ${row.name}`)), 60_000)))]);
    clearTimeout(timer);
  }
  if (events.length) answer.events = events;
  return answer;
}

// ---- the probe table ------------------------------------------------------------------------
const rows: Row[] = [];
const add = (method: string, url: string, extra: Partial<Row> = {}) =>
  rows.push({ name: `${rows.length} ${method} ${url} ${extra.who ?? "none"}${extra.without ? ` without ${extra.without}` : ""}`, method, url, ...extra });
const everyone = ["owner", "guest", "none"];

add("GET", "/api/other");
for (const who of everyone) {
  add("GET", "/api/monitor/dag", { who });
  add("GET", "/api/monitor/tasks", { who });
  add("GET", "/api/monitor/tasks?rootId=goal_1_own", { who });
  add("GET", "/api/monitor/tasks?rootId=goal_2_guest", { who });
  add("GET", "/api/monitor/tasks?rootId=goal_9_none", { who });
  add("GET", "/api/monitor/task/goal_1_own-a", { who });
  add("GET", "/api/monitor/task/task-owner", { who });
  add("GET", "/api/monitor/task/task-guest", { who });
  add("GET", "/api/monitor/activity", { who });
  add("POST", "/api/monitor/export", { who });
  add("POST", "/api/monitor/task/task-owner/approve", { who, body: '{"rootId":"r"}' });
  add("POST", "/api/monitor/task/task-guest/skip", { who, body: "{}" });
}
add("GET", "/api/monitor/dag", { who: "owner", without: "goals" });
add("GET", "/api/monitor/dag", { who: "owner", without: "identity" });
add("GET", "/api/monitor/tasks?rootId=goal_1_own", { who: "owner", without: "identity" });
add("GET", "/api/monitor/tasks", { who: "owner", without: "goals" });
add("GET", "/api/monitor/dag?x=1", { who: "forged" });
add("GET", "/api/monitor/activity?limit=1", { who: "owner" });
add("GET", "/api/monitor/activity?limit=abc", { who: "owner" });
add("GET", "/api/monitor/task/%zz", { who: "owner" });
add("GET", `/api/monitor/task/${"a".repeat(129)}`, { who: "owner" });
add("GET", "/api/monitor/task/nothing", { who: "owner" });
add("POST", "/api/monitor/task/%zz/approve", { who: "owner" });
add("POST", "/api/monitor/task/%zz/skip", { who: "owner" });
add("POST", "/api/monitor/task/task-owner/approve", { who: "owner", without: "bus" });
add("POST", "/api/monitor/task/task-owner/approve", { who: "owner", without: "consumer", body: "{}" });
add("POST", "/api/monitor/task/task-owner/skip", { who: "owner", without: "consumer", body: "{}" });
add("POST", "/api/monitor/task/task-owner/approve", { who: "owner", body: "{bad" });
add("POST", "/api/monitor/task/task-owner/approve", { who: "owner", body: "" });
add("POST", "/api/monitor/task/task-owner/skip", { who: "owner", body: "null", silent: true });
add("POST", "/api/monitor/task/task-owner/skip", { who: "owner", without: "identity", body: "{}" });
add("DELETE", "/api/monitor/dag", { who: "owner" });
add("GET", "/api/monitor/nothing", { who: "owner" });

add("GET", "/api/canvas/sess-1", { who: "owner", without: "canvas" });
add("GET", "/api/canvas/p-owner", { who: "owner" });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: JSON.stringify({ shapes: [{ id: "s1", type: "box", extra: "\u{1F600}" }, { id: 2 }, null, "x"], connections: [{ id: "c", from: "s1", to: "s1" }, { id: "d" }], viewport: { x: 1 }, projectFingerprint: "fp1", createdAt: 10 }) });
add("GET", "/api/canvas/p-owner", { who: "owner" });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: '{"version":0,"shapes":[]}' });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: '{"version":7,"shapes":[]}' });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: '{"version":1,"shapes":"[{\\"id\\":\\"a\\",\\"type\\":\\"t\\"}]","viewport":"{\\"y\\":2}","projectFingerprint":"fp1"}' });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: '{"version":-1}' });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: '{"version":"2"}' });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: "{bad" });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: "" });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: "0", silent: true });
add("PUT", "/api/canvas/p-owner", { who: "owner", body: "x".repeat(1_048_577) });
add("PUT", "/api/canvas/p-owner", { who: "guest", body: '{"shapes":[]}' });
add("GET", "/api/canvas/p-owner", { who: "guest" });
add("GET", "/api/canvas/p-owner", { who: "none" });
add("GET", "/api/canvas/p-owner", { who: "owner", without: "identity" });
add("PUT", "/api/canvas/p-guest", { who: "guest", body: '{"shapes":[],"projectFingerprint":"fp1"}' });
add("GET", "/api/canvas/project/fp1", { who: "owner" });
add("GET", "/api/canvas/project/fp1?x=1", { who: "guest" });
add("GET", "/api/canvas/project/fp1", { who: "none" });
add("GET", "/api/canvas/project/fp1", { who: "owner", without: "identity" });
add("GET", "/api/canvas/project/%zz", { who: "owner" });
add("GET", "/api/canvas/project/..", { who: "owner" });
for (const bad of ["%zz", "a%2Fb", "..", "a".repeat(129)]) add("GET", `/api/canvas/${bad}`, { who: "owner" });
add("POST", "/api/canvas/p-owner/export", { who: "owner" });
add("POST", "/api/canvas/p-owner/export", { who: "guest" });
add("POST", "/api/canvas/sess-bad/export", { who: "owner" });
add("POST", "/api/canvas/nothing/export", { who: "owner" });
add("POST", "/api/canvas/%zz/export", { who: "owner" });
add("DELETE", "/api/canvas/p-guest", { who: "guest" });
add("DELETE", "/api/canvas/p-guest", { who: "guest" });
add("DELETE", "/api/canvas/p-owner", { who: "guest" });
add("DELETE", "/api/canvas/%zz", { who: "owner" });
add("DELETE", "/api/canvas/p-owner?x=1", { who: "owner" });
add("GET", "/api/canvas", { who: "owner" });
add("POST", "/api/canvas/p-owner", { who: "owner" });

const H = "/api/workspace/history";
for (const who of [...everyone, "forged"]) {
  add("GET", H, { who });
  add("GET", `${H}/hist_decision_000000aaaa_0000aaaa`, { who });
}
add("POST", H, { who: "owner" });
add("GET", `${H}/a/b`, { who: "owner" });
add("GET", `${H}/%zz`, { who: "owner" });
add("GET", `${H}/nope`, { who: "owner" });
add("GET", `${H}/hist_decision_000000zzzz_00000000`, { who: "owner" });
add("GET", `${H}?viewer=p-owner`, { who: "guest" });
add("GET", `${H}?profileId=p-owner`, { who: "none" });
add("GET", `${H}?userId=%20p-guest%20`, { who: "guest" });
add("GET", `${H}?viewer=`, { who: "owner" });
add("GET", `${H}?kind=decision,delivery&kind=decision`, { who: "owner" });
add("GET", `${H}?kind=nope`, { who: "owner" });
add("GET", `${H}?project=proj-1&limit=1`, { who: "owner" });
add("GET", `${H}?projectId=proj-2&limit=-3`, { who: "owner" });
add("GET", `${H}?limit=9999`, { who: "owner" });
add("GET", H, { who: "owner", without: "identity" });
add("GET", H, { who: "owner", without: "daemon" });

const W = "/api/workspace";
add("GET", `${W}/files`, { without: "root" });
add("GET", `${W}/files`);
add("GET", `${W}/file`);
add("GET", `${W}/files?path=`);
for (const path of [".", "sub", "a.ts", "nothing", "..", "../x", "/etc", "node_modules", "NODE_MODULES", ".git/hooks", "a%00b", "out", "1/2/3/4/5/6/7/8/9/10/11"]) add("GET", `${W}/files?path=${path}`);
for (const path of ["a.ts", "alpha.txt", "sub/b.md", "sub", "nothing", "big.bin", ".env", ".env.", ".env:stream", "innocent.txt", "out/o.txt", "%zz"]) add("GET", `${W}/file?path=${path}`);
add("POST", `${W}/files`);
add("GET", `${W}x`);

const V = "/api/vaults";
add("GET", V, { without: "registry" });
add("GET", V);
add("POST", V, { without: "factory", body: "{}" });
for (const body of ["", "{bad", "[1]", '{"name":"!"}', '{"name":"n"}', '{"name":"n","rootPath":"rel"}', `{"name":"n","rootPath":"/a\\u0000"}`, '{"name":"n","rootPath":"/x","kind":"other"}', '{"name":"n","rootPath":"/nothing/at/all"}', "x".repeat(4097)]) add("POST", V, { body });
add("GET", `${V}/stats`);
add("GET", `${V}/nothing/stats`);
add("GET", `${V}/%zz/stats`);
add("GET", `${V}/nothing/other`);
add("POST", `${V}/nothing/stats`);
for (const id of ["generic:11111111", "self:self"]) {
  const base = `${V}/${encodeURIComponent(id)}`;
  add("GET", `${base}/stats`);
  add("GET", `${base}/tree`);
  add("GET", `${base}/file?path=a.ts`);
  add("GET", `${base}/file?path=a.ts&maxChars=17`);
  add("GET", `${base}/file?path=missing`);
  add("GET", `${base}/file`);
  add("GET", `${base}/file?path=%252e%252e`);
  add("GET", `${base}/canvas`);
  add("POST", `${base}/regenerate-canvas`);
  add("GET", `${base}/symbols/by-name?q=f`);
  add("GET", `${base}/symbols/by-name`);
  add("GET", `${base}/symbols/ts%3A%3Aa.ts%3A%3Af/callers`);
  add("GET", `${base}/symbols/%zz/callers`);
  add("POST", `${base}/symbols/ts%3A%3Aa.ts%3A%3Af/summarize`);
  add("GET", `${base}/notes/a.ts/backlinks`);
  add("GET", `${base}/notes/..%2Fa/backlinks`);
  add("POST", `${base}/search`, { body: '{"text":"q","topK":"500","budgetTokens":10.9,"langFilter":["typescript"," ",1],"pathGlob":" src/** ","focusFiles":[]}' });
  add("POST", `${base}/search`, { body: '{"text":1}' });
  add("POST", `${base}/search`, { body: "{bad" });
  add("POST", `${base}/sync`);
  add("GET", `${base}/sync`);
}
add("DELETE", `${V}/%zz`);
add("DELETE", `${V}/nothing`);
add("DELETE", `${V}/generic%3A11111111`);
add("GET", V);

// Missing canvas, over-long gate body, unreadable identities and stores, and what a vault can refuse.
add("POST", "/api/canvas/p-guest/export", { who: "guest" });
for (const url of ["/api/monitor/task/task-owner", "/api/monitor/activity"]) add("GET", url, { who: "owner", without: "identity" });
add("POST", "/api/monitor/export", { who: "owner", without: "identity" });
add("PUT", "/api/canvas/p-owner", { who: "owner", without: "identity", body: "{}" });
add("POST", "/api/canvas/p-owner/export", { who: "owner", without: "identity" });
add("DELETE", "/api/canvas/p-owner", { who: "owner", without: "identity" });
for (const verb of ["approve", "skip"]) add("POST", `/api/monitor/task/task-owner/${verb}`, { who: "owner", body: "x".repeat(4097), silent: true });
for (const url of ["/api/monitor/dag", "/api/monitor/tasks", "/api/monitor/task/goal_1_own-a", "/api/monitor/activity"]) add("GET", url, { who: "owner", without: "stores" });
add("POST", "/api/monitor/export", { who: "owner", without: "stores" });
for (const url of ["/api/canvas/project/fp1", "/api/canvas/p-owner"]) add("GET", url, { who: "owner", without: "stores" });
add("PUT", "/api/canvas/p-owner", { who: "owner", without: "stores", body: '{"shapes":[]}' });
add("POST", "/api/canvas/p-owner/export", { who: "owner", without: "stores" });
add("DELETE", "/api/canvas/p-owner", { who: "owner", without: "stores" });
add("GET", H, { who: "owner", without: "stores" });
add("GET", `${H}/hist_decision_000000aaaa_0000aaaa`, { who: "owner", without: "stores" });
{
  const base = `${V}/generic%3A22222222`;
  add("GET", `${base}/stats`);
  add("GET", `${base}/file?path=a.ts`);
  add("GET", `${base}/canvas`);
  add("POST", `${base}/regenerate-canvas`);
  add("GET", `${base}/symbols/by-name?q=f`);
  add("GET", `${base}/symbols/a/callers`);
  add("POST", `${base}/symbols/a/summarize`, { who: "llm" });
  add("GET", `${base}/notes/a.ts/backlinks`);
  add("POST", `${base}/search`, { body: '{"text":"q"}' });
  add("POST", `${base}/sync`);
  add("POST", `${V}/generic%3A33333333/search`, { body: '{"text":"q"}' });
  add("POST", `${V}/generic%3A33333333/symbols/a/summarize`, { who: "llm" });
  add("POST", `${V}/self%3Aself/symbols/ts%3A%3Aa.ts%3A%3Af/summarize`, { who: "llm" });
  add("POST", `${V}/self%3Aself/search`, { without: "limit", body: '{"text":"q"}' });
  add("POST", V, { without: "maker", body: JSON.stringify({ name: "n", rootPath: join(root, "outside") }) });
  for (let time = 0; time < 2; time++) add("POST", V, { body: JSON.stringify({ name: "n", rootPath: join(root, "outside") }) });
}

const probe: unknown[] = [];
for (const row of rows) probe.push({ ...row, body: row.body && row.body.length > 2000 ? undefined : row.body, bigBody: row.body && row.body.length > 2000 ? row.body.length : undefined, answer: await send(row) });
setInstanceIdentityStore(null);

// ---- the bridge over a scripted goal run ------------------------------------------------------
const frames: unknown[] = [];
const bus = createWorkspaceBus();
const bridge = createMonitorBridge(bus, (message: string) => frames.push(JSON.parse(message)));
const life = createMonitorLifecycle(bus);
bridge.start();
life.requestStart("chat-1", "do the thing \u{1F600}".repeat(8), "p-owner");
life.stepBatch("chat-1", 0, "read", "p-owner");
life.stepBatch("chat-1", 1, "write", "p-owner", true);
life.joinEpisode("chat-1", "and more", "p-owner");
life.goalDecomposed("chat-1", tree("goal_3_run", "p-owner", "run work", 7000) as never, "p-owner");
life.stepBatch("chat-1", 2, "ignored", "p-owner");
life.goalRestructured("chat-1", tree("goal_3_run", "p-owner", "run work again", 7000) as never, "p-owner");
life.joinEpisodeEnd("chat-1", false, "p-owner");
life.requestEnd("chat-1", true, "p-owner");
life.requestStart("chat-2", "second");
life.requestEnd("chat-2");
const events = [
  ["monitor:task_update", { rootId: "goal_3_run", nodeId: "goal_3_run-a", status: "executing" }],
  ["monitor:task_update", { rootId: "unknown", nodeId: "nobody", status: "failed" }],
  ["monitor:review_result", { rootId: "goal_3_run", nodeId: "goal_3_run-a", reviewType: "spec_review", passed: true, issues: [], iteration: 1, maxIterations: 3 }],
  ["monitor:agent_activity", { action: "tool", detail: "read", timestamp: 1 }],
  ["progress:narrative", { nodeId: "goal_3_run-b", narrative: "halfway", lang: "en" }],
  ["monitor:dag_init", { rootId: "cli-root", nodes: [], edges: [] }],
  ["canvas:shapes_add", { shapes: [] }],
  ["workspace:mode_suggest", { mode: "monitor", reason: "because" }],
  ["budget:warning", { source: "daily", pct: 0.9, usedUsd: 9, limitUsd: 10 }],
  ["supervisor:complete", { totalNodes: 1, succeeded: 1, failed: 0, skipped: 0, cost: 0.5, duration: 10 }],
] as const;
for (const [name, payload] of events) bus.emit(name as never, payload as never);
bridge.stop();
bus.emit("monitor:agent_activity" as never, { action: "after stop", detail: "x", timestamp: 2 } as never);

// ---- canvas rows ----------------------------------------------------------------------------
const raw = new Database(join(root, "canvas.db"), { readonly: true });
const rowsOfCanvas = raw.prepare("SELECT * FROM canvas_states ORDER BY session_id").all();
raw.close();

// The machine's folders never reach an expected result.
const text = JSON.stringify({ probe, frames, events, canvasRows: rowsOfCanvas }, null, 1).split(project).join("<project>").split(root).join("<root>");
writeFileSync(process.env.SB_REPLAY_OUT!, `${text}\n`);
goals.close?.();
daemon.close?.();
process.exit(0);

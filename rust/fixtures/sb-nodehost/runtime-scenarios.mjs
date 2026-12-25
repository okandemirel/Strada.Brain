// What `record-runtime.ts` records: installs of the scripted Strada.MCP, runs of the reconnect
// clock, and MCP servers that misbehave.
const meta = (over = {}) => ({ category: "unity-scene", requiresBridge: false, dangerous: false, readOnly: true, ...over });
const plain = { name: "poke", metadata: meta({ category: "file" }) };
const live = { name: "unity_live", aware: true, metadata: meta({ requiresBridge: true }) };
const methods = { name: "unity_create_gameobject", aware: true, metadata: meta({ requiresBridge: true, readOnly: false, dangerous: true, requiredBridgeMethods: ["scene.open", "scene.save"], requiredBridgeCapabilities: ["undo"] }) };
const files = { name: "unity_offline", metadata: meta({ requiredBridgeMethods: ["scene.open"] }) };
const tools = [plain, live, methods, files];
const full = { protocolVersion: "3", supportedMethods: ["scene.open", "scene.save", "x"], supportedFeatures: ["undo"] };
const noRouter = ["dist/bridge/unity-editor-router.js"];
const noManager = ["dist/bridge/bridge-manager.js"];
const poke = (...steps) => ["execute", "poke", { steps }];
const run = (name, input = {}) => ["execute", name, input];
const every = [run("unity_live"), run("unity_create_gameobject"), run("unity_offline")];
const up = { states: ["connecting", "connected"] };
const open = { connected: true, connectionState: "connected", activePort: 7692, activeInstance: { instanceId: "i1", projectName: "Orchard", projectPath: "<root>/Game" }, selectionSource: "project", discoveredCount: 2 };

export const installs = {
  "no bridge at all": { without: [...noRouter, ...noManager], tools, steps: [...every, ["reconnect", true], ["shutdown"]] },
  "manager not asked to connect": { without: noRouter, autoConnect: false, tools, world: { capabilities: full }, steps: [poke({ say: ["connected"] }), ...every, poke({ say: ["disconnected"] }), ["reconnect", false]] },
  "no manager from config": { without: noRouter, tools, world: { noManager: true }, steps: every },
  "manager connects": { without: noRouter, tools, world: { connects: [up], capabilities: full }, steps: [...every, poke({ say: ["disconnected"] }), ...every, poke({ error: "wire cut" }), ["shutdown"], ...every] },
  "manager connects slowly": { without: noRouter, tools, world: { connects: [{ ...up, wait: 40 }], capabilities: full }, steps: every },
  "manager says nothing": { without: noRouter, tools, world: { connects: [{}] }, steps: every },
  "fewer methods": { without: noRouter, tools, world: { connects: [up], capabilities: { supportedMethods: ["scene.open"], supportedFeatures: [] } }, steps: every },
  "fewer features": { without: noRouter, tools, world: { connects: [up], capabilities: { supportedFeatures: ["redo"] } }, steps: every },
  "no capabilities": { without: noRouter, tools, world: { connects: [up], capabilities: null }, steps: every },
  "capabilities fail": { without: noRouter, tools, world: { connects: [up], capabilitiesError: "no such method" }, steps: every },
  "client that ensures": { without: noRouter, tools, world: { connects: [up], client: "ensure", capabilities: full }, steps: every },
  "client that requests": { without: noRouter, tools, world: { connects: [up], client: "request", capabilities: full }, steps: every },
  "client without request": { without: noRouter, tools, world: { connects: [up], client: "bare" }, steps: every },
  "no client": { without: noRouter, tools, world: { connects: [up], client: "none" }, steps: every },
  "editor not running, then running": {
    without: noRouter, tools, world: { connects: [{ error: "connect ECONNREFUSED 127.0.0.1:7691" }, { states: ["connecting"], error: "Connection  refused" }, up], capabilities: full },
    steps: [...every, ["reconnect", true], ["reconnect", false], ...every],
  },
  "connect fails otherwise": { without: noRouter, tools, world: { connects: [{ states: ["connecting", "error"], error: "handshake" }] }, steps: [...every, ["reconnect", true], ["shutdown"]] },
  "odd states": { without: noRouter, tools: [live, plain], world: { connects: [{}] }, steps: [poke({ say: [null] }), poke({ say: "undefined" }), poke({ say: [5] }), poke({ say: ["CONNECTED"] }), poke({ say: [{ a: 1 }] }), poke({ say: ["Error"] }), poke({ say: ["Connecting"] }), poke({ error: "" }), poke({ say: ["error"] })] },
  "connection flaps in one go": { without: noRouter, tools, world: { connects: [{}], capabilities: full }, steps: [poke({ say: ["connecting"] }, { say: ["connected"] }), poke({ say: ["disconnected"] }, { say: ["connecting"] }, { say: ["connected"] }), poke({ say: ["connected"] }, { say: ["disconnected"] })] },
  "router connected": { tools, world: { status: open, capabilities: full, editors: [] }, steps: [...every, poke({ router: "disconnect" }), ...every, ["reconnect", false], ["reconnect", true], ["shutdown"], ...every] },
  "router finds the project": { tools, world: { status: { connected: false, warnings: ["No editor."] }, capabilities: full, editors: [{ instanceId: "x", projectPath: "<root>/Other" }, { instanceId: "i1", projectPath: "<root>/Game/." }], retargets: [{ set: { status: open } }] }, steps: [...every, ["reconnect", false], ...every] },
  "router and another project": { tools, world: { status: {}, editors: [{ instanceId: "x", projectPath: "<root>/Other" }], retargets: [{ error: "none answered" }, { set: { status: { ...open, activeInstance: { projectPath: "<root>/Other" } } } }] }, steps: [["reconnect", false], ["reconnect", true], ["reconnect", true], ...every] },
  "router and an editor without a project": { tools, world: { status: {}, editors: [{ instanceId: "x" }, { instanceId: "i1", projectPath: "<root>/Game" }] }, steps: [["reconnect", false], ["reconnect", true]] },
  "router leased": { tools, world: { status: open, capabilities: full }, steps: [["leased", "unity_live", {}], ["leased", "unity_create_gameobject", {}], ["leased", "unity_offline", { projectPath: "<root>/Game/Assets" }], ["leased", "unity_live", { projectPath: "<root>/Game" }], ["leased", "poke", { projectPath: "<root>/Else" }]] },
  "router without retarget or list": { tools: [live], world: { noRetarget: true, noList: true, afterInitialize: { status: open } }, steps: [["reconnect", false], run("unity_live")] },
  "router does not initialize": { tools, world: { initializeError: "no socket", status: { connected: false, connectionState: "searching", warnings: [] } }, steps: [...every, ["reconnect", true]] },
  "router not asked to connect": { autoConnect: false, tools, world: { status: { connected: false } }, steps: [...every, ["reconnect", true]] },
  "router disconnected by a tool, asked again by a tool": { tools: [plain, live], world: { status: open, retargets: [{ set: { status: open } }] }, steps: [poke({ router: "disconnect" }), ["reconnect", false], poke({ router: "retarget" }), ["reconnect", false]] },
  "router without a client request": { tools, world: { status: open, client: "bare" }, steps: every },
  "status throws": { tools, world: { statusThrows: "gone" }, steps: [] },
  "status throws later": { tools, world: { status: open }, steps: [poke({ set: { statusThrows: "gone" } }), ["reconnect", false], run("unity_offline")] },
  "router throws when built": { tools, world: { routerThrows: "no port" }, steps: [] },
  "bootstrap throws": { bootstrapThrows: "bad config", steps: [] },
  "bootstrap answers nothing": { bootstrapResult: null, steps: [] },
  "bootstrap answers an empty object": { without: noRouter, bootstrapResult: {}, world: { connects: [up] }, steps: [] },
  "no bootstrap": { without: ["dist/bootstrap.js"], steps: [] },
  "bootstrap does not parse": { files: { "dist/bootstrap.js": "throw new Error('at import');" }, steps: [] },
  "optional modules do not load": { files: { "dist/bridge/bridge-manager.js": "throw 1;", "dist/bridge/unity-editor-router.js": "throw 2;" }, tools, steps: every },
  "another package": { files: { "package.json": "{\"name\":\"other\"}" }, steps: [] },
  "old version": { version: "0.3.9", without: noRouter, autoConnect: false, tools: [], steps: [] },
  "partial version": { version: "0.4", without: noRouter, autoConnect: false, tools: [], steps: [] },
  "worded version": { version: "v1.x", without: noRouter, autoConnect: false, tools: [], steps: [] },
  "no version": { version: null, without: noRouter, autoConnect: false, tools: [], steps: [] },
  "its own context": { without: noRouter, autoConnect: false, tools, toolContext: { projectPath: "/elsewhere", readOnly: true, unityBridgeConnected: true, allowedPaths: ["<root>/Game/Assets"] }, steps: [run("poke")] },
  "router and its own context": { tools: [plain], toolContext: { allowedPaths: [], workingDirectory: null }, steps: [run("poke")] },
  "tool without metadata": { without: noRouter, autoConnect: false, tools: [plain, { name: "bare" }, live], steps: [run("poke")] },
  "tool with null metadata": { without: noRouter, autoConnect: false, tools: [{ name: "bare", metadata: null }], steps: [] },
  "aware tool throws while dormant": { without: noRouter, tools, world: { connects: [{ error: "connect ECONNREFUSED 127.0.0.1:7691" }, up], capabilities: full }, steps: [poke({ set: { awareThrows: "sealed" } }), ["reconnect", true], run("unity_live"), poke({ set: { awareThrows: "" } }), ["reconnect", true], ...every] },
  "manager cannot be destroyed": { without: noRouter, autoConnect: false, tools, world: { destroyThrows: "busy" }, steps: [["shutdown"], ["shutdown"]] },
  "router cannot be destroyed": { tools, world: { status: open, destroyThrows: "busy" }, steps: [["shutdown"], ["shutdown"]] },
  "tool keeps the router": { tools, world: { status: open }, steps: [poke({ set: { routerAwareThrows: "mine" } }), ["shutdown"]] },
  "aware tool throws at shutdown": { without: noRouter, autoConnect: false, tools, steps: [poke({ set: { awareThrows: "sealed" } }), ["shutdown"]] },
  "aware tool throws": { without: noRouter, tools, world: { awareThrows: "sealed" }, steps: [] },
  "tool answers": { without: noRouter, autoConnect: false, tools: [
    { ...plain, name: "sync", sync: true, returns: { content: "now" } },
    { ...plain, name: "sync_nothing", sync: true },
    { ...plain, name: "nothing", returns: "undefined" },
    { ...plain, name: "rich", returns: { content: "c", isError: true, metadata: { executionTimeMs: 3, filesAffected: ["a"] } } },
    { ...plain, name: "throws", steps: [{ throw: "it broke" }] },
  ], steps: ["sync", "sync_nothing", "nothing", "rich", "throws"].map((name) => run(name)) },
  "names taken": { without: noRouter, autoConnect: false, taken: ["unity_live"], tools, steps: [] },
};

const refused = "connect ECONNREFUSED 127.0.0.1:7691";
/** `connects`: what each attempt gives; `events`: what the manager says on its own, by time. */
export const clocks = {
  "backs off up to five minutes": { connects: Array(9).fill("boom"), until: 1_800_000 },
  "comes back": { connects: ["boom", "boom", null], until: 600_000 },
  "goes dormant at once": { connects: [refused, refused, null], until: 400_000 },
  "goes dormant later": { connects: ["boom", "Connection\u00a0refused", "boom", null], until: 400_000 },
  "refused without a space": { connects: ["connectionrefused", null], until: 60_000 },
  "connected by itself while waiting": { connects: ["boom", "boom"], events: [[5_000, "state", "connected"], [30_000, "state", "disconnected"]], until: 400_000 },
  "error while connected": { connects: [null], events: [[1_000, "state", "connected"], [2_000, "error", "cut"]], until: 100_000 },
  "asked while dormant": { connects: [refused, "boom", refused, null], events: [[10_000, "ask"], [20_000, "ask"], [90_000, "ask"]], until: 200_000 },
  "asked twice at once": { connects: [refused, null], slow: 500, events: [[10_000, "ask"], [10_100, "ask"]], until: 200_000 },
  "asked while waiting to retry": { connects: ["boom", null], events: [[1_000, "ask"]], until: 60_000 },
  "shut down while waiting": { connects: ["boom", null], events: [[1_000, "shutdown"]], until: 60_000 },
  "shut down while dormant": { connects: [refused, null], events: [[1_000, "shutdown"]], until: 200_000 },
  "shut down while connecting": { connects: ["boom", "boom", null], slow: 2_000, events: [[18_000, "shutdown"]], until: 200_000 },
};

const list = { result: { tools: [{ name: "a", inputSchema: { type: "object" } }] } };
const init = (result) => ({ result });
const info = { name: "fake", version: "1" };
export const servers = {
  "no capabilities": { init: init({ protocolVersion: "2025-11-25", serverInfo: info }), list },
  "no server info": { init: init({ protocolVersion: "2025-11-25", capabilities: {} }), list },
  "no version": { init: init({ capabilities: {}, serverInfo: info }), list },
  "numeric version": { init: init({ protocolVersion: 3, capabilities: {}, serverInfo: info }), list },
  "empty initialize result": { init: init({}), list },
  "bad tools capability": { init: init({ protocolVersion: "2025-11-25", capabilities: { tools: { listChanged: "yes" } }, serverInfo: info }), list },
  "no tools capability": { init: init({ protocolVersion: "2025-11-25", capabilities: {}, serverInfo: info }), list },
  "extra members": { init: init({ protocolVersion: "2025-11-25", capabilities: { odd: 1, tasks: { x: 1 } }, serverInfo: { ...info, odd: 1 }, instructions: "i", odd: 2 }), list },
  "error with data": { init: { error: { code: -32042, message: "go there", data: { elicitations: [] } } } },
  "error without message": { init: { error: { code: 1 } }, timeoutMs: 500 },
  "asks before it answers": { before: [
    { id: 71, method: "ping" }, { id: "s", method: "roots/list" }, { id: 72, method: "sampling/createMessage", params: { messages: [] } },
    { id: 73, method: "elicitation/create", params: {} }, { id: 74, method: "odd/method", params: { a: 1 } }, { id: 75, method: "tasks/list" },
    { method: "notifications/message", params: { level: "info", data: "x" } }, { method: "notifications/tools/list_changed" },
    { method: "notifications/progress", params: { progressToken: 0, progress: 1 } }, { method: "notifications/odd" },
  ], list, calls: { a: { result: { content: [{ type: "text", text: "t" }] } } }, invoke: [["a", {}]] },
  "answers noise": { noise: ["not json", "{}", "[1]", "{\"jsonrpc\":\"2.0\",\"id\":999,\"result\":{}}", "{\"jsonrpc\":\"1.0\",\"id\":1,\"result\":{}}", "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"tools\":[]},\"odd\":1}"], list, calls: { a: { result: { content: [] } } }, invoke: [["a", {}]] },
  "answers with members of their own": { noise: ['{"jsonrpc":"2.0","id":1,"error":{"code":7,"message":"not this"},"odd":1}', '{"jsonrpc":"2.0","id":1,"result":{"tools":[]},"odd":1}', '{"jsonrpc":"1.0","id":1,"result":{"tools":[]}}', '{"jsonrpc":"2.0","id":1,"error":{"code":1.5,"message":"x"}}', '{"jsonrpc":"2.0","id":1,"error":{"code":1}}', '{"jsonrpc":"2.0","id":1,"result":[]}'], list, timeoutMs: 1_500 },
  "answers twice": { noise: ['{"jsonrpc":"2.0","id":1,"result":{"tools":[]}}'], list },
  "ids as other text": { textIds: ["", " 1e0"], list, timeoutMs: 1_500 },
  "ids as text": { textIds: true, list, timeoutMs: 1_500 },
  "pages": { list: { result: { ...list.result, nextCursor: "n" } } },
  "dies during a call": { list, calls: { a: "exit" }, invoke: [["a", {}], ["a", {}]] },
  "answer longer than is read": { list, calls: { a: { big: 11_000_000 } }, invoke: [["a", {}], ["a", {}]] },
  "refuses and stays": { init: { error: { code: -32603, message: "no" } }, stays: true, timed: true },
  "old version and stays": { protocolVersion: "1999-01-01", stays: true, timed: true },
  "list fails and stays": { list: { error: { code: 1, message: "no" } }, stays: true, timed: true },
};

const manifest = (over = {}) => JSON.stringify({ name: "p", version: "1", description: "d", entry: "index.mjs", ...over });
/** A plugin that says how often it was imported, and which text of it runs. */
const module = (word, extra = "") => `
globalThis.sbImports = (globalThis.sbImports ?? 0) + 1;
export const tools = [{ name: "go", description: ${JSON.stringify(word)}, inputSchema: { type: "object" }, ${extra} execute: async () => ({ content: ${JSON.stringify(word)} }) }];`;
export const reloads = {
  "one plugin": { steps: [
    { files: { "a/plugin.json": manifest(), "a/index.mjs": module("one") } },
    { files: { "a/plugin.json": manifest({ version: "2" }), "a/index.mjs": module("two") }, act: "reload", name: "p" },
    { act: "reload", name: "q" },
    { files: { "a/plugin.json": manifest({ name: "renamed" }) }, act: "reload", name: "p" },
    { files: { "a/plugin.json": "{" }, act: "reload", name: "p" },
    { remove: ["a/plugin.json"], act: "reload", name: "p" },
    { remove: ["a"], act: "reload", name: "p" },
  ] },
  "all plugins": { steps: [
    { files: { "a/plugin.json": manifest({ name: "a" }), "a/index.mjs": module("a1"), "b/plugin.json": manifest({ name: "b" }), "b/index.mjs": module("b1"), "c/plugin.json": manifest({ name: "c" }), "c/index.mjs": module("c1") } },
    { files: { "a/index.mjs": module("a2"), "b/index.mjs": "throw new Error('broken');", "d/plugin.json": manifest({ name: "d" }), "d/index.mjs": module("d1") }, remove: ["c/plugin.json"], act: "reloadAll" },
    { files: { "b/index.mjs": module("b2"), "c/plugin.json": manifest({ name: "c", version: "3" }) }, act: "reloadAll" },
    { act: "load" },
    { remove: ["a", "b", "c", "d"], act: "reloadAll" },
  ] },
  "renamed while reloading all": { steps: [
    { files: { "a/plugin.json": manifest({ name: "a" }), "a/index.mjs": module("a1"), "b/plugin.json": manifest({ name: "b" }), "b/index.mjs": module("b1") } },
    { files: { "a/plugin.json": manifest({ name: "b" }) }, act: "reloadAll" },
    { files: { "z/plugin.json": manifest({ name: "b" }), "z/index.mjs": module("z1") }, act: "reloadAll" },
  ] },
  "several folders": { dirs: ["one", "missing", "two", "file"], steps: [
    { files: { "file": "", "one/a/plugin.json": manifest(), "one/a/index.mjs": module("one"), "two/a/plugin.json": manifest(), "two/a/index.mjs": module("two") } },
    { act: "reloadAll" },
  ] },
  "nothing loaded": { steps: [{ act: "reloadAll" }] },
  "metadata": { steps: [
    { files: { "a/plugin.json": manifest(), "a/index.mjs": module("m", "metadata: { name: 'n', description: 'x', category: 'file', riskLevel: 'dangerous', isReadOnly: true, requiresConfirmation: false, version: '1', tags: ['t'] },") } },
    { files: { "a/index.mjs": module("m", "getMetadata() { throw new Error('no'); },") }, act: "reloadAll" },
  ] },
};

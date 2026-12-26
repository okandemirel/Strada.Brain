// The configurations `record.ts` initializes the original registry with, and the random
// sequences of registry calls. The replay against Rust reads them from the fixture.
const plugin = (name, members) =>
  `  { name: ${JSON.stringify(name)}, description: "d", inputSchema: ${members.schema ?? '{ type: "object", properties: {} }'}, ${members.extra ?? ""} async execute() { return { content: "ok" }; } },`;
const index = (...tools) => ["export const tools = [", ...tools, "];", ""].join("\n");
const manifest = (name) => JSON.stringify({ name, version: "1.0.0", entry: "index.js" });
const target = '{ type: "object", properties: { path: { type: "string" }, content: { type: "string" } } }';

export const PLUGINS = {
  "asmdef/plugin.json": manifest("asmdef"),
  "asmdef/index.js": index(
    plugin("write_asmdef", { schema: target }),
    plugin("list_asmdefs", {}),
    plugin("touch", { schema: '{ type: "object", properties: { Target: {}, BODY: {} } }' }),
    plugin("list_asmdefs", {}),
    plugin("after_the_duplicate", {}),
  ),
  "meta/plugin.json": manifest("meta"),
  "meta/index.js": index(
    plugin("empty_metadata", { extra: "metadata: {}," }),
    plugin("write_empty_metadata", { extra: "metadata: {}," }),
    plugin("yes_is_no_boolean", { extra: 'metadata: { isReadOnly: "yes" },' }),
    plugin("delete_one_is_no_boolean", { extra: "metadata: { isReadOnly: 1 }," }),
    plugin("says_reads", { extra: "metadata: { isReadOnly: true }," }),
    plugin("delete_says_reads", { extra: "metadata: { isReadOnly: true }," }),
    plugin("says_writes", { extra: "metadata: { isReadOnly: false }," }),
    plugin("method_says_writes", { extra: "getMetadata() { return { isReadOnly: false }; }," }),
    plugin("method_answers_false", { extra: "getMetadata() { return false; }," }),
    plugin("method_throws", { extra: 'getMetadata() { throw new Error("no metadata here"); },' }),
    plugin("metadata_is_a_word", { extra: 'metadata: "reader",' }),
  ),
};

export const MCP_META = (over = {}) => ({ category: "unity-scene", requiresBridge: false, dangerous: false, readOnly: true, ...over });
const live = { name: "unity_live", aware: true, metadata: MCP_META({ requiresBridge: true }) };
export const MCP_TOOLS = [
  { name: "file_read", metadata: MCP_META({ category: "file" }) },
  { name: "unity_offline", description: "from the files", metadata: MCP_META({ requiredBridgeMethods: ["scene.open"] }) },
  live,
  { name: "cat_file", metadata: MCP_META({ category: "file", dangerous: true, readOnly: false }) },
  { name: "cat_search", metadata: MCP_META({ category: "search", dangerous: true, readOnly: true }) },
  { name: "cat_git", metadata: MCP_META({ category: "git", dangerous: false, readOnly: false }) },
  { name: "cat_dotnet", metadata: MCP_META({ category: "dotnet" }) },
  { name: "cat_strada", metadata: MCP_META({ category: "strada", readOnly: undefined, dangerous: undefined }) },
  { name: "cat_analysis", metadata: MCP_META({ category: "analysis", dangerous: true, readOnly: undefined }) },
  { name: "cat_none", metadata: {} },
  { name: "git_status", metadata: MCP_META({ category: "git" }) },
  { name: "shell_exec", metadata: MCP_META() },
  { name: "file_write", metadata: MCP_META() },
];
const noRouter = ["dist/bridge/unity-editor-router.js"];
const noManager = ["dist/bridge/bridge-manager.js"];
const full = { protocolVersion: "3", supportedMethods: ["scene.open", "scene.save"], supportedFeatures: ["undo"] };
const open = { connected: true, connectionState: "connected", activePort: 7692, activeInstance: { instanceId: "i1", projectName: "Orchard", projectPath: "<root>/Game" }, selectionSource: "project", discoveredCount: 2 };
const manager = { without: noRouter, autoConnect: false, tools: MCP_TOOLS };

const all = { vault: true, memory: true, rag: true, metrics: true, learning: true, key: "test-key" };
export const scenarios = {
  "plain": {},
  "no shell": { shell: false },
  "read only": { readOnly: true },
  "read only with everything": { readOnly: true, ...all, dotnet: true },
  "everything": { ...all, dotnet: true },
  "dotnet installed": { dotnet: true },
  "vault": { vault: true },
  "memory": { memory: true },
  "rag": { rag: true },
  "metrics": { metrics: true },
  "metrics and memory": { metrics: true, memory: true },
  "metrics stores": { learning: true },
  "openai key": { key: "test-key" },
  "openai key empty": { key: "" },
  "plugins": { plugins: PLUGINS },
  "plugins read only": { plugins: PLUGINS, readOnly: true },
  "plugin folder missing": { plugins: {}, noFolder: true },
  "no plugin folders": {},
  "name taken before": { preRegister: "file_write" },
  "name taken before by a late tool": { preRegister: "create_skill" },
  "browser name taken before": { preRegister: "browser_automation", noShell: false },
  "speech name taken before": { preRegister: "speech_to_text", key: "test-key" },
  "initialized twice": { twice: true },
  "degraded notice throws": { mcp: { bootstrapThrows: "Cannot find package 'zod'", steps: [] }, noticeThrows: "sink closed" },
  "mcp": { mcp: manager, plugins: PLUGINS },
  "mcp with shell off": { mcp: manager, shell: false },
  "mcp read only": { mcp: manager, readOnly: true },
  "mcp with a router": { mcp: { tools: MCP_TOOLS, world: { status: open, capabilities: full, editors: [] } } },
  "mcp with no bridge": { mcp: { without: [...noRouter, ...noManager], tools: MCP_TOOLS } },
  "mcp status throws": { mcp: { tools: MCP_TOOLS, world: { statusThrows: "gone" } } },
  "mcp bootstrap throws": { mcp: { bootstrapThrows: "Cannot find package 'zod'" } },
  "plugins that declare oddly": { plugins: {
    "odd/plugin.json": manifest("odd"),
    "odd/index.js": index(
      plugin("save_a_list", { extra: "metadata: []," }),
      plugin("a_function", { extra: "metadata: () => ({ isReadOnly: false })," }),
      plugin("save_null", { extra: "metadata: null," }),
      plugin("zero_then_method", { extra: "metadata: 0, getMetadata() { return { isReadOnly: false }; }," }),
      plugin("own_before_method", { extra: "metadata: { isReadOnly: true }, getMetadata() { return { isReadOnly: false }; }," }),
      plugin("a_getter", { extra: "get metadata() { return { isReadOnly: false }; }," }),
      plugin("undefined_flag", { extra: "metadata: { isReadOnly: undefined, requiresConfirmation: true }," }),
      plugin("no_properties", { schema: '{ type: "object", properties: null }' }),
      plugin("Target_and_text", { schema: '{ type: "object", properties: { FileName: {}, TEXT: {} } }' }),
      plugin("prewrite", { schema: '{ type: "object", properties: { file: {}, patches: {} } }' }),
      plugin("RUN", {}),
    ),
  } },
  "mcp refused in the project": { mcp: { tools: MCP_TOOLS }, inProject: true },
};

const good = { without: noRouter, autoConnect: false, tools: [
  { name: "browser_automation", metadata: MCP_META() },
  { name: "speech_to_text", metadata: MCP_META() },
  { name: "vault_search", metadata: MCP_META() },
  { name: "ask_user", metadata: MCP_META() },
  { name: "unity_offline", metadata: MCP_META() },
  { name: "unity_writes", metadata: MCP_META({ dangerous: true, readOnly: false }) },
] };
const broken = { bootstrapThrows: "Cannot find package 'zod'" };
const batch = (...operations) => ["execute", "batch_execute", { operations }];
const op = (tool, input, more) => ({ tool, input, ...more });
const batching = (over = {}) => ({ without: noRouter, autoConnect: false, ...over, tools: [
  { name: "file_write", metadata: MCP_META({ dangerous: true, readOnly: false }) },
  { name: "batch_execute", batch: true, metadata: MCP_META({ dangerous: true, readOnly: false }) },
  { name: "unity_offline", description: "from the files", metadata: MCP_META(), returns: { content: "offline", metadata: { executionTimeMs: 3, filesAffected: ["a.cs"], itemsAffected: 1 } } },
  { name: "unity_live", metadata: MCP_META({ requiresBridge: true }) },
  { name: "last", metadata: MCP_META() },
] });
const said = (...sections) => sections.map((section) => ["execute", "agent_status", { section }]);
const full_options = { vault: true, memory: true, rag: true, metrics: true, stores: true, identity: true, daemon: true };

/** Registries that live on: calls after `initialize`, a second `initialize`, two at once. */
export const lives = {
  "what the introspection tools are given": { steps: [
    ["init", full_options], ["wait"], ...said("tools", "memory", "identity", "daemon", "all"),
    ["execute", "learning_stats", {}], ["execute", "vault_status", {}],
    ["register", "late_tool", { readOnly: true }], ["register", "late_absent_tool", { available: false }], ["unregister", "file_read"],
    ...said("tools"), ["clear"], ["init", {}], ["execute", "learning_stats", {}],
  ] },
  "introspection with only a collector": { dotnet: true, steps: [["init", { metrics: true }], ["wait"], ...said("all"), ["execute", "learning_stats", {}]] },
  "one of the two stores": { steps: [["init", { learning: true }], ["execute", "learning_stats", {}], ["clear"], ["init", { stored: true }], ["execute", "learning_stats", {}]] },
  "read only, then not": { key: "test-key", steps: [
    ["init", { readOnly: true }], ["wait"], ["execute", "file_write", {}], ["execute", "FILE_WRITE", {}], ["clear"],
    ["execute", "file_write", {}], ["register", "undeclared", null], ["init", { shell: false }], ["wait"], ["list"], ["execute", "shell_exec", {}],
  ] },
  "not read only, then read only": { steps: [["init", {}], ["wait"], ["clear"], ["init", { readOnly: true }], ["wait"], ["list"], ["clear"], ["register", "undeclared", null], ["execute", "undeclared", {}]] },
  "Strada.MCP fails, then loads": { mcps: { good, broken }, key: "test-key", steps: [
    ["init", { mcp: "broken" }], ["wait"], ["clear"], ["init", { mcp: "good" }], ["wait"], ["list"], ["clear"], ["init", { mcp: "broken" }], ["list"], ["shutdown"], ["list"],
  ] },
  "Strada.MCP read only": { mcps: { good }, key: "test-key", steps: [["init", { mcp: "good", readOnly: true, vault: true }], ["wait"], ["list"], ["execute", "unity_writes", {}]] },
  "a failed initialize, then another": { steps: [["register", "git_push", { readOnly: true }], ["init", {}], ["list"], ["init", {}], ["unregister", "git_push"], ["init", {}], ["clear"], ["init", {}], ["wait"], ["wait"]] },
  "two at once": { mcps: { good }, key: "test-key", steps: [["pair", { mcp: "good" }, { mcp: "good" }], ["wait"], ["list"], ["init", {}]] },
  "cleared before the late tools": { key: "test-key", steps: [["init", {}], ["clear"], ["init", {}], ["clear"], ["init", {}], ["wait"], ["list"]] },
  "names the guard reads its own way": { readOnly: true, steps: [
    ["init", { readOnly: true }], ["wait"],
    ...["FILE_WRITE", " git_push ", "x:shell_exec", "a:b:file_edit", "file_write:", "tools:File_Rename", "\ufeffgit_stash", "x: dotnet_new"].flatMap((name) => [["register", name, { readOnly: true }], ["execute", name, {}]]),
    ["list"],
  ] },
  "a batch runs the registry's tools": { mcps: { batching: batching() }, key: "test-key", steps: [
    ["init", { mcp: "batching" }], ["wait"],
    batch(op("file_write", { path: "Assets/a.txt", content: "one\ntwo" }), op("file_read", { path: "Assets/a.txt" }), op("nothing_here"), op("file_read", {})),
    batch(op("file_write", {}, { look: true }), op("file_read", {}, { look: true }), op("speech_to_text", {}, { look: true })),
    batch(op("unity_offline"), op("unity_live"), op("last", { steps: [] }), op("batch_execute", { operations: [op("unity_offline"), op("nothing_here")] })),
    ["register", "said", { readOnly: true }, { answer: "context" }],
    batch(op("said"), op("said", {}, { over: { projectPath: "/else", readOnly: true, chatId: null, userAuthorizedPaths: ["/a", "/b"] } })),
    ["register", "own", { readOnly: true }, { metadata: { name: "own", description: "o", category: "file", riskLevel: "safe", isReadOnly: true, requiresConfirmation: false, tags: ["t"] }, result: { content: "é \ud83d\ude00 \ud800", isError: false, metadata: { itemsAffected: 2, exitCode: 7, nested: { a: [null] } } } }],
    batch(op("own", {}, { look: true }), op("own")),
    ["register", "throws", { readOnly: true }, { throws: { name: "RangeError", message: "too far", code: "E_FAR" } }],
    batch(op("throws"), op("said")),
    ["register", "grows", { readOnly: true }, { registers: "grown", unregisters: "said" }],
    batch(op("grown"), op("grows"), op("grown"), op("said")),
    ["update", "grown", { readOnly: true }, { result: { content: "replaced" } }], batch(op("grown")),
    ["unregister", "file_read"], batch(op("file_read", { path: "Assets/a.txt" })),
    ["register", "aborts", { readOnly: true }, { answer: "abort" }], batch(op("aborts"), op("aborts")),
    ["shutdown"], batch(op("grown")), ["clear"],
  ] },
  "a batch before a slow answer": { mcps: { batching: batching() }, steps: [["init", { mcp: "batching" }], ["register", "slow", { readOnly: true }, { wait: 60, result: { content: "late" } }], batch(op("slow"), op("slow"))] },
  "a batch read only": { mcps: { batching: batching() }, steps: [["init", { mcp: "batching", readOnly: true }], ["list"], batch(op("file_write"))] },
  "a resolver that is refused": { mcps: { refusing: batching({ world: { resolverThrows: "no resolver wanted" } }) }, steps: [["init", { mcp: "refusing" }], ["wait"], ["list"], batch(op("file_write"), op("file_read")), ["execute", "unity_offline", {}]] },
  "ticks of the wait": { key: "test-key", steps: [["init", {}], ["settle"], ["ticks"], ["ticks"], ["clear"], ["init", {}], ["clear"], ["init", {}], ["clear"], ["init", {}], ["settle"], ["ticks"]] },
};

/** Sequences of registry calls on tools of the registry's own, drawn from `next`. */
export function sequences(next, count) {
  const pick = (list) => list[Math.floor(next() * list.length)];
  const names = ["a", "b", "c", "d", "file_write", "write_x", "shell_exec", "git_push", "Zed", "zed", "éclair", "𝔸", "ﬁ", "", "x".repeat(3), "e1", "e2", "e3", "e4", "e5", "e6"];
  const flag = () => pick([undefined, true, false]);
  const metadata = () => {
    if (next() < 0.2) return null;
    const out = {};
    for (const [key, value] of [
      ["category", pick([undefined, "file", "git", "custom", "browser"])],
      ["dangerous", flag()], ["requiresConfirmation", flag()], ["readOnly", flag()], ["readOnlyInferred", flag()],
      ["controlPlaneOnly", flag()], ["requiresBridge", flag()], ["installed", flag()], ["available", flag()],
      ["availabilityReason", pick([undefined, "gone"])], ["dependencies", pick([undefined, [], ["strada-mcp"]])],
    ]) if (value !== undefined) out[key] = value;
    return out;
  };
  const out = {};
  for (let i = 0; i < count; i++) {
    const readOnly = next() < 0.35;
    const steps = [];
    const length = 3 + Math.floor(next() * 40);
    for (let s = 0; s < length; s++) {
      const name = pick(names);
      steps.push(pick([
        ["register", name, metadata()], ["register", name, metadata()], ["register", name, metadata()],
        ["registerOrUpdate", name, metadata()], ["unregister", name], ["execute", name], ["execute", name],
        ["inventory"], ["available"], ["clear"],
        ["classify", name, pick([null, {}, { isReadOnly: true }, { isReadOnly: false }]), pick([[], ["path", "content"], ["TARGET", "Diff"], ["path"], ["content"]]), pick(["code", "custom"])],
      ]));
    }
    out[`sequence ${i}`] = { readOnly, steps };
  }
  return out;
}

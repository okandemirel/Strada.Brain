// Construction, the base system prompt, the tool list, the circuit breaker and the path grants.
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { VaultRegistry } from "../../../../src/vault/vault-registry.js";
import { build, logs } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 1 });
const rec = recorder("W8-AG1-world");

const tool = (name: string, extra: Record<string, unknown> = {}) => ({
  name,
  description: `Does ${name}. ${"x".repeat(name.length * 7)}`,
  inputSchema: { type: "object", properties: { path: { type: "string", description: "a path 😀" } }, required: ["path"] },
  ...extra,
});

const vault = (spec: any) => ({
  id: spec.id,
  rootPath: spec.root,
  kind: "unity-project",
  listFiles: () => {
    if (spec.unreadable) throw new Error("unreadable");
    return spec.files.map((path: string) => ({ path }));
  },
  dispose: async () => {},
});

function registry(specs: any[]) {
  const vaults = new VaultRegistry();
  for (const spec of specs) {
    const v = vault(spec) as never;
    vaults.register(v, spec.name);
    if (spec.indexing) vaults.trackInit(v, new Promise(() => {}));
  }
  return vaults;
}

const deps = (core: boolean, modules: boolean, extra: Record<string, unknown> = {}) => ({
  coreInstalled: core, corePath: core ? "/project/Packages/Strada.Core" : null, coreVersion: core ? "1.2.3" : null,
  modulesInstalled: modules, modulesPath: modules ? "/project/Packages/Strada.Modules" : null, modulesVersion: null,
  mcpInstalled: false, mcpPath: null, mcpVersion: null, warnings: [], ...extra,
});

const identity = {
  agentUuid: "00000000-0000-4000-8000-000000000001", agentName: "Strada Brain", firstBootTs: 1_790_000_000_000, bootCount: 4,
  cumulativeUptimeMs: 7_400_000, lastActivityTs: 1_799_999_000_000, totalMessages: 12, totalTasks: 3, projectContext: "a tower game", cleanShutdown: true,
};
const crash = { wasCrash: true, downtimeMs: 125_000, lastActivityTs: 1_799_999_000_000, bootCount: 4, interruptedTrees: [], interruptedTreesMeasured: false };

const prompts: Array<[string, any]> = [
  ["bare", {}],
  ["read only", { readOnly: true }],
  ["identity", { identity }],
  ["crash", { crash }],
  ["deps installed", { deps: deps(true, true) }],
  ["deps missing", { deps: deps(false, false) }],
  ["modules missing", { deps: deps(true, false) }],
  ["framework", { framework: { section: "\n## Generated framework\nComponents: A, B\n", trim: null } }],
  ["framework trimmed", { framework: { section: "## Trimmed", trim: { density: 0.5, untrimmedChars: 9000, chars: 4000 } } }],
  ["framework empty", { framework: { section: "", trim: null } }],
  ["no vault for path", { vaults: [{ id: "other", root: "/elsewhere", files: ["a.cs"] }] }],
  ["vault", { vaults: [{ id: "v1", root: "/project", files: ["Assets/A.cs", "Packages/Strada.Core/B.cs", "strada.modules/C.cs", "x\\Strada.Core\\D.cs", "Strada.CoreX/E.cs", "docs/Strada.Modules"], name: "Strada.Core" }] }],
  ["vault empty", { vaults: [{ id: "v1", root: "/project", files: [] }] }],
  ["vault indexing", { vaults: [{ id: "v1", root: "/project", files: ["a"], indexing: true }] }],
  ["vault unreadable", { vaults: [{ id: "v1", root: "/project", files: [], unreadable: true }] }],
  ["source path", { sourceProjectPath: "/source", vaults: [{ id: "v2", root: "/source", files: ["a.cs", "b.cs"] }] }],
  ["all", { readOnly: true, identity, crash, deps: deps(true, true), framework: { section: "F", trim: null }, vaults: [{ id: "v1", root: "/project", files: ["a.cs"] }] }],
];

function make(input: any) {
  return build({
    readOnly: input.readOnly ?? false,
    ...(input.sourceProjectPath ? { sourceProjectPath: input.sourceProjectPath } : {}),
    ...(input.deps ? { stradaDeps: input.deps } : {}),
    ...(input.identity ? { getIdentityState: () => input.identity } : {}),
    ...(input.crash ? { crashRecoveryContext: input.crash } : {}),
    ...(input.vaults ? { vaultRegistry: registry(input.vaults) } : {}),
    ...(input.tools ? { tools: input.tools } : {}),
    ...(input.record ? { toolMetadataByName: input.record } : {}),
  });
}

for (const [name, input] of prompts) {
  rec.case(`prompt ${name}`, "prompt", input, () => {
    logs();
    const o = make(input);
    if (input.framework) {
      o.setFrameworkPromptGenerator({ buildFrameworkKnowledgeSection: () => input.framework.section || null, getLastTrim: () => input.framework.trim ?? undefined });
    }
    return { prompt: o.systemPrompt, logs: logs() };
  });
}

// The prompt is rebuilt when the project vault moves on.
rec.case("prompt vault arrives", "vault-arrives", {}, () => {
  const vaults = new VaultRegistry();
  const o = build({ vaultRegistry: vaults });
  const before = o.systemPrompt;
  vaults.register(vault({ id: "late", root: "/project", files: ["a.cs"] }) as never);
  return { before, after: o.systemPrompt };
});

const TOOLS = [
  tool("file_read"), tool("file_write"), tool("ask_user"), tool("show_plan"), tool("unity_compile", { requiresBridge: true }),
  tool("dotnet_build"), tool("dotnet_test"), tool("shell_exec"), tool("zz_last", { isReadOnly: true }), tool("aa_first"),
];
const RECORD: Record<string, any> = {
  unity_compile: { readOnly: true, available: false, availabilityReason: "the editor is not connected" },
  aa_first: { readOnly: false, available: false },
  shell_exec: { readOnly: false, available: false, availabilityReason: "" },
  zz_last: { readOnly: true, controlPlaneOnly: true },
};

const entries = (o: any) => [...o.toolMetadataByName.entries()].map(([name, m]: any) => [name, JSON.parse(JSON.stringify(m))]);
const state = (o: any, names: string[]) => ({
  definitions: o.buildWorkerToolDefinitions({ type: "analysis", complexity: "simple", criticality: "low" }),
  offered: o.offeredToolNames(),
  verdicts: names.map((n) => [n, JSON.parse(JSON.stringify(o.toolOfferedNow(n)))]),
});

for (const [name, readOnly, record] of [["plain", false, null], ["recorded metadata", false, RECORD], ["read only", true, RECORD]] as const) {
  rec.case(`tools ${name}`, "tools", { readOnly, tools: TOOLS, record }, () => {
    logs();
    const o = make({ readOnly, tools: TOOLS, record });
    const names = [...TOOLS.map((t) => t.name), "nothing_registered"];
    const registered = entries(o);
    const held = o.toolDefinitions.map((d: any) => d.name);
    const first = state(o, names);
    const second = state(o, names);
    o.removeTool("file_read");
    o.addTool(tool("late_tool"), { readOnly: true });
    o.addTool(tool("file_write", { description: "again" }), { readOnly: true });
    const after = state(o, names.concat("late_tool"));
    return { registered, held, first, second, later: entries(o), heldLater: o.toolDefinitions.map((d: any) => d.name), after, logs: logs() };
  });
}

// A registry's own map is read as it is at the time of asking.
rec.case("tools live availability", "live", { tools: TOOLS, record: RECORD }, () => {
  const live = new Map(Object.entries(RECORD).map(([k, v]) => [k, { ...v }]));
  const o = build({ tools: TOOLS, toolMetadataByName: live });
  const registered = entries(o);
  const held = o.toolDefinitions.map((d: any) => d.name);
  const before = state(o, TOOLS.map((t) => t.name));
  live.set("unity_compile", { readOnly: true, available: true });
  live.set("file_read", { readOnly: true, available: false, availabilityReason: "gone" });
  live.set("aa_first", { readOnly: false, available: false, availabilityReason: "live reason" });
  return { registered, held, before, after: state(o, TOOLS.map((t) => t.name)) };
});

// The breaker: a script of calls with their answers.
const calls: any[] = [];
for (let i = 0; i < 3; i++) calls.push(["error", "s", "file_read", "a.cs"]);
calls.push(["broken", "s", "file_read", "a.cs", 1000], ["broken", "s", "file_read", "b.cs", 1000], ["broken", "other", "file_read", "a.cs", 1000]);
calls.push(["broken", "s", "file_read", "a.cs", 31_000], ["broken", "s", "file_read", "a.cs", 61_000], ["broken", "s", "file_read", "a.cs", 61_001]);
calls.push(["error", "s", "file_read", "a.cs"], ["broken", "s", "file_read", "a.cs", 61_002]);
for (let i = 0; i < 9; i++) calls.push(["error", "s", "file_read", `f${i}`]);
calls.push(["broken", "s", "file_read", "zzz", 61_003], ["broken", "s", "file_read", null, 61_003], ["ok", "s", "file_read", "a.cs"], ["broken", "s", "file_read", "a.cs", 61_004]);
for (let i = 0; i < 3; i++) calls.push(["error", "s", "grep", null]);
calls.push(["broken", "s", "grep", null, 0], ["broken", "s", "grep", "", 5], ["broken", "s", "grep", null, 100_000], ["broken", "s", "grep", null, 100_001], ["ok", "s", "grep", null], ["broken", "s", "grep", null, 100_002], ["ok", "s", "never", "x"], ["broken", "s", "file_read", "f1", 200_000]);
rec.case("breaker", "breaker", { calls }, () => {
  const o = build();
  return calls.map(([op, scope, name, target, now]) => {
    if (op === "broken") return o.toolIsCircuitBroken(scope, name, target ?? undefined, now);
    o.trackToolError(scope, name, op === "error", target ?? undefined);
    return o.toolConsecutiveErrors.size;
  });
});

const grants = [["a", ["/x/one.txt", "/x/two.txt"]], ["a", ["/x/two.txt", "/x/three.txt"]], ["b", []], ["b", ["/y"]], ["c", Array.from({ length: 70 }, (_, i) => `/many/${i}`)], ["a", ["/x/four"]]] as Array<[string, string[]]>;
for (let i = 0; i < 260; i++) grants.push([`chat-${i}`, [`/p/${i}`]]);
rec.case("paths", "paths", { grants }, () => {
  const o = build();
  for (const [chat, paths] of grants) o.seedUserAuthorizedPaths(chat, paths);
  return {
    store: [...o.authorizationStore().entries()],
    snapshots: ["a", "b", "c", "none"].map((c) => [...o.userAuthorizedPathsSnapshot(c)]),
  };
});

rec.write();

// Arguments that are not an object, as the original takes them: the judge of a chat's writes,
// a synthesized chain (run directly and through the orchestrator), and the offsets of a read
// the vault serves.
import { mkdirSync, mkdtempSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { CompositeTool } from "../../../../src/learning/chains/composite-tool.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";

createLogger("error", join(tmpdir(), "agt3.log"));
pin({ now: 1_800_000_000_000, seed: 3 });
const rec = recorder("W8-AGT3-follow-up");

const root = realpathSync(mkdtempSync(join(tmpdir(), "agt3-")));
const project = join(root, "project");
mkdirSync(join(project, "src"), { recursive: true });
const SOURCE = "one\ntwo\nthree\nfour\nfive";
writeFileSync(join(project, "src", "a.ts"), SOURCE);

const trace: unknown[] = [];
const tool = (name: string, readOnly: boolean) => ({
  name,
  description: name,
  inputSchema: { type: "object", properties: {} },
  metadata: { readOnly },
  execute: async (input: unknown) => {
    trace.push(["ran", name, input]);
    return { content: `${name} ran` };
  },
});

function orchestrator(tools: unknown[], extra: Record<string, unknown> = {}): any {
  const provider = { name: "mock", capabilities: { toolCalling: true }, chat: async () => ({}) };
  return new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      shutdown: () => {},
    },
    tools,
    channel: {
      name: "cli",
      sendText: async () => {},
      sendMarkdown: async () => {},
      requestConfirmation: async (request: { question: string; details?: string }) => {
        trace.push(["asked", request.question, request.details]);
        return "Yes";
      },
    },
    projectPath: project,
    readOnly: false,
    requireConfirmation: true,
    ...extra,
  } as never);
}

// A function read off a prototype is recorded as the `undefined` JSON would drop.
const plain = (value: any): any =>
  typeof value === "function" ? undefined
  : Array.isArray(value) ? value.map(plain)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, plain(v)]))
  : value;
const call = async (orch: any, name: string, input: unknown, mode: string) => {
  trace.length = 0;
  const [result] = await orch.executeToolCalls("chat1", [{ id: "tc1", name, input }], { mode });
  return { content: result.content, isError: result.isError ?? false, trace: [...trace] };
};

const INPUTS: Array<[string, unknown]> = [
  ["null", null],
  ["number", 5],
  ["boolean", true],
  ["string", "abc"],
  ["empty string", ""],
  ["list", ["src/a.ts", "x"]],
  ["empty list", []],
  ["empty object", {}],
];

// The judge of a chat request's writes.
const JUDGED = [
  "patch_thing", "thing_delete", "git_push", "git_reset", "git_stash", "git_branch", "git_commit",
  "browser_automation", "vault_write_note", "rag_index", "file_delete_directory", "file_write",
  "file_delete", "file_rename", "shell_exec",
];
for (const name of JUDGED) {
  for (const mode of ["interactive", "background"]) {
    for (const [label, input] of INPUTS.filter(([label]) => ["null", "number", "list"].includes(label))) {
      await rec.caseAsync(`write ${name} ${mode} ${label}`, "write", { name, mode, input }, () =>
        call(orchestrator([tool(name, false)]), name, input, mode),
      );
    }
  }
}

// Synthesized chains.
const MAPPINGS = [
  { stepIndex: 0, parameterName: "fixed", source: "constant", defaultValue: "k" },
  { stepIndex: 0, parameterName: "path", source: "userInput", sourceKey: "path" },
  { stepIndex: 1, parameterName: "first", source: "userInput", sourceKey: "0" },
  { stepIndex: 1, parameterName: "count", source: "userInput", sourceKey: "length", defaultValue: 7 },
];
const CONSTANT_ONLY = [{ stepIndex: 0, parameterName: "fixed", source: "constant", defaultValue: "k" }];
// The first step runs before the second one looks at what was given.
const LATER = [...CONSTANT_ONLY, ...MAPPINGS.filter((m) => m.stepIndex === 1)];
// What `in` finds on an array, and on an object.
const KEYS = ["0", "01", "1", "2", "length", "push", "map", "at", "toString", "constructor", "__proto__", "absent"];
const sequence = ["step_one", "step_two"];
const step = (stepId: string, toolName: string, dependsOn: string[]) => ({ stepId, toolName, dependsOn, reversible: false });
function chain(shape: string, mappings: unknown[]): CompositeTool {
  const base = { toolSequence: sequence, parameterMappings: mappings, successRate: 1, occurrences: 3 };
  const chainMetadata =
    shape === "v1"
      ? base
      : { ...base, version: 2, isFullyReversible: false, steps: [step("s0", "step_one", []), step("s1", "step_two", shape === "v2" ? ["s0"] : [])] };
  const registry = {
    has: () => true,
    execute: async (name: string, input: unknown) => {
      trace.push(["ran", name, input]);
      return { content: `${name} ran` };
    },
  };
  return new CompositeTool(
    {
      name: "read_both",
      description: "read_both",
      inputSchema: {},
      chainMetadata,
      resilienceConfig: { rollbackEnabled: false, parallelEnabled: shape === "dag", maxParallelBranches: 4, compensationTimeoutMs: 5000 },
    } as never,
    registry as never,
    { emit: (event: string, payload: { success: boolean }) => trace.push(["event", event, payload.success]) } as never,
  );
}
for (const shape of ["v1", "v2", "dag"]) {
  for (const [mapped, mappings] of [["user", MAPPINGS], ["constant", CONSTANT_ONLY], ["later", LATER]] as const) {
    for (const [label, input] of [...INPUTS, ["false", false], ["fraction", -2.5], ["huge", 1e21], ["long", "é ".repeat(40)]] as Array<[string, unknown]>) {
      const given = { shape, mapped, mappings, input };
      rec.case(`plan ${shape} ${mapped} ${label}`, "plan", given, () => chain(shape, mappings).plannedOperations(input as never));
      await rec.caseAsync(`run ${shape} ${mapped} ${label}`, "run", given, async () => {
        trace.length = 0;
        try {
          const result = await chain(shape, mappings).execute(input as never, {} as never);
          return { content: result.content, isError: result.isError ?? false, trace: [...trace] };
        } catch (error: any) {
          return { thrown: error.message, trace: [...trace] };
        }
      });
    }
  }
}
for (const key of KEYS) {
  for (const [label, input] of [["list", ["x", "y"]], ["empty list", []], ["empty object", {}]] as Array<[string, unknown]>) {
    for (const fallback of [undefined, "kept"]) {
      const mappings = [{ stepIndex: 0, parameterName: "got", source: "userInput", sourceKey: key, ...(fallback ? { defaultValue: fallback } : {}) }];
      const given = { shape: "v1", mapped: "key", mappings, input };
      const name = `key ${key} ${label} ${fallback ?? "none"}`;
      rec.case(`plan ${name}`, "plan", given, () => plain(chain("v1", mappings).plannedOperations(input as never)));
      await rec.caseAsync(`run ${name}`, "run", given, async () => {
        trace.length = 0;
        const result = await chain("v1", mappings).execute(input as never, {} as never);
        return { content: result.content, isError: result.isError ?? false, trace: plain(trace) };
      });
    }
  }
}
for (const writes of [false, true]) {
  for (const mode of ["interactive", "background"]) {
    for (const [mapped, mappings] of [["user", MAPPINGS], ["constant", CONSTANT_ONLY]] as const) {
      for (const [label, input] of INPUTS.filter(([label]) => ["null", "number", "list", "empty object"].includes(label))) {
        await rec.caseAsync(`chain ${writes ? "writing" : "reading"} ${mode} ${mapped} ${label}`, "chain", { writes, mode, mappings, input }, () => {
          const composite = chain("v1", mappings);
          const orch = orchestrator([tool("step_one", !writes), tool("step_two", !writes)]);
          orch.addTool(composite, { readOnly: !writes, controlPlaneOnly: false, requiresBridge: false });
          return call(orch, "read_both", input, mode);
        });
      }
    }
  }
}

// A read the vault answers.
const st = statSync(join(project, "src", "a.ts"));
const vault = {
  id: "vault-1",
  rootPath: project,
  listFiles: () => [{ path: "src/a.ts", mtimeMs: st.mtimeMs, size: st.size }],
  readFile: async () => SOURCE,
  findSymbolsByName: async () => [],
};
const NUMBERS: Array<[string, unknown]> = [
  ["absent", undefined], ["null", null], ["word", "abc"], ["object", {}], ["list", []], ["two entries", [1, 2]],
  ["digits", "3"], ["true", true], ["zero", 0], ["negative", -1], ["half", 2.5], ["two", 2], ["beyond", 100],
];
for (const [offsetLabel, offset] of NUMBERS) {
  for (const [limitLabel, limit] of NUMBERS) {
    const input: Record<string, unknown> = { path: "src/a.ts" };
    if (offset !== undefined) input["offset"] = offset;
    if (limit !== undefined) input["limit"] = limit;
    await rec.caseAsync(`vault offset ${offsetLabel} limit ${limitLabel}`, "vault", input, () =>
      call(orchestrator([tool("file_read", true)], { vaultRegistry: { resolveVaultForPath: () => vault } }), "file_read", input, "interactive"),
    );
  }
}

rec.write();

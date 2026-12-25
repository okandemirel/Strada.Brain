// Records what the tool chain modules do, for `crates/sb-learning/tests/lrn4_replay.rs`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-learning/W5-LRN4/record.ts \
//        rust/fixtures/sb-learning/W5-LRN4/scenarios.json
//
// A case is a world (tools, stored instincts, trajectories, provider replies) and a list of calls
// on the original over fakes of its collaborators. The result is everything the fakes saw, in
// order: their calls, the events, the log lines and each call's outcome. A "ticker" counts
// microtasks beside a call, so that an await added or lost moves a line. Drawn instinct ids are
// renamed by first sight. With SB_SEED set, other inputs are drawn (the held-out run).
import { tmpdir } from "node:os";
import { join } from "node:path";
import { installProviderUsageLedger } from "../../../../src/agents/providers/billed-call.js";
import { ChainDetector } from "../../../../src/learning/chains/chain-detector.js";
import { ChainManager } from "../../../../src/learning/chains/chain-manager.js";
import { ChainSynthesizer } from "../../../../src/learning/chains/chain-synthesizer.js";
import { ChainValidator } from "../../../../src/learning/chains/chain-validator.js";
import { CompositeTool } from "../../../../src/learning/chains/composite-tool.js";
import { ConfidenceScorer } from "../../../../src/learning/scoring/confidence-scorer.js";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const T0 = 2_000_000_000_000;
let now = T0;
Date.now = () => now;

let trace: unknown[] = [];
const plain = (v: unknown): any => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
const note = (...entry: unknown[]): void => void trace.push(plain(entry));

createLogger("debug", join(tmpdir(), "record.log"));
const log = getLogger() as any;
for (const level of ["debug", "info", "warn", "error"]) {
  log[level] = (message: unknown, meta?: unknown) => {
    // The process's logger keeps no empty meta.
    note("log", level, message, meta && JSON.stringify(meta) !== "{}" ? meta : null);
    return log;
  };
}
installProviderUsageLedger({
  record: (served: unknown, billing: any) => note("billed", served, billing.purpose, billing.ownerless),
});

// Timers of the manager are held and fired by the "advance" call.
let interval: { ms: number; fire: () => void; next: number } | null = null;
let elapsed = 0;
const realSetInterval = globalThis.setInterval;
const realClearInterval = globalThis.clearInterval;
(globalThis as any).setInterval = (fire: () => void, ms: number) => (interval = { ms, fire, next: elapsed + ms });
(globalThis as any).clearInterval = (handle: unknown) => {
  if (handle === interval) interval = null;
  else realClearInterval(handle as never);
};
void realSetInterval;

const ticks = async (n: number): Promise<void> => {
  for (let i = 0; i < n; i++) await null;
};

function makeWorld(world: any) {
  const tools = new Map<string, any>();
  const metas = new Map<string, any>();
  const fails = new Set<string>(world.fail ?? []);
  const failing = (what: string) => {
    if (fails.has(what)) throw new Error(`${what} failed`);
  };
  for (const spec of world.tools) {
    let calls = 0;
    tools.set(spec.name, {
      name: spec.name,
      execute: (input: unknown) => {
        note("call", spec.name, input);
        const b = spec.runs[Math.min(calls++, spec.runs.length - 1)];
        now += b.ms ?? 0;
        if (b.hang) return new Promise(() => {});
        return (async () => {
          await ticks(b.ticks ?? 0);
          note("done", spec.name);
          if (b.throws !== undefined) throw new Error(b.throws);
          return { content: b.content ?? "", ...(b.isError === undefined ? {} : { isError: b.isError }) };
        })();
      },
    });
    if (spec.meta) metas.set(spec.name, { name: spec.name, ...spec.meta });
  }
  const registry = {
    has: (name: string) => (note("has", name), tools.has(name)),
    get: (name: string) => (note("get", name), tools.get(name)),
    getMetadata: (name: string) => (note("getMetadata", name), metas.get(name)),
    registerOrUpdate: (tool: any, meta: any) => {
      note("register", tool.name, tool.description, tool.inputSchema, meta);
      failing("register");
      tools.set(tool.name, tool);
      metas.set(tool.name, { name: tool.name, ...meta });
    },
    unregister: (name: string) => (note("unregister", name), metas.delete(name), tools.delete(name)),
    execute: (name: string, input: unknown, context: unknown) => {
      note("execute", name, input);
      const tool = tools.get(name);
      if (!tool) return Promise.resolve({ content: `no tool ${name}`, isError: true });
      return tool.execute(input, context);
    },
  };

  const instincts: any[] = structuredClone(world.instincts ?? []);
  const storage = {
    getInstincts: (filter: any) => {
      note("getInstincts", filter);
      failing("getInstincts");
      return structuredClone(instincts.filter((i) => !filter.status || i.status === filter.status));
    },
    getInstinct: (id: string) => {
      note("getInstinct", id);
      return structuredClone(instincts.find((i) => i.id === id)) ?? null;
    },
    createInstinct: (instinct: any) => {
      note("createInstinct", instinct);
      failing("createInstinct");
      instincts.push(structuredClone(instinct));
    },
    updateInstinct: (instinct: any) => {
      note("updateInstinct", instinct.id, instinct.status, instinct.confidence, instinct.stats, instinct.updatedAt, instinct.bayesianAlpha, instinct.bayesianBeta);
      failing("updateInstinct");
      const at = instincts.findIndex((i) => i.id === instinct.id);
      if (at >= 0) instincts[at] = structuredClone(instinct);
    },
    getTrajectories: (query: any) => {
      note("getTrajectories", query);
      failing("getTrajectories");
      return (world.trajectories ?? []).map((t: any, i: number) => ({
        id: `t${i}`,
        steps: t.steps.map((s: any, n: number) => ({
          stepNumber: n,
          toolName: s.tool,
          input: s.input ?? {},
          result: { kind: s.ok === false ? "error" : "success", output: "" },
          timestamp: 0,
          durationMs: 1,
        })),
        outcome: { success: t.success },
      }));
    },
  };

  const eventBus = { emit: (name: string, payload: unknown) => note("event", name, payload) };
  const orchestrator = {
    addTool: (tool: any, meta: any) => {
      note("addTool", tool.name, meta && { readOnly: meta.readOnly, controlPlaneOnly: meta.controlPlaneOnly, requiresBridge: meta.requiresBridge });
      failing("addTool");
    },
    removeTool: (name: string) => {
      note("removeTool", name);
      failing("removeTool");
    },
  };

  const config = world.config;
  const detector = new ChainDetector(storage as never, config);
  const synthesizer = new ChainSynthesizer(storage as never, registry as never, eventBus as never, config);
  const replies: any[] = world.replies ?? [];
  let asked = 0;
  if (!world.noProvider) {
    synthesizer.setProvider({
      name: "fake",
      capabilities: {},
      chat: async (system: string, messages: any[], offered: unknown[]) => {
        note("chat", system.length, system.slice(0, 40), messages, offered);
        const reply = replies[Math.min(asked++, replies.length - 1)];
        await ticks(reply?.ticks ?? 1);
        if (!reply || reply.throws !== undefined) throw new Error(reply?.throws ?? "no reply");
        return { text: reply.text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
      },
    } as never);
  }
  let manager: ChainManager;
  const validator = new ChainValidator({
    storage: storage as never,
    confidenceScorer: new ConfidenceScorer(),
    eventBus: eventBus as never,
    updateInstinctStatus: (instinct: any) => {
      note("updateStatus", instinct.id, instinct.confidence);
      if (instinct.confidence < (world.deprecateBelow ?? -1)) {
        const held = instincts.find((i) => i.id === instinct.id);
        if (held) held.status = "deprecated";
      }
    },
    onChainDeprecated: (name: string) => {
      note("deprecated", name);
      manager.handleChainDeprecated(name);
    },
    maxAgeDays: config.maxAgeDays,
  });
  manager = new ChainManager(
    detector,
    synthesizer,
    registry as never,
    storage as never,
    orchestrator,
    eventBus as never,
    config,
    world.noValidator ? undefined : validator,
  );
  return { tools, registry, detector, synthesizer, validator, manager, eventBus };
}

const context = { projectPath: "/p", workingDirectory: "/p", readOnly: false };

async function run(input: any): Promise<unknown[]> {
  now = T0;
  trace = [];
  interval = null;
  elapsed = 0;
  const w = makeWorld(input.world);
  for (const step of input.ops) {
    note("op", step.op);
    now += 7;
    try {
      let out: unknown;
      let ticker: Promise<void> | undefined;
      const beside = () => {
        if (step.ticker) {
          ticker = (async () => {
            for (let i = 0; i < step.ticker; i++) {
              await null;
              note("tick", i);
            }
          })();
        }
      };
      switch (step.op) {
        case "composite": {
          const tool = new CompositeTool(step.meta, w.registry as never, w.eventBus as never);
          w.tools.set(tool.name, tool);
          break;
        }
        case "execute": {
          const p = w.tools.get(step.name).execute(step.input, context);
          beside();
          out = await p;
          break;
        }
        case "plan":
          out = w.tools.get(step.name).plannedOperations(step.input);
          break;
        case "detect":
          out = w.detector.detect().map((c: any) => ({
            toolNames: c.toolNames,
            occurrences: c.occurrences,
            successCount: c.successCount,
            key: c.key,
            samples: c.sampleSteps.map((s: any[]) => s.map((x) => [x.toolName, x.input])),
          }));
          break;
        case "synthesize": {
          const p = w.synthesizer.synthesize(step.candidates);
          beside();
          out = (await p).map((t) => [t.name, t.description, t.inputSchema, t.toolSequence]);
          break;
        }
        case "start": {
          const p = w.manager.start();
          beside();
          await p;
          break;
        }
        case "stop":
          w.manager.stop();
          break;
        case "advance": {
          const end = elapsed + step.ms;
          while (interval && interval.next <= end) {
            elapsed = interval.next;
            interval.next += interval.ms;
            interval.fire();
            await new Promise((r) => setImmediate(r));
          }
          elapsed = end;
          break;
        }
        case "cycle": {
          const p = w.manager.runDetectionCycle();
          beside();
          await p;
          break;
        }
        case "removed":
          w.manager.handleToolRemoved(step.tool);
          break;
        case "deprecated":
          w.manager.handleChainDeprecated(step.chain);
          break;
        case "validate":
          w.validator.validatePostSynthesis(step.name, step.sequence, step.id);
          break;
        case "executed":
          w.validator.handleChainExecuted(step.event);
          break;
        default:
          throw new Error(`unknown op ${step.op}`);
      }
      await ticker;
      note("ok", out ?? null);
    } catch (error: any) {
      note("err", error.name, error.message);
    }
    await new Promise((r) => setImmediate(r));
  }
  w.manager.stop();
  const seen = new Map<string, string>();
  const text = JSON.stringify(trace).replace(/instinct_[0-9a-f-]{36}/g, (id) => {
    if (!seen.has(id)) seen.set(id, `instinct_#${seen.size}`);
    return seen.get(id)!;
  });
  return JSON.parse(text);
}

// ─── Inputs ──────────────────────────────────────────────────────────────────

const next = random(Number(process.env.SB_SEED ?? 20261225));
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

const TOOLS = ["file_read", "file_write", "shell_exec", "vault_search", "a,b", "x y", "İz😀"];
const FIELDS = ["path", "content", "result", "n", "toString", "constructor", "__proto__", "hasOwnProperty", "0", "10", "2", "a.b", ""];
const CONTENTS = [
  '{"path":"a.txt","content":"hi","n":3}',
  '{"0":"z","10":1,"2":true,"constructor":"c","__proto__":{"x":1},"prototype":2,"a.b":null}',
  '["x","y","z"]',
  "plain text",
  "42",
  "null",
  '"quoted"',
  "{broken",
  '{"result":{"deep":[1,2]},"toString":"mine"}',
  "",
  "token sk-" + "ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 " + "😀".repeat(120),
  "😀".repeat(99) + "a" + "😀".repeat(5),
];

const runs = (hang: boolean) =>
  some(1 + int(2), () => ({
    ms: int(20),
    ticks: int(5),
    content: pick(CONTENTS),
    ...(chance(0.18) ? { isError: true } : chance(0.3) ? { isError: false } : {}),
    ...(chance(0.04) ? { throws: "boom" } : {}),
    ...(hang && chance(0.15) ? { hang: true } : {}),
  }));

const toolSpec = (name: string, hang = false) => ({
  name,
  runs: runs(hang),
  ...(chance(0.8)
    ? {
        meta: {
          category: chance(0.1) ? "composite" : "code",
          dangerous: chance(0.35),
          requiresConfirmation: chance(0.3),
          readOnly: chance(0.35),
          controlPlaneOnly: chance(0.2),
          requiresBridge: chance(0.2),
        },
      }
    : {}),
});

const config = () => ({
  enabled: chance(0.92),
  minOccurrences: 1 + int(3),
  successRateThreshold: pick([0, 0.5, 0.7, 1]),
  maxActive: pick([0, 1, 2, 10]),
  maxAgeDays: pick([1, 30]),
  llmBudgetPerCycle: pick([0, 1, 3, 5]),
  minChainLength: 2 + int(2),
  maxChainLength: 3 + int(3),
  detectionIntervalMs: pick([1, 60000, 90000]),
  resilience: {
    rollbackEnabled: chance(0.6),
    parallelEnabled: chance(0.55),
    maxParallelBranches: 1 + int(4),
    compensationTimeoutMs: pick([1, 5]),
  },
});

const mapping = (steps: number) => {
  const source = pick(["userInput", "previousOutput", "constant"]);
  const key = chance(0.3) ? `step_${int(steps)}.${pick(FIELDS)}` : pick(FIELDS);
  return {
    stepIndex: int(steps + 1),
    parameterName: pick([...FIELDS, "p", "q", "r"]),
    source,
    ...(chance(0.8) ? { sourceKey: key } : {}),
    ...(chance(0.3) ? { defaultValue: pick([null, 0, "d", { k: [1] }, false]) } : {}),
  };
};

const compensation = (names: readonly string[]) => ({
  toolName: pick([...names, "undo_a", "undo_b", "missing_tool"]),
  inputMappings: Object.fromEntries(some(int(3), () => [pick(["target", "p", "q", "0"]), pick(FIELDS)])),
});

function v2Steps(sequence: string[], names: readonly string[]) {
  const shape = pick(["chain", "fan", "diamond", "random", "random"]);
  const steps = sequence.map((toolName, i) => ({
    stepId: `step_${i}`,
    toolName,
    dependsOn:
      shape === "chain" ? (i ? [`step_${i - 1}`] : [])
      : shape === "fan" ? []
      : shape === "diamond" ? (i ? ["step_0"] : [])
      : some(i, (j) => `step_${j}`).filter(() => chance(0.35)),
    reversible: chance(0.6),
    ...(chance(0.6) ? { compensatingAction: compensation(names) } : {}),
  }));
  if (chance(0.06)) steps[0]!.dependsOn = [`step_${sequence.length - 1}`];
  if (chance(0.04)) steps[0]!.dependsOn = ["nowhere"];
  if (chance(0.05)) steps[1]!.stepId = chance(0.5) ? "step_0" : "";
  return steps;
}

const chainData = (sequence: string[], names: readonly string[], v2: boolean) => ({
  ...(v2 ? { version: 2 } : {}),
  toolSequence: sequence,
  ...(v2 ? { steps: v2Steps(sequence, names), isFullyReversible: chance(0.65) } : {}),
  parameterMappings: some(int(7), () => mapping(sequence.length)),
  successRate: pick([0, 0.4, 0.9, 1]),
  occurrences: 1 + int(9),
  ...(chance(0.5) ? { description: pick(["Reads and writes a file", "Does it [rollback-capable] already"]) } : {}),
});

const userInput = () => Object.fromEntries(some(int(5), () => [pick([...FIELDS.filter((f) => f !== "__proto__"), "p"]), pick(["u", 1, null, { o: 1 }, [2]])]));

function composite(i: number) {
  const names = some(2 + int(3), () => pick(TOOLS));
  const sequence = some(2 + int(4), () => pick(names));
  const world = {
    tools: [...new Set(names), "undo_a", "undo_b"].filter(() => !chance(0.02)).map((n) => toolSpec(n, n.startsWith("undo"))),
    config: config(),
  };
  const meta = {
    name: "my_chain",
    description: "A chain",
    inputSchema: {},
    chainMetadata: chainData(sequence, names, chance(0.75)),
    ...(chance(0.95) ? { resilienceConfig: config().resilience } : {}),
  };
  const call = userInput();
  return {
    world,
    ops: [
      { op: "composite", meta },
      { op: "plan", name: "my_chain", input: call },
      { op: "execute", name: "my_chain", input: call, ticker: 40 },
      ...(i % 3 === 0 ? [{ op: "execute", name: "my_chain", input: userInput(), ticker: 25 }] : []),
    ],
  };
}

const trajectories = (names: readonly string[]) => {
  const motif = some(2 + int(3), () => pick(names));
  return some(int(9), () => {
    const steps = [...some(int(3), () => pick(names)), ...(chance(0.75) ? motif : []), ...some(int(2), () => pick(names))];
    return {
      steps: steps.map((tool) => ({ tool, ok: !chance(0.12), ...(chance(0.3) ? { input: { path: pick(CONTENTS), n: int(9) } } : {}) })),
      success: !chance(0.25),
    };
  });
};

function reply(names: readonly string[]) {
  const length = 2 + int(2);
  const sequence = some(length, () => pick(names));
  const base = {
    name: pick(["read_then_write", "scan_and_edit", "file_read", "ab", "Bad Name", "third_chain"]),
    description: pick(["Reads a file and then writes it", "short", "Searches the vault, then runs it 😀"]),
    parameterMappings: some(int(4), () => mapping(length)),
    ...(chance(0.4) ? { inputSchema: { type: "object", properties: { path: { type: "string" } } } } : {}),
  };
  const v2 = { ...base, steps: v2Steps(sequence, names), isFullyReversible: chance(0.5), extra: 1 };
  const body = JSON.stringify(chance(0.65) ? v2 : base);
  const text = pick([body, "```json\n" + body + "\n```", "```\n" + body + "```", "  " + body + "\n", "not json", "```json\n\n```", `Here: ${body}`]);
  return chance(0.05) ? { throws: "provider down" } : { text, ticks: 1 + int(3) };
}

/** A reply whose steps run exactly `sequence`. */
function matching(sequence: string[], names: readonly string[]) {
  const steps = v2Steps(sequence, names);
  const order = [...steps.keys()].sort(() => next() - 0.5);
  return {
    text: JSON.stringify({
      name: pick(["read_then_write", "scan_and_edit", "third_chain"]),
      description: "Reads a file and then writes it",
      parameterMappings: some(int(4), () => mapping(sequence.length)),
      steps: chance(0.5) ? steps : order.map((i) => steps[i]),
      isFullyReversible: true,
    }),
  };
}

const candidate = (sequence: string[]) => ({
  toolNames: sequence,
  occurrences: 1 + int(6),
  successCount: int(7),
  sampleSteps: some(int(3), () => sequence.map((toolName) => ({ toolName, input: chance(0.5) ? { path: pick(CONTENTS).repeat(1 + int(9)) } : {} }))),
  key: sequence.join(","),
});

function synthesis() {
  const names = some(2 + int(2), () => pick(TOOLS));
  const candidates = some(1 + int(3), () => candidate(some(2 + int(2), () => pick([...names, ...(chance(0.05) ? ["gone_tool"] : [])]))));
  return {
    world: {
      tools: [...new Set(names), "undo_a"].map((n) => toolSpec(n)),
      config: { ...config(), maxActive: pick([1, 2, 10, 10]), llmBudgetPerCycle: pick([1, 3, 3]) },
      replies: candidates.map((c) => (chance(0.5) ? matching(c.toolNames, names) : reply(names))),
      instincts: chance(0.3) ? [stored("active", "read_then_write", ["file_read", "file_write"], "garbage")] : [],
      ...(chance(0.05) ? { noProvider: true } : {}),
      ...(chance(0.12) ? { fail: [pick(["createInstinct", "register", "getInstincts"])] } : {}),
    },
    ops: [{ op: "synthesize", candidates, ticker: 30 }],
  };
}

let serial = 0;
function stored(status: string, name: string, sequence: string[], action: string) {
  return {
    id: `instinct_stored${serial++}`,
    name,
    type: "tool_chain",
    status,
    confidence: pick([0.1, 0.31, 0.5, 0.95]),
    triggerPattern: sequence.join(","),
    action,
    contextConditions: [],
    stats: { timesSuggested: int(9), timesApplied: int(5), timesFailed: int(5), successRate: 0.5, averageExecutionMs: 0 },
    createdAt: T0 - 1000,
    updatedAt: T0 - 1000,
    sourceTrajectoryIds: [],
    tags: [],
  };
}

function lifecycle() {
  const names = some(2 + int(2), () => pick(TOOLS));
  const chains = ["read_then_write", "scan_and_edit", "third_chain", "old_chain"];
  const instincts = some(int(4), () => {
    const sequence = some(2 + int(2), () => pick([...names, ...(chance(0.08) ? ["gone_tool"] : [])]));
    const action = pick([
      () => JSON.stringify(chainData(sequence, names, true)),
      () => JSON.stringify(chainData(sequence, names, false)),
      () => JSON.stringify({ ...chainData(sequence, names, true), steps: v2Steps([...names, ...names].slice(0, 2), names) }),
      () => pick(["not json", "{}", "[1]", '"x"', ""]),
    ])();
    return stored(pick(["active", "active", "proposed", "permanent", "deprecated", "quarantined"]), pick(chains), sequence, action);
  });
  const some_chain = () => pick(chains);
  const op = () =>
    pick([
      () => ({ op: "cycle", ticker: 30 }),
      () => ({ op: "removed", tool: pick([...names, "gone_tool", "undo_a"]) }),
      () => ({ op: "deprecated", chain: some_chain() }),
      () => ({ op: "advance", ms: pick([59999, 60000, 90000, 200000]) }),
      () => ({ op: "validate", name: some_chain(), sequence: some(2, () => pick(names)), id: instincts.length ? pick(instincts).id : "none" }),
      () => ({
        op: "executed",
        event: {
          chainName: some_chain(),
          success: chance(0.5),
          ...(chance(0.4) ? { rollbackReport: { finalState: pick(["fully_rolled_back", "partially_rolled_back", "rollback_failed"]) } } : {}),
        },
      }),
      () => ({ op: "execute", name: some_chain(), input: userInput(), ticker: 10 }),
      () => ({ op: "plan", name: some_chain(), input: userInput() }),
    ])();
  return {
    world: {
      tools: [...new Set(names), "undo_a", "undo_b"].map((n) => toolSpec(n)),
      config: config(),
      instincts,
      trajectories: trajectories(names),
      replies: some(3, () => (chance(0.7) ? matching(some(2, () => pick(names)), names) : reply(names))),
      deprecateBelow: pick([0.3, 0.6]),
      ...(chance(0.2) ? { noValidator: true } : {}),
      ...(chance(0.12) ? { fail: [pick(["getInstincts", "getTrajectories", "addTool", "removeTool", "updateInstinct", "register"])] } : {}),
    },
    ops: [{ op: "detect" }, { op: "start", ticker: 5 }, ...some(1 + int(6), op), { op: "stop" }, { op: "advance", ms: 200000 }],
  };
}

/** A cycle whose detected chain the reply matches, then what can happen to the new tool. */
function synthesized() {
  const sequence = some(2 + int(2), () => pick(TOOLS));
  const names = [...new Set(sequence)];
  return {
    world: {
      tools: [...names, "undo_a", "undo_b"].map((n) => toolSpec(n)),
      config: { ...config(), enabled: true, minOccurrences: 2, successRateThreshold: 0.5, maxActive: 10, llmBudgetPerCycle: 3, minChainLength: 2, maxChainLength: sequence.length },
      trajectories: some(2 + int(4), () => ({ steps: sequence.map((tool) => ({ tool, ok: !chance(0.5) })), success: !chance(0.15) })),
      replies: [matching(sequence, names)],
      deprecateBelow: 0.45,
    },
    ops: [
      { op: "start" },
      { op: "advance", ms: 90000 },
      { op: "cycle" },
      { op: "plan", name: "read_then_write", input: userInput() },
      { op: "execute", name: "read_then_write", input: userInput(), ticker: 20 },
      { op: "executed", event: { chainName: "read_then_write", success: false, rollbackReport: { finalState: "rollback_failed" } } },
      { op: "removed", tool: sequence[0] },
      { op: "cycle" },
    ],
  };
}

const out = recorder("sb-learning/W5-LRN4");
const groups: Array<[string, number, (i: number) => unknown]> = [
  ["composite", 420, composite],
  ["synthesis", 120, synthesis],
  ["lifecycle", 160, lifecycle],
  ["synthesized", 40, synthesized],
];
for (const [name, count, make] of groups) {
  for (let i = 0; i < count; i++) {
    const input = plain(make(i));
    await out.caseAsync(`${name} ${i}`, "world", input, () => run(input));
  }
}
out.write();

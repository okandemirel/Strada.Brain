import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { fakeProbeEndpoint, PROBE_ARGUMENTS, PROBE_SUMMARY, type FakeBehaviour } from "../../../tests/helpers/probe-endpoint.js";
import { createLogger } from "../../../utils/logger.js";
import { ToolRegistry } from "../../../core/tool-registry.js";
import { createProvider } from "../provider-registry.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import { MAX_PROBE_CALLS, PROBE_MAX_TOKENS, PROBE_RETRY_MAX_TOKENS, PROBE_TOOL, probeModel, type ProbeTarget } from "./model-probe.js";
import { installProbedShape } from "./model-shape.js";

const dir = mkdtempSync(join(tmpdir(), "model-probe-"));
let uninstall: (() => void) | undefined;
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));
afterEach(() => {
  vi.unstubAllGlobals();
  uninstall?.();
  uninstall = undefined;
});

const provider = (seat: string, model = "some-model") => createProvider({ name: seat, model, apiKey: "test-key" });

function target(seat: string, extra: Partial<ProbeTarget> = {}): ProbeTarget {
  return { seat, model: "some-model", provider: provider(seat), sendsSchema: true, mayCall: () => true, timeoutMs: 30_000, ...extra };
}

const run = (seat: string, behave?: FakeBehaviour, extra?: Partial<ProbeTarget>) => {
  const bodies = fakeProbeEndpoint(behave);
  return probeModel(target(seat, extra)).then((outcome) => ({ outcome, bodies }));
};

const refuseField: FakeBehaviour = (step, body) =>
  step === "structured" && "response_format" in body
    ? { status: 400, error: "Unrecognized request argument: response_format" }
    : undefined;

describe("the probe", () => {
  it.each(["opencode", "kimi", "gemini"])("sends response_format on a %s seat and passes a model that answers right", async (seat) => {
    const { outcome, bodies } = await run(seat);
    expect(outcome).toEqual({ state: "passed", responseFormat: true, calls: 5 });
    expect(bodies.filter((body) => "response_format" in body)).toHaveLength(1);
    expect(bodies.map((body) => body["max_tokens"] ?? body["max_completion_tokens"])).toEqual(Array(5).fill(PROBE_MAX_TOKENS));
  });

  it("asks once without a refused field, passes on a valid reply and leaves the field off", async () => {
    const { outcome, bodies } = await run("opencode", refuseField);
    expect(outcome).toEqual({ state: "passed", responseFormat: false, calls: 6 });
    expect(bodies).toHaveLength(6);
  });

  it("asks without the field after any 400 naming it, whatever the wording", async () => {
    const { outcome, bodies } = await run("opencode", (step, body) =>
      step === "structured" && "response_format" in body ? { status: 400, error: "response_format: bad request" } : undefined);
    expect(outcome).toEqual({ state: "passed", responseFormat: false, calls: 6 });
    expect(bodies).toHaveLength(6);
  });

  it("rejects a model that accepts the field and returns something else, and leaves the field off", async () => {
    const { outcome } = await run("opencode", (step) => (step === "structured" ? { text: "North has 12 plants." } : undefined));
    expect(outcome).toMatchObject({ state: "rejected", failedCheck: "structured", responseFormat: false });
  });

  it("does not take a fenced reply as honouring a field it was sent", async () => {
    const { outcome } = await run("opencode", (step) =>
      step === "structured" ? { text: "```json\n" + PROBE_SUMMARY + "\n```" } : undefined);
    expect(outcome).toMatchObject({ state: "rejected", failedCheck: "structured" });
  });

  it.each([
    ["answers", "answers", { text: "<think>hm</think>" }],
    ["tool", "tool", { text: "I recorded it." }],
    ["tool arguments", "tool", { toolArguments: { ...PROBE_ARGUMENTS, plants: "twelve" } }],
    ["closing", "closing", { text: "" }],
    ["csharp", "csharp", { text: "public static class LanternTally { public static int CountLit(int[] a) { return 0 } " }],
    ["csharp names", "csharp", { text: "public static class Other { public static int CountLit(int[] a) => 0; }" }],
  ])("rejects on a failed %s check", async (_label, step, reply) => {
    const { outcome } = await run("opencode", (at) => (at === step ? reply : undefined));
    expect(outcome).toMatchObject({ state: "rejected", failedCheck: step === "closing" ? "tool" : step });
  });

  it("retries once at the higher cap after max_tokens, then rejects, never past 7 calls", async () => {
    const once = await run("opencode", (step, body) =>
      step === "csharp" && body["max_tokens"] === PROBE_MAX_TOKENS ? { text: "public", finish: "length" } : undefined);
    expect(once.outcome).toMatchObject({ state: "passed", calls: 6 });
    expect(once.bodies.at(-1)!["max_tokens"]).toBe(PROBE_RETRY_MAX_TOKENS);

    const always = await run("opencode", () => ({ text: "so", finish: "length" }));
    expect(always.outcome).toMatchObject({ state: "rejected", failedCheck: "answers", calls: 2 });

    const worst = await run("opencode", (step, body) => {
      if (step === "csharp" && body["max_tokens"] === PROBE_MAX_TOKENS) return { text: "public", finish: "length" };
      return refuseField(step, body);
    });
    expect(worst.outcome.calls).toBe(MAX_PROBE_CALLS);
    expect(worst.bodies).toHaveLength(MAX_PROBE_CALLS);
  });

  // A real provider of the configured seat: anything it recorded would bench that seat.
  it.each([
    [429, "rate limit reached", "unmeasured"],
    [500, "upstream error", "unmeasured"],
    [401, "invalid key", "unmeasured"],
    [404, "model some-model does not exist", "rejected"],
    [400, "this request is not valid for the model", "rejected"],
    [400, "insufficient balance", "unmeasured"],
    [429, "You exceeded your current quota", "unmeasured"],
  ])("reads a %i '%s' as %s and writes no seat health", { timeout: 60_000 }, async (status, error, state) => {
    ProviderHealthRegistry.resetInstance();
    vi.useFakeTimers({ shouldAdvanceTime: true, advanceTimeDelta: 1_000 });
    try {
      const bodies = fakeProbeEndpoint(() => ({ status, error }));
      const pending = probeModel(target("opencode"));
      await vi.runAllTimersAsync();
      await expect(pending).resolves.toMatchObject({ state });
      expect(bodies.length).toBeGreaterThan(0);
      expect([...ProviderHealthRegistry.getInstance().getAllEntries()]).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("starts no call the budget refuses, and gives no verdict when it refuses part way", async () => {
    const none = await run("opencode", undefined, { mayCall: () => false });
    expect(none.outcome).toEqual({ state: "stopped", calls: 0 });
    expect(none.bodies).toHaveLength(0);

    let approved = 2;
    const part = await run("opencode", undefined, { mayCall: () => approved-- > 0 });
    expect(part.outcome).toEqual({ state: "stopped", calls: 2 });
    expect(part.bodies).toHaveLength(2);
  });
});

describe("response_format on a seat whose class does not send it", () => {
  const schema = { name: "s", schema: { type: "object", additionalProperties: false, properties: {} } };
  const sent = async (on: boolean | undefined) => {
    uninstall = installProbedShape(() => on, () => {});
    const bodies = fakeProbeEndpoint(() => ({ text: "{}" }));
    await provider("opencode").chat("s", [{ role: "user", content: "JSON object" }], [], { responseSchema: schema });
    return "response_format" in bodies[0]!;
  };

  it("is sent once a probe established it, and not otherwise", async () => {
    await expect(sent(true)).resolves.toBe(true);
    await expect(sent(false)).resolves.toBe(false);
    await expect(sent(undefined)).resolves.toBe(false);
  });

  it("is dropped, once, when the endpoint refuses it, and the roster is told", async () => {
    const refused: string[] = [];
    uninstall = installProbedShape(() => true, (seat, model) => refused.push(`${seat}:${model}`));
    const bodies = fakeProbeEndpoint((_step, body) =>
      "response_format" in body ? { status: 400, error: "response_format is not supported" } : { text: "{}" });
    const seat = provider("opencode");
    const call = () => seat.chat("s", [{ role: "user", content: "JSON object" }], [], { responseSchema: schema });
    await call();
    await call();
    expect(bodies.map((body) => "response_format" in body)).toEqual([true, false, false]);
    expect(refused).toEqual(["opencode:some-model"]);
  });

  it.each([
    "Invalid schema for response_format 's': In context=(), 'additionalProperties' is required to be supplied and to be false.",
    "output_config.format.schema: For 'array' type, property 'maxItems' is not supported",
    "response_format: the schema is too large",
  ])("stays on when the endpoint complains about one caller's schema: %s", async (complaint) => {
    const refused: string[] = [];
    uninstall = installProbedShape(() => true, (seat) => refused.push(seat));
    const bodies = fakeProbeEndpoint(() => ({ status: 400, error: complaint }));
    const seat = provider("opencode");
    await expect(seat.chat("s", [{ role: "user", content: "JSON object" }], [], { responseSchema: schema })).rejects.toThrow();
    expect(bodies).toHaveLength(1);
    expect(seat.capabilities.structuredOutput).toBe(true);
    expect(refused).toEqual([]);
  });

  it.each([
    "Invalid parameter: 'response_format' of type 'json_schema' is not supported with this model.",
    "This response_format type is unavailable now",
    "Unrecognized request argument supplied: response_format",
  ])("is turned off by: %s", async (message) => {
    const refused: string[] = [];
    uninstall = installProbedShape(() => true, (seat) => refused.push(seat));
    fakeProbeEndpoint((_step, body) => ("response_format" in body ? { status: 400, error: message } : { text: "{}" }));
    await provider("opencode").chat("s", [{ role: "user", content: "JSON object" }], [], { responseSchema: schema });
    expect(refused).toEqual(["opencode"]);
  });
});

/** Every `type` and keyword a JSON Schema uses, walking only where a schema can sit. */
function constructs(schema: unknown, found = new Set<string>()): Set<string> {
  if (schema === null || typeof schema !== "object") return found;
  const node = schema as Record<string, unknown>;
  for (const [keyword, value] of Object.entries(node)) {
    found.add(keyword);
    if (keyword === "type") for (const type of [value].flat()) found.add(`type:${String(type)}`);
    if (keyword === "properties") for (const child of Object.values(value as object)) constructs(child, found);
    if (keyword === "items") {
      found.add(`items-of:${String((value as { type?: unknown }).type)}`);
      constructs(value, found);
    }
    if (["anyOf", "oneOf", "allOf"].includes(keyword)) for (const child of value as unknown[]) constructs(child, found);
    if (keyword === "additionalProperties") constructs(value, found);
  }
  return found;
}

describe("the probe's tool schema", () => {
  it("covers every JSON Schema construct the built-in tools use", async () => {
    const registry = new ToolRegistry();
    await registry.initialize({ unityProjectPath: dir, readOnly: false, security: {} } as never, {} as never);
    await registry.waitForRegistrations();
    const tools = registry.getAllTools();
    expect(tools.length).toBeGreaterThan(30);

    const used = new Set(tools.flatMap((tool) => [...constructs(tool.inputSchema)]));
    const covered = constructs(PROBE_TOOL.input_schema);
    expect([...used].filter((construct) => !covered.has(construct))).toEqual([]);
  });
});

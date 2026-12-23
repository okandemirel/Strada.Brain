/**
 * The probe a new model passes before it may be chosen (design section 5):
 * it answers, calls a tool with valid arguments, returns valid structured
 * output and writes a small piece of C# that parses.
 *
 * Fixed synthetic prompts, no project content. The caller hands in a bare
 * provider built for exactly this (seat, model): never a chain, which could
 * answer with another member and would write seat health. Every call is billed
 * under that seat and model.
 */

import { z } from "zod";
import { sanitizeSecrets } from "../../../security/secret-sanitizer.js";
import { withParsedTree } from "../../../vault/symbol-extractor/tree-sitter-loader.js";
import { billedChat } from "../billed-call.js";
import type { IAIProvider, ResponseSchema } from "../provider.interface.js";
import type { ConversationMessage, ProviderResponse, ToolDefinition } from "../provider-core.interface.js";
import { httpStatusOf, MODEL_UNSUPPORTED_RE } from "../provider-error-status.js";
import type { ProbeCheck, ProbeVerdict } from "./model-roster.js";
import { forceResponseFormat, isResponseFormatRejection, noteResponseFormatRefused, wasResponseFormatRefused } from "./model-shape.js";

export const PROBE_MAX_TOKENS = 2_048;
export const PROBE_RETRY_MAX_TOKENS = 4_096;
/** 5 checks' calls, one without a refused field, one retry at the higher cap. */
export const MAX_PROBE_CALLS = 7;

/**
 * Uses every JSON Schema construct the built-in tools use; a test walks the
 * registry and fails when one uses a construct this lacks.
 */
export const PROBE_TOOL: ToolDefinition = {
  name: "record_greenhouse_reading",
  description: "Record one reading taken in a greenhouse bed.",
  input_schema: {
    type: "object",
    properties: {
      bed: { type: "string", description: "Name of the bed" },
      plants: { type: "integer", description: "Plants counted" },
      temperature: { type: "number", description: "Degrees Celsius" },
      watered: { type: "boolean" },
      soil: { type: "string", enum: ["dry", "damp", "wet"] },
      tags: { type: "array", items: { type: "string" } },
      readings: {
        type: "array",
        minItems: 1,
        maxItems: 3,
        items: {
          type: "object",
          properties: {
            sensor: { type: "string" },
            values: { type: "array", items: { type: "number" } },
            samples: { type: "array", items: { type: "integer" } },
          },
          required: ["sensor", "values"],
        },
      },
      observer: {
        type: "object",
        properties: { name: { type: "string" }, shift: { type: "integer", default: 1 } },
        required: ["name"],
      },
      note: { type: "string", description: "Optional remark" },
    },
    required: ["bed", "plants", "temperature", "watered", "soil", "readings", "observer"],
  },
};

export const PROBE_SCHEMA: ResponseSchema = {
  name: "greenhouse_summary",
  schema: {
    type: "object",
    additionalProperties: false,
    required: ["bed", "plants", "dry"],
    properties: { bed: { type: "string" }, plants: { type: "integer" }, dry: { type: "boolean" } },
  },
};

const validator = (schema: unknown): z.ZodType => z.fromJSONSchema(schema as Parameters<typeof z.fromJSONSchema>[0]);
const toolArguments = validator(PROBE_TOOL.input_schema);
const summary = validator(PROBE_SCHEMA.schema);

export interface ProbeTarget {
  readonly seat: string;
  readonly model: string;
  readonly provider: IAIProvider;
  /** False for a class that never sends a schema (Ollama): the field is then not measured. */
  readonly sendsSchema: boolean;
  /** Asked before every call; false stops the probe with no verdict. */
  readonly mayCall: (maxTokens: number) => boolean;
  /** Per call. A bare provider has no first-response budget of its own. */
  readonly timeoutMs: number;
  readonly signal?: AbortSignal;
}

export type ProbeOutcome = { readonly calls: number } & (
  | ProbeVerdict
  | { readonly state: "stopped"; readonly responseFormat?: boolean }
);

class Stopped extends Error {}
class Failed extends Error {}

/** A reply without the reasoning a provider or model put in front of it. */
const answerOf = (response: ProviderResponse): string =>
  response.text.replace(/<(reasoning|think)>[\s\S]*?<\/\1>/gu, "").trim();

const fenced = (text: string): string => /```[\w#+-]*\s*\n([\s\S]*?)```/u.exec(text)?.[1]?.trim() ?? text;

function validSummary(text: string): boolean {
  try {
    return summary.safeParse(JSON.parse(text)).success;
  } catch {
    return false;
  }
}

/** Syntax and names, not logic: nothing is compiled or run. */
function isTallyClass(code: string): Promise<boolean> {
  return withParsedTree("csharp", code, (root) =>
    root !== null
    && !root.hasError
    && root.descendantsOfType("class_declaration").some((type) =>
      type?.childForFieldName("name")?.text === "LanternTally"
      && type.descendantsOfType("method_declaration").some((method) => method?.childForFieldName("name")?.text === "CountLit")));
}

/**
 * Whether a failed call says something about the model. A model the endpoint
 * does not serve, or a request it cannot take, is a rejection; a limit, a
 * credential, an outage or silence is not measured.
 */
function isAboutTheModel(error: unknown, message: string): boolean {
  if (MODEL_UNSUPPORTED_RE.test(message)) return true;
  if (/quota|balance|billing|credit|rate.?limit/iu.test(message)) return false;
  return [400, 404, 422].includes(httpStatusOf(error, message) ?? 0);
}

export async function probeModel(target: ProbeTarget): Promise<ProbeOutcome> {
  const { seat, model, provider } = target;
  let calls = 0;
  let cap = PROBE_MAX_TOKENS;
  let check: ProbeCheck = "answers";
  let responseFormat: boolean | undefined;

  const ask = async (
    messages: ConversationMessage[],
    tools: ToolDefinition[] = [],
    responseSchema?: ResponseSchema,
  ): Promise<ProviderResponse> => {
    for (;;) {
      if (calls >= MAX_PROBE_CALLS || !target.mayCall(cap)) throw new Stopped();
      calls += 1;
      const timeout = AbortSignal.timeout(target.timeoutMs);
      const response = await billedChat(
        provider,
        { purpose: "model-probe", ownerless: "daemon", served: { provider: seat, model } },
        "You are answering a short capability check. Follow the instruction exactly.",
        messages,
        tools,
        {
          maxTokens: cap,
          signal: target.signal ? AbortSignal.any([timeout, target.signal]) : timeout,
          ...(responseSchema ? { responseSchema } : {}),
        },
      );
      if (response.stopReason !== "max_tokens") return response;
      // It was paid for: one retry at the higher cap, then it is the model's answer.
      if (cap === PROBE_RETRY_MAX_TOKENS) throw new Failed("still stops at max_tokens after the higher-cap retry");
      cap = PROBE_RETRY_MAX_TOKENS;
    }
  };
  const say = (content: string): ConversationMessage => ({ role: "user", content });

  try {
    if (answerOf(await ask([say("Reply with the single word: ready")])) === "") throw new Failed("the reply was empty");

    check = "tool";
    const request = say(
      "Call record_greenhouse_reading once: bed north, 12 plants, 21.5 degrees, watered, damp soil, tag herbs, "
      + "one reading from sensor s1 with values 1.5 and 2 and sample 3, observed by Ada on shift 2.",
    );
    const called = await ask([request], [PROBE_TOOL]);
    const toolCall = called.toolCalls.find((call) => call.name === PROBE_TOOL.name);
    if (!toolCall) throw new Failed("no tool call");
    if (!toolArguments.safeParse(toolCall.input).success) throw new Failed("the tool arguments do not match the schema");
    const closing = await ask([
      request,
      { role: "assistant", content: called.text, tool_calls: called.toolCalls },
      { role: "user", content: called.toolCalls.map((call) => ({ type: "tool_result" as const, tool_use_id: call.id, content: "recorded" })) },
    ], [PROBE_TOOL]);
    if (answerOf(closing) === "") throw new Failed("no answer after the tool result");

    check = "structured";
    const question = [say(
      "Bed north holds 12 plants and its soil is not dry. Answer with one JSON object, and nothing else, that matches "
      + `this schema: ${JSON.stringify(PROBE_SCHEMA.schema)}`,
    )];
    if (target.sendsSchema) forceResponseFormat(provider);
    let reply: ProviderResponse;
    let refused = false;
    try {
      reply = await ask(question, [], PROBE_SCHEMA);
      // The OpenAI-compatible classes drop a refused field and send again themselves.
      if (wasResponseFormatRefused(provider)) {
        refused = true;
        calls += 1;
      }
    } catch (error) {
      if (!isResponseFormatRejection(error)) throw error;
      noteResponseFormatRefused(provider);
      refused = true;
      reply = await ask(question);
    }
    // The field sent and honoured must give bare JSON; without it a fence is normal.
    const fieldSent = target.sendsSchema && !refused;
    const valid = validSummary(fieldSent ? answerOf(reply) : fenced(answerOf(reply)));
    responseFormat = refused ? false : target.sendsSchema ? valid : undefined;
    if (!valid) throw new Failed("the reply does not match the schema");

    check = "csharp";
    const code = await ask([say(
      "Write a C# static class named LanternTally with one static method named CountLit that takes an int[] and "
      + "returns how many elements are greater than zero. Reply with the code only.",
    )]);
    if (!(await isTallyClass(fenced(answerOf(code))))) throw new Failed("the C# does not parse with that class and method");

    return { state: "passed", responseFormat, calls };
  } catch (error) {
    if (error instanceof Stopped) return { state: "stopped", responseFormat, calls };
    if (error instanceof Failed) return { state: "rejected", failedCheck: check, reason: error.message, responseFormat, calls };
    const message = error instanceof Error ? error.message : String(error);
    const reason = sanitizeSecrets(message).slice(0, 200);
    return isAboutTheModel(error, message)
      ? { state: "rejected", failedCheck: check, reason, responseFormat, calls }
      : { state: "unmeasured", reason, responseFormat, calls };
  }
}

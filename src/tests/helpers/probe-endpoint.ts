/**
 * A fake OpenAI-compatible endpoint that answers the model probe's requests.
 * Tests set how it behaves and read the bodies it was sent.
 */

import { vi } from "vitest";

export const PROBE_CSHARP = "```csharp\npublic static class LanternTally\n{\n    public static int CountLit(int[] a) { var n = 0; foreach (var v in a) if (v > 0) n++; return n; }\n}\n```";

export const PROBE_ARGUMENTS = {
  bed: "north",
  plants: 12,
  temperature: 21.5,
  watered: true,
  soil: "damp",
  tags: ["herbs"],
  readings: [{ sensor: "s1", values: [1.5, 2], samples: [3] }],
  observer: { name: "Ada", shift: 2 },
};

export const PROBE_SUMMARY = JSON.stringify({ bed: "north", plants: 12, dry: false });

export type ProbeStep = "answers" | "tool" | "closing" | "structured" | "csharp";

export interface FakeReply {
  readonly status?: number;
  readonly error?: string;
  readonly text?: string;
  readonly toolArguments?: unknown;
  readonly finish?: string;
}

export type FakeBehaviour = (step: ProbeStep, body: Record<string, unknown>) => FakeReply | undefined;

function stepOf(body: Record<string, unknown>): ProbeStep {
  const messages = body["messages"] as Array<{ role: string; content?: unknown }>;
  if (messages.some((m) => m.role === "tool")) return "closing";
  if (body["tools"]) return "tool";
  const last = JSON.stringify(messages.at(-1)?.content ?? "");
  if (last.includes("JSON object")) return "structured";
  return last.includes("C# static class") ? "csharp" : "answers";
}

const PASSING: Record<ProbeStep, FakeReply> = {
  answers: { text: "ready" },
  tool: { toolArguments: PROBE_ARGUMENTS },
  closing: { text: "Recorded." },
  structured: { text: PROBE_SUMMARY },
  csharp: { text: PROBE_CSHARP },
};

/** Stubs global fetch; returns the bodies sent, in order. `behave` overrides a step. */
export function fakeProbeEndpoint(behave: FakeBehaviour = () => undefined): Array<Record<string, unknown>> {
  const bodies: Array<Record<string, unknown>> = [];
  vi.stubGlobal("fetch", vi.fn(async (_url: unknown, init?: { body?: unknown }) => {
    const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
    bodies.push(body);
    const step = stepOf(body);
    const reply = behave(step, body) ?? PASSING[step];
    if (reply.status && reply.status >= 400) {
      return new Response(JSON.stringify({ error: { message: reply.error ?? "refused" } }), { status: reply.status });
    }
    const toolCalls = reply.toolArguments === undefined ? undefined : [{
      id: "call-1",
      type: "function",
      function: { name: "record_greenhouse_reading", arguments: JSON.stringify(reply.toolArguments) },
    }];
    return new Response(JSON.stringify({
      choices: [{
        index: 0,
        message: { role: "assistant", content: reply.text ?? "", tool_calls: toolCalls },
        finish_reason: reply.finish ?? (toolCalls ? "tool_calls" : "stop"),
      }],
      usage: { prompt_tokens: 10, completion_tokens: 10, total_tokens: 20 },
    }), { status: 200, headers: { "content-type": "application/json" } });
  }));
  return bodies;
}

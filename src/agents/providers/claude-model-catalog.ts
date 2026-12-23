/**
 * The Claude rows of the static model catalogue (model-intelligence.ts spreads
 * them into its registry). A leaf module with no runtime imports: the Claude
 * provider reads it too, and importing the catalogue service from there would
 * close an import cycle through provider-registry.
 */
import type { ModelInfo } from "./model-intelligence.js";

export const CLAUDE_MODEL_CATALOG: ReadonlyArray<Omit<ModelInfo, "lastUpdated">> = [
  // Anthropic model IDs are complete as published — never append a date
  // suffix to an alias. `claude-sonnet-4-6-20250514` and
  // `claude-opus-4-6-20250514` were such fabrications (20250514 is Claude
  // Opus 4's release date, pasted onto a 4.6 alias) and 404'd on every call.
  {
    id: "claude-opus-5",
    provider: "claude",
    contextWindow: 1_000_000,
    maxOutputTokens: 128_000,
    inputPricePerMillion: 5,
    outputPricePerMillion: 25,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
  {
    id: "claude-sonnet-5",
    provider: "claude",
    contextWindow: 1_000_000,
    maxOutputTokens: 128_000,
    inputPricePerMillion: 3,
    outputPricePerMillion: 15,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
  {
    id: "claude-opus-4-8",
    provider: "claude",
    contextWindow: 1_000_000,
    maxOutputTokens: 128_000,
    inputPricePerMillion: 5,
    outputPricePerMillion: 25,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
  {
    id: "claude-sonnet-4-6",
    provider: "claude",
    contextWindow: 1_000_000,
    maxOutputTokens: 128_000,
    inputPricePerMillion: 3,
    outputPricePerMillion: 15,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
  {
    id: "claude-opus-4-6",
    provider: "claude",
    contextWindow: 1_000_000,
    maxOutputTokens: 128_000,
    inputPricePerMillion: 5,
    outputPricePerMillion: 25,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
  {
    id: "claude-haiku-4-5",
    provider: "claude",
    contextWindow: 200_000,
    maxOutputTokens: 64_000,
    inputPricePerMillion: 1,
    outputPricePerMillion: 5,
    supportsVision: true,
    supportsThinking: true,
    supportsToolCalling: true,
    supportsStreaming: true,
  },
];

/**
 * The cap for a model the rows above do not name. Too high is a 400 on every
 * call, so it stays at the value every Claude call here has been accepted with.
 */
const UNLISTED_CLAUDE_MAX_OUTPUT_TOKENS = 8_192;

/**
 * The largest `max_tokens` the Anthropic SDK sends without streaming. It refuses
 * a larger one before the request leaves (an answer expected to take more than
 * ten minutes, at 128,000 tokens an hour).
 */
export const CLAUDE_NONSTREAMING_MAX_TOKENS = Math.floor((128_000 * 10) / 60);

function catalogRow(model: string): (typeof CLAUDE_MODEL_CATALOG)[number] | undefined {
  const undated = model.replace(/-\d{8}$/u, "");
  return CLAUDE_MODEL_CATALOG.find((row) => row.id === model || row.id === undated);
}

export function isListedClaudeModel(model: string): boolean {
  return catalogRow(model) !== undefined;
}

/** The output limit, thinking included, of a model id as configured (dated or not). */
export function claudeMaxOutputTokens(model: string): number {
  return catalogRow(model)?.maxOutputTokens ?? UNLISTED_CLAUDE_MAX_OUTPUT_TOKENS;
}

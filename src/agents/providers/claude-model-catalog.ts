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

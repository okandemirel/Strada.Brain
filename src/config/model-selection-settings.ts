/**
 * The settings about models: what the feeds are read with, their schema, their
 * environment names and the sections of the config they build. Beside
 * config.ts, config-schema.ts and config-types.ts, which may not grow.
 */

import { z } from "zod";
import type { ModelIntelligenceConfig } from "./config-types.js";

export type ModelEnvVarName =
  | "MODEL_INTELLIGENCE_ENABLED"
  | "MODEL_INTELLIGENCE_REFRESH_HOURS"
  | "MODEL_INTELLIGENCE_DB_PATH"
  | "MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH";

/** The raw strings, as the environment holds them. */
export interface ModelEnvVars {
  modelIntelligenceEnabled: string | undefined;
  modelIntelligenceRefreshHours: string | undefined;
  modelIntelligenceDbPath: string | undefined;
  modelIntelligenceProviderSourcesPath: string | undefined;
}

export function modelEnvVars(env: Record<string, string | undefined>): ModelEnvVars {
  return {
    modelIntelligenceEnabled: env["MODEL_INTELLIGENCE_ENABLED"],
    modelIntelligenceRefreshHours: env["MODEL_INTELLIGENCE_REFRESH_HOURS"],
    modelIntelligenceDbPath: env["MODEL_INTELLIGENCE_DB_PATH"],
    modelIntelligenceProviderSourcesPath: env["MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH"],
  };
}

/** `enabled` takes the schema's own boolean reader, which lives there. */
export const modelSchemaFields = {
  modelIntelligenceRefreshHours: z
    .string()
    .transform((s) => parseInt(s, 10))
    .pipe(z.number().int().min(1).max(168))
    .prefault("24"),
  modelIntelligenceDbPath: z.string().default(".strada-memory/model-intelligence.db"),
  modelIntelligenceProviderSourcesPath: z
    .string()
    .default("src/agents/providers/provider-sources.json"),
};

export function modelConfigFrom(raw: {
  modelIntelligenceEnabled: boolean;
  modelIntelligenceRefreshHours: number;
  modelIntelligenceDbPath: string;
  modelIntelligenceProviderSourcesPath: string;
}): { modelIntelligence: ModelIntelligenceConfig } {
  return {
    modelIntelligence: {
      enabled: raw.modelIntelligenceEnabled,
      refreshHours: raw.modelIntelligenceRefreshHours,
      dbPath: raw.modelIntelligenceDbPath,
      providerSourcesPath: raw.modelIntelligenceProviderSourcesPath,
    },
  };
}

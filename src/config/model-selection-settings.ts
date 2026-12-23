/**
 * The settings about models: what the feeds are read with, their schema, their
 * environment names and the sections of the config they build. Beside
 * config.ts, config-schema.ts and config-types.ts, which may not grow.
 */

import { z } from "zod";
import type { ModelIntelligenceConfig } from "./config-types.js";

/**
 * The owner's limits on what Brain may choose by itself (design section 8). A
 * limit that cannot be read stops the boot: reading it as "no limit" would
 * spend money or use a model the owner ruled out.
 */
export interface ModelSelectionConfig {
  /** MODEL_SELECTION: auto, or off (no probing, today's seat and model choice). */
  readonly mode: "auto" | "off";
  /** MODEL_PINS: on these seats no model but the pinned one. */
  readonly pins: ReadonlyArray<{ readonly seat: string; readonly model: string }>;
  /** MODEL_EXCLUDE: model ids or `*` patterns, optionally "seat:"-prefixed. */
  readonly exclude: readonly string[];
  /** MODEL_PRICE_CEILING: blended $ per million tokens; absent = derived from the configured models. */
  readonly priceCeiling?: number;
  /** MODEL_PROBES_PER_DAY: 0 means no probing, so no newcomers. */
  readonly probesPerDay: number;
}

export type ModelEnvVarName =
  | "MODEL_SELECTION"
  | "MODEL_PINS"
  | "MODEL_EXCLUDE"
  | "MODEL_PRICE_CEILING"
  | "MODEL_PROBES_PER_DAY"
  | "MODEL_INTELLIGENCE_ENABLED"
  | "MODEL_INTELLIGENCE_REFRESH_HOURS"
  | "MODEL_INTELLIGENCE_DB_PATH"
  | "MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH";

/** The raw strings, as the environment holds them. */
export interface ModelEnvVars {
  modelSelection: string | undefined;
  modelPins: string | undefined;
  modelExclude: string | undefined;
  modelPriceCeiling: string | undefined;
  modelProbesPerDay: string | undefined;
  modelIntelligenceEnabled: string | undefined;
  modelIntelligenceRefreshHours: string | undefined;
  modelIntelligenceDbPath: string | undefined;
  modelIntelligenceProviderSourcesPath: string | undefined;
}

export function modelEnvVars(env: Record<string, string | undefined>): ModelEnvVars {
  return {
    modelSelection: env["MODEL_SELECTION"],
    modelPins: env["MODEL_PINS"],
    modelExclude: env["MODEL_EXCLUDE"],
    modelPriceCeiling: env["MODEL_PRICE_CEILING"],
    modelProbesPerDay: env["MODEL_PROBES_PER_DAY"],
    modelIntelligenceEnabled: env["MODEL_INTELLIGENCE_ENABLED"],
    modelIntelligenceRefreshHours: env["MODEL_INTELLIGENCE_REFRESH_HOURS"],
    modelIntelligenceDbPath: env["MODEL_INTELLIGENCE_DB_PATH"],
    modelIntelligenceProviderSourcesPath: env["MODEL_INTELLIGENCE_PROVIDER_SOURCES_PATH"],
  };
}

const entries = (value: string | undefined): string[] =>
  (value ?? "").split(",").map((entry) => entry.trim()).filter((entry) => entry !== "");

function refuse(ctx: z.RefinementCtx, message: string): never {
  ctx.addIssue({ code: z.ZodIssueCode.custom, message });
  return z.NEVER;
}

/** `enabled` takes the schema's own boolean reader, which lives there. */
export const modelSchemaFields = {
  modelSelection: z.string().optional().transform((s, ctx) => {
    const value = s?.trim().toLowerCase() || "auto";
    return value === "auto" || value === "off" ? value : refuse(ctx, `expected auto or off, got ${JSON.stringify(value.slice(0, 20))}`);
  }),
  // "seat:model": only the first colon splits, model ids carry their own.
  modelPins: z.string().optional().transform((s, ctx) =>
    entries(s).map((entry) => {
      const match = /^([A-Za-z0-9_-]+):([^\s:]\S*)$/u.exec(entry);
      return match
        ? { seat: match[1]!.toLowerCase(), model: match[2]! }
        : refuse(ctx, `expected seat:model, got ${JSON.stringify(entry.slice(0, 60))}`);
    })),
  modelExclude: z.string().optional().transform((s, ctx) =>
    entries(s).map((entry) =>
      /\s/u.test(entry) ? refuse(ctx, `an entry cannot hold a space (separate with commas): ${JSON.stringify(entry.slice(0, 60))}`) : entry)),
  modelPriceCeiling: z.string().optional().transform((s, ctx) => {
    const value = s?.trim();
    if (!value) return undefined;
    const price = Number(value);
    return Number.isFinite(price) && price >= 0 ? price : refuse(ctx, `expected a price in $ per million tokens, got ${JSON.stringify(value.slice(0, 20))}`);
  }),
  modelProbesPerDay: z
    .string()
    .transform((s) => Number(s.trim() || "3"))
    .pipe(z.number().int().min(0).max(100))
    .prefault("3"),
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
  modelSelection: "auto" | "off";
  modelPins: ModelSelectionConfig["pins"];
  modelExclude: string[];
  modelPriceCeiling: number | undefined;
  modelProbesPerDay: number;
  modelIntelligenceEnabled: boolean;
  modelIntelligenceRefreshHours: number;
  modelIntelligenceDbPath: string;
  modelIntelligenceProviderSourcesPath: string;
}): { modelIntelligence: ModelIntelligenceConfig; modelSelection: ModelSelectionConfig } {
  return {
    modelSelection: {
      mode: raw.modelSelection,
      pins: raw.modelPins,
      exclude: raw.modelExclude,
      priceCeiling: raw.modelPriceCeiling,
      probesPerDay: raw.modelProbesPerDay,
    },
    modelIntelligence: {
      enabled: raw.modelIntelligenceEnabled,
      refreshHours: raw.modelIntelligenceRefreshHours,
      dbPath: raw.modelIntelligenceDbPath,
      providerSourcesPath: raw.modelIntelligenceProviderSourcesPath,
    },
  };
}

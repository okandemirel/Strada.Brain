/** The stored JSON of a campaign's two reports, read back; a damaged one reads as absent. */
import type { Campaign } from "./types.js";

export const isRecord = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

export function parseIndependentReview(raw: string): Campaign["independentReview"] | undefined {
  try {
    const p = JSON.parse(raw) as Record<string, unknown>;
    if (typeof p.ok !== "boolean" || typeof p.model !== "string") return undefined;
    const strings = (value: unknown): string[] | undefined =>
      Array.isArray(value) && value.every((v) => typeof v === "string") ? (value as string[]) : undefined;
    const gate = isRecord(p.gate)
      ? {
          reopened: strings(p.gate.reopened),
          added: strings(p.gate.added),
          disclosed: strings(p.gate.disclosed),
          mode: p.gate.mode === "shadow" || p.gate.mode === "on" ? p.gate.mode : undefined,
        }
      : undefined;
    return {
      ok: p.ok,
      model: p.model,
      text: typeof p.text === "string" ? p.text : "",
      ms: typeof p.ms === "number" ? p.ms : 0,
      ...(typeof p.error === "string" ? { error: p.error } : {}),
      // What the review's findings did to the ledger (W13); a damaged record is dropped, never half-read.
      ...(gate?.reopened && gate.added && gate.disclosed
        ? {
            gate: {
              reopened: gate.reopened,
              added: gate.added,
              disclosed: gate.disclosed,
              ...(gate.mode === undefined ? {} : { mode: gate.mode }),
            },
          }
        : {}),
    } as Campaign["independentReview"];
  } catch {
    return undefined;
  }
}

export function parsePlanCoverage(raw: string): Campaign["planCoverage"] | undefined {
  try {
    const p = JSON.parse(raw) as Record<string, unknown>;
    if (typeof p.covered !== "number" || typeof p.total !== "number") return undefined;
    return {
      covered: p.covered,
      total: p.total,
      uncovered: Array.isArray(p.uncovered) ? p.uncovered.map(String) : [],
      excluded: Array.isArray(p.excluded) ? p.excluded.map(String) : [],
      minMilestones: typeof p.minMilestones === "number" ? p.minMilestones : 0,
      maxMilestones: typeof p.maxMilestones === "number" ? p.maxMilestones : 0,
    };
  } catch {
    return undefined;
  }
}

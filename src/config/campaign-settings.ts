/**
 * The campaign's own settings: their schema, their environment names and the
 * section of the config they build. Beside config.ts, config-schema.ts and
 * config-types.ts, which may not grow.
 */

import { z } from "zod";
import type { ScopeGateMode } from "./scope-gate-mode.js";

/** The campaign scope gate. */
export interface CampaignConfig {
  /** CAMPAIGN_SCOPE_GATE: off (default, today's behaviour), shadow (recorded only) or on. */
  readonly scopeGate: ScopeGateMode;
  /** CAMPAIGN_ACCEPTANCE_WRITER: who writes the acceptance checks; absent = auto. */
  readonly acceptanceWriter?: { readonly provider: string; readonly model?: string };
  /** CAMPAIGN_MAX_REQUIREMENT_ROWS: rows a ledger holds; the rest are counted and disclosed. */
  readonly maxRequirementRows: number;
  /** CAMPAIGN_DEVICE_ID: the physical device the owner named for installs; absent = emulator or simulator only. */
  readonly deviceId?: string;
  /** CAMPAIGN_ALLOW_PROVISIONING_UPDATES: Xcode may change the developer account's provisioning. Off by default. */
  readonly allowProvisioningUpdates?: boolean;
}

export type CampaignEnvVarName =
  | "CAMPAIGN_SCOPE_GATE"
  | "CAMPAIGN_ACCEPTANCE_WRITER"
  | "CAMPAIGN_MAX_REQUIREMENT_ROWS"
  | "CAMPAIGN_DEVICE_ID"
  | "CAMPAIGN_ALLOW_PROVISIONING_UPDATES";

/** The raw strings, as the environment holds them. */
export interface CampaignEnvVars {
  campaignScopeGate: string | undefined;
  campaignAcceptanceWriter: string | undefined;
  campaignMaxRequirementRows: string | undefined;
  campaignDeviceId: string | undefined;
  campaignAllowProvisioningUpdates: string | undefined;
}

export function campaignEnvVars(env: Record<string, string | undefined>): CampaignEnvVars {
  return {
    campaignScopeGate: env["CAMPAIGN_SCOPE_GATE"],
    campaignAcceptanceWriter: env["CAMPAIGN_ACCEPTANCE_WRITER"],
    campaignMaxRequirementRows: env["CAMPAIGN_MAX_REQUIREMENT_ROWS"],
    campaignDeviceId: env["CAMPAIGN_DEVICE_ID"],
    campaignAllowProvisioningUpdates: env["CAMPAIGN_ALLOW_PROVISIONING_UPDATES"],
  };
}

export const campaignSchemaFields = {
  // Campaign scope gate. The mode is read leniently in
  // validateConfig (parseScopeGateMode): an unreadable value is off with a
  // warning, never a boot failure and never enforcement.
  campaignScopeGate: z.string().optional(),
  // provider[:model]; unset, empty or "auto" picks a healthy model that did
  // not work on the milestone. Only the first colon splits: model ids carry
  // their own colons and slashes.
  campaignAcceptanceWriter: z
    .string()
    .optional()
    .transform((s, ctx) => {
      const value = s?.trim() ?? "";
      if (value === "" || value.toLowerCase() === "auto") return undefined;
      const match = /^([A-Za-z0-9][A-Za-z0-9_-]*)(?::(\S.*))?$/.exec(value);
      if (match === null) {
        ctx.addIssue({
          code: z.ZodIssueCode.custom,
          message: `expected provider[:model] or auto, got ${JSON.stringify(value.slice(0, 40))}`,
        });
        return z.NEVER;
      }
      const model = match[2]?.trim();
      return { provider: match[1]!.toLowerCase(), ...(model ? { model } : {}) };
    }),
  campaignMaxRequirementRows: z
    .string()
    .transform((s) => parseInt(s, 10))
    .pipe(z.number().int().min(50).max(2000))
    .prefault("400"),
  campaignDeviceId: z.string().optional().transform((s) => s?.trim() || undefined),
  // Only a plain yes turns it on: it changes an Apple developer account.
  campaignAllowProvisioningUpdates: z
    .string()
    .optional()
    .transform((s) => ["true", "1", "yes", "on"].includes(s?.trim().toLowerCase() ?? "")),
};

/** The `campaign` section, from the parsed fields and the leniently read gate mode. */
export function campaignConfigFrom(
  raw: {
    readonly campaignAcceptanceWriter?: CampaignConfig["acceptanceWriter"];
    readonly campaignMaxRequirementRows: number;
    readonly campaignDeviceId?: string;
    readonly campaignAllowProvisioningUpdates: boolean;
  },
  scopeGate: ScopeGateMode,
): CampaignConfig {
  return {
    scopeGate,
    ...(raw.campaignAcceptanceWriter ? { acceptanceWriter: raw.campaignAcceptanceWriter } : {}),
    maxRequirementRows: raw.campaignMaxRequirementRows,
    ...(raw.campaignDeviceId ? { deviceId: raw.campaignDeviceId } : {}),
    allowProvisioningUpdates: raw.campaignAllowProvisioningUpdates,
  };
}

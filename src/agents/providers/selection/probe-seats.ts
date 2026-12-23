/** The configured seats, as the probe scheduler sees them. */

import { getLoggerSafe } from "../../../utils/logger.js";
import type { IAIProvider } from "../provider.interface.js";
import type { ProviderManager } from "../provider-manager.js";
import { createProvider, type ProviderCredentialMap } from "../provider-registry.js";

export interface ProbeSeats {
  /** The allowed seats, with the model each one is configured to run. */
  list(): ReadonlyArray<{ readonly seat: string; readonly configuredModel: string }>;
  /** False for a seat whose class never sends a response schema. */
  sendsSchema(seat: string): boolean;
  /** A new bare provider for exactly this (seat, model), at the seat's own endpoint and credential. */
  create(seat: string, model: string): IAIProvider | null;
}

export function probeSeats(
  manager: Pick<ProviderManager, "listAvailable" | "allowsProvider">,
  credentials: ProviderCredentialMap,
  baseUrls: Readonly<Record<string, string | undefined>>,
): ProbeSeats {
  return {
    list: () => manager.listAvailable()
      .filter((entry) => manager.allowsProvider(entry.name))
      .map((entry) => ({ seat: entry.name, configuredModel: entry.defaultModel })),
    sendsSchema: (seat) => seat !== "ollama",
    create: (seat, model) => {
      try {
        // A probe asks for a listed model by name, which a subscription sends only when told to.
        return createProvider({ ...credentials[seat], name: seat, model, baseUrl: baseUrls[seat], accountListedModel: true });
      } catch (error) {
        getLoggerSafe().warn("No provider could be built for a model probe", {
          seat,
          model,
          error: error instanceof Error ? error.message : String(error),
        });
        return null;
      }
    },
  };
}

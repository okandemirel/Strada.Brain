/**
 * What each account serves (design section 2): how a seat's model list is read,
 * and the loader that fills the ProviderModelCatalog from it.
 *
 * A list that cannot be read is a failure, never a shorter list: the catalog
 * keeps what the seat said last.
 */

import { getLoggerSafe } from "../../../utils/logger.js";
import type { IAIProvider } from "../provider.interface.js";
import type { ServedModel } from "../provider-core.interface.js";
import type { LoadedProviders } from "../provider-model-catalog.js";

const record = (value: unknown): Record<string, unknown> =>
  value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
const text = (value: unknown): string | undefined => (typeof value === "string" && value !== "" ? value : undefined);
/** A stated limit or time: 0, null and junk are all "not stated". */
const positive = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isFinite(value) && value > 0 ? value : undefined;

/** An OpenAI-compatible `/models` body: `{data: [...]}`, or a bare array (Together). */
export function parseModelList(body: unknown): ServedModel[] {
  const rows = Array.isArray(body) ? body : record(body)["data"];
  if (!Array.isArray(rows)) throw new Error("the model list has no `data` array");
  const models = rows.flatMap((row): ServedModel[] => {
    const entry = record(row);
    const id = text(entry["id"]);
    if (!id) return [];
    const created = positive(entry["created"]);
    return [{
      id,
      type: text(entry["type"]),
      createdAt: created === undefined ? undefined : created * 1000,
      contextWindow: positive(entry["context_length"]) ?? positive(entry["context_window"]),
      maxOutput: positive(entry["max_completion_tokens"]) ?? positive(entry["max_output_tokens"]),
      status: text(entry["status"]),
    }];
  });
  if (rows.length > 0 && models.length === 0) throw new Error("the model list has no entry with an id");
  return models;
}

/** One entry of Anthropic's `GET /v1/models`. An unknown release date is sent as the epoch. */
export function claudeServedModel(row: unknown): ServedModel {
  const entry = record(row);
  const lifecycle = text(entry["lifecycle"]);
  return {
    id: String(entry["id"]),
    createdAt: positive(Date.parse(String(entry["created_at"]))),
    contextWindow: positive(entry["max_input_tokens"]),
    maxOutput: positive(entry["max_tokens"]),
    status: lifecycle === "active" ? undefined : lifecycle,
  };
}

/**
 * The lists of the seats that are due. A seat that cannot list, fails to list
 * or answers with no model is left out, so its previous entry stands.
 */
export async function loadServedLists(
  seats: readonly string[],
  providerFor: (seat: string) => Pick<IAIProvider, "listServedModels"> | null,
  isDue: (seat: string) => boolean,
): Promise<LoadedProviders> {
  const loaded = await Promise.all(seats.filter(isDue).map(async (seat): Promise<LoadedProviders> => {
    try {
      const provider = providerFor(seat);
      if (!provider?.listServedModels) return [];
      const models = await provider.listServedModels();
      if (models.length === 0) {
        getLoggerSafe().warn("Model list names no model; keeping the previous one", { seat });
        return [];
      }
      return [{ name: seat, models }];
    } catch (error) {
      getLoggerSafe().warn("Model list not refreshed; keeping the previous one", {
        seat,
        error: error instanceof Error ? error.message : String(error),
      });
      return [];
    }
  }));
  return loaded.flat();
}

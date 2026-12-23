/**
 * The price of one model on one seat (design section 2):
 *
 *   free by rule ("-free"/":free" id, flat-fee subscription, local)
 *   > the feed row of this seat
 *   > the static catalog's row for this seat, only when no feed lists the model
 *   > unknown.
 *
 * A gateway seat takes its own feed provider's row. Without one the price is
 * unknown, never the model maker's.
 */

import { isFlatFeeProvider, isFreeModelId, type ModelRates } from "../../../common/cost-model.js";
import { providerRecordKey } from "../provider-identity.js";
import { feedModelId, LOCAL_PROVIDERS, type ModelFacts } from "./model-facts.js";

/** The base URL each configured seat was built with, by registry name. */
const seatEndpoints = new Map<string, string>();

export function recordSeatEndpoint(seat: string, baseUrl: string): void {
  seatEndpoints.set(providerRecordKey(seat), baseUrl);
}

const OPENCODE_SEAT = /^opencode\d*$/u;

/** OpenCode's Go endpoint is priced by its own feed provider, told apart by the URL path. */
function isGoEndpoint(baseUrl: string | undefined): boolean {
  return baseUrl !== undefined && URL.canParse(baseUrl) && new URL(baseUrl).pathname.split("/").includes("go");
}

/** Which feed provider's rows describe this seat. A seat is named by registry key or display label. */
export function feedProviderForSeat(seat: string): string {
  const key = providerRecordKey(seat);
  if (!OPENCODE_SEAT.test(key)) return key;
  return isGoEndpoint(seatEndpoints.get(key)) ? "opencode-go" : "opencode";
}

interface DeclaredRow {
  readonly provider: string;
  readonly inputPricePerMillion?: number;
  readonly outputPricePerMillion?: number;
}

function rates(row: Omit<DeclaredRow, "provider">): ModelRates | undefined {
  const { inputPricePerMillion: input, outputPricePerMillion: output } = row;
  return input === undefined || output === undefined ? undefined : { input, output };
}

/** The id as asked, then without a release date ("claude-haiku-4-5-20251001"). */
function spellings(model: string): string[] {
  const undated = model.replace(/-\d{8}$/u, "");
  return undated === model ? [model] : [model, undated];
}

/** What the feeds state about `model` on this seat. */
export function seatFacts(
  seat: string,
  model: string,
  facts: { get(feedProvider: string, model: string): ModelFacts | undefined },
): ModelFacts | undefined {
  const feedProvider = feedProviderForSeat(seat);
  for (const id of spellings(model)) {
    const listed = facts.get(feedProvider, id);
    if (listed) return listed;
  }
  return undefined;
}

export function seatPrice(
  seat: string,
  model: string,
  facts: { get(feedProvider: string, model: string): ModelFacts | undefined },
  declared: ReadonlyMap<string, DeclaredRow>,
): ModelRates | undefined {
  const key = providerRecordKey(seat);
  if (isFreeModelId(model) || LOCAL_PROVIDERS.has(key) || isFlatFeeProvider(key)) return { input: 0, output: 0 };

  const listed = seatFacts(key, model, facts);
  if (listed) return rates(listed);

  // The static rows name OpenCode once, whichever account the seat is.
  const family = OPENCODE_SEAT.test(key) ? "opencode" : key;
  for (const id of spellings(feedModelId(family, model))) {
    const ids = family === "opencode" ? [id, `opencode/${id}`] : [id];
    const row = ids.map((candidate) => declared.get(candidate)).find((candidate) => candidate?.provider === family);
    if (row) return rates(row);
  }
  return undefined;
}

/**
 * The models a ChatGPT/Codex subscription offers.
 *
 * The subscription `/responses` endpoint has no `/models` list, but the Codex
 * CLI writes the account's models to `models_cache.json` next to its auth file
 * (e.g. `~/.codex/models_cache.json`).
 */

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { expandHomePath, OPENAI_CHATGPT_AUTH_DEFAULT_FILE } from "../../common/openai-subscription-auth.js";

/**
 * The account's models: the `slug` values of the cache. A cache that is missing,
 * unreadable or names no model throws — it is not an account with one model.
 */
export function readCodexCacheModels(authFile: string | undefined): string[] {
  const cacheFile = join(dirname(expandHomePath(authFile ?? OPENAI_CHATGPT_AUTH_DEFAULT_FILE, process.env)), "models_cache.json");
  const parsed = JSON.parse(readFileSync(cacheFile, "utf8")) as {
    models?: Array<{ slug?: unknown }>;
  };
  const slugs = (parsed.models ?? [])
    .map((entry) => entry?.slug)
    .filter((slug): slug is string => typeof slug === "string" && slug.length > 0);
  if (slugs.length === 0) throw new Error("the Codex models cache names no model");
  return Array.from(new Set(slugs));
}

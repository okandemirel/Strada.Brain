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
 * The `slug` values of the cache, with the configured model first so the
 * catalog and the picker offer the full Codex set instead of just that one.
 * Any failure (missing/unparseable/empty) degrades to `[configuredModel]` and
 * never throws — this is a best-effort local read.
 */
export function listCodexCacheModels(authFile: string | undefined, configuredModel: string): string[] {
  const fallback = [configuredModel];
  try {
    const cacheFile = join(dirname(expandHomePath(authFile ?? OPENAI_CHATGPT_AUTH_DEFAULT_FILE, process.env)), "models_cache.json");
    const parsed = JSON.parse(readFileSync(cacheFile, "utf8")) as {
      models?: Array<{ slug?: unknown }>;
    };
    const slugs = (parsed.models ?? [])
      .map((entry) => entry?.slug)
      .filter((slug): slug is string => typeof slug === "string" && slug.length > 0);
    if (slugs.length === 0) return fallback;
    // Ensure the configured model is present, then dedupe (preserving order).
    return Array.from(new Set([configuredModel, ...slugs]));
  } catch {
    return fallback;
  }
}

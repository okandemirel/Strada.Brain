/**
 * What is known about a model, and who wins when two sources disagree
 * (design section 2). The one rule every price here follows: an unknown price
 * is unknown. It is never 0, because 0 reads as free.
 */

import type Database from "better-sqlite3";
import { isFreeModelId } from "../../../common/cost-model.js";
import { getLoggerSafe } from "../../../utils/logger.js";

/** Providers that run on the operator's own machine: a call on them costs nothing. */
export const LOCAL_PROVIDERS: ReadonlySet<string> = new Set(["ollama", "llamacpp", "lmstudio", "vllm"]);

/**
 * A price as a feed or a cache states it, read as evidence.
 *
 * Free by rule (a "-free"/":free" id, or a local provider) is 0 whatever the
 * source says. Otherwise a missing price is unknown, and so is a 0: feeds write
 * 0 for models they have no price for.
 */
export function evidencedPrice(value: number | null | undefined, provider: string, model: string): number | undefined {
  if (isFreeModelId(model) || LOCAL_PROVIDERS.has(provider.toLowerCase())) return 0;
  return value === null || value === undefined || value === 0 ? undefined : value;
}

// ─── Facts per feed provider ─────────────────────────────────────────────────

/** What one feed states about one model. An absent field is unknown. */
export interface ModelFacts {
  readonly contextWindow?: number;
  readonly maxOutputTokens?: number;
  readonly inputPricePerMillion?: number;
  readonly outputPricePerMillion?: number;
  readonly supportsVision?: boolean;
  readonly supportsToolCalling?: boolean;
  readonly supportsThinking?: boolean;
  /** The reasoning_effort values the model accepts; empty means it takes none. */
  readonly reasoningEfforts?: readonly string[];
  readonly releaseDate?: string;
  readonly status?: string;
}

export type FeedSource = "models.dev" | "litellm";

/** The order in which sources are believed, field by field. */
const SOURCE_ORDER: readonly FeedSource[] = ["models.dev", "litellm"];

export interface ModelFactRow extends ModelFacts {
  /** The feed's provider under Strada's spelling ("anthropic" is "claude"). */
  readonly feedProvider: string;
  readonly model: string;
}

/** The id a feed knows a configured model id by: OpenCode's "opencode/" namespace is Strada's, not the feed's. */
export function feedModelId(feedProvider: string, model: string): string {
  return feedProvider.startsWith("opencode") && model.startsWith("opencode/") ? model.slice("opencode/".length) : model;
}

/** `first`'s stated fields, then `second`'s. */
function fillGaps(first: ModelFacts, second: ModelFacts | undefined): ModelFacts {
  const stated = Object.fromEntries(Object.entries(first).filter(([, value]) => value !== undefined));
  return { ...second, ...stated };
}

interface FactColumns {
  source: string;
  feed_provider: string;
  model: string;
  context_window: number | null;
  max_output_tokens: number | null;
  input_price_per_million: number | null;
  output_price_per_million: number | null;
  supports_vision: number | null;
  supports_tool_calling: number | null;
  supports_thinking: number | null;
  reasoning_efforts: string | null;
  release_date: string | null;
  status: string | null;
}

const flag = (value: boolean | undefined): number | null => (value === undefined ? null : value ? 1 : 0);
const readFlag = (value: number | null): boolean | undefined => (value === null ? undefined : value === 1);

function factsOf(row: FactColumns): ModelFacts {
  return {
    contextWindow: row.context_window ?? undefined,
    maxOutputTokens: row.max_output_tokens ?? undefined,
    inputPricePerMillion: row.input_price_per_million ?? undefined,
    outputPricePerMillion: row.output_price_per_million ?? undefined,
    supportsVision: readFlag(row.supports_vision),
    supportsToolCalling: readFlag(row.supports_tool_calling),
    supportsThinking: readFlag(row.supports_thinking),
    reasoningEfforts: row.reasoning_efforts === null ? undefined : (JSON.parse(row.reasoning_efforts) as string[]),
    releaseDate: row.release_date ?? undefined,
    status: row.status ?? undefined,
  };
}

/**
 * The `model_facts` table: one row per (source, feed provider, model), every
 * fact column nullable, held in memory for lookups. Without a database it is
 * memory only. A source is replaced whole, and only by a fetch that returned
 * rows: a feed that is down keeps what it said last.
 */
export class ModelFactsStore {
  private db: Database.Database | null = null;
  private readonly bySource = new Map<FeedSource, Map<string, ModelFacts>>();

  attach(db: Database.Database): void {
    this.db = db;
    db.exec(`
      CREATE TABLE IF NOT EXISTS model_facts (
        source TEXT NOT NULL,
        feed_provider TEXT NOT NULL,
        model TEXT NOT NULL,
        context_window INTEGER,
        max_output_tokens INTEGER,
        input_price_per_million REAL,
        output_price_per_million REAL,
        supports_vision INTEGER,
        supports_tool_calling INTEGER,
        supports_thinking INTEGER,
        reasoning_efforts TEXT,
        release_date TEXT,
        status TEXT,
        PRIMARY KEY (source, feed_provider, model)
      )
    `);
    for (const row of db.prepare("SELECT * FROM model_facts").all() as FactColumns[]) {
      try {
        this.rowsOf(row.source as FeedSource).set(key(row.feed_provider, row.model), factsOf(row));
      } catch (error) {
        getLoggerSafe().warn("ModelFacts: skipping a corrupt row", { model: row.model, error: String(error) });
      }
    }
  }

  detach(): void {
    this.db = null;
  }

  get isEmpty(): boolean {
    return [...this.bySource.values()].every((rows) => rows.size === 0);
  }

  replace(source: FeedSource, rows: readonly ModelFactRow[]): void {
    if (rows.length === 0) return;
    const next = new Map<string, ModelFacts>();
    for (const { feedProvider, model, ...facts } of rows) {
      const slot = key(feedProvider, model);
      // A feed can list one model twice under one provider: the first row wins, the rest fill its gaps.
      const held = next.get(slot);
      next.set(slot, held ? fillGaps(held, facts) : facts);
    }
    this.bySource.set(source, next);
    this.persist(source, next);
  }

  /** What the feeds state about `model` under `feedProvider`; undefined when neither lists it. */
  get(feedProvider: string, model: string): ModelFacts | undefined {
    const slot = key(feedProvider, feedModelId(feedProvider, model));
    let merged: ModelFacts | undefined;
    for (const source of SOURCE_ORDER) {
      const facts = this.bySource.get(source)?.get(slot);
      if (facts) merged = merged ? fillGaps(merged, facts) : facts;
    }
    return merged;
  }

  private rowsOf(source: FeedSource): Map<string, ModelFacts> {
    let rows = this.bySource.get(source);
    if (!rows) this.bySource.set(source, (rows = new Map()));
    return rows;
  }

  private persist(source: FeedSource, rows: ReadonlyMap<string, ModelFacts>): void {
    const db = this.db;
    if (!db) return;
    try {
      const insert = db.prepare("INSERT INTO model_facts VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
      db.transaction(() => {
        db.prepare("DELETE FROM model_facts WHERE source = ?").run(source);
        for (const [slot, f] of rows) {
          const [feedProvider, model] = slot.split("\u0000");
          insert.run(
            source, feedProvider, model,
            f.contextWindow ?? null, f.maxOutputTokens ?? null,
            f.inputPricePerMillion ?? null, f.outputPricePerMillion ?? null,
            flag(f.supportsVision), flag(f.supportsToolCalling), flag(f.supportsThinking),
            f.reasoningEfforts === undefined ? null : JSON.stringify(f.reasoningEfforts),
            f.releaseDate ?? null, f.status ?? null,
          );
        }
      })();
    } catch (error) {
      getLoggerSafe().warn("ModelFacts save failed", { error: error instanceof Error ? error.message : String(error) });
    }
  }
}

const key = (feedProvider: string, model: string): string => `${feedProvider}\u0000${model}`;

/**
 * Model Intelligence Service
 *
 * Self-updating model metadata service that fetches model information from
 * external sources (LiteLLM, models.dev), caches in SQLite, and provides
 * a hardcoded fallback registry for offline operation.
 *
 * Merge strategy: LiteLLM (primary) -> models.dev (enrichment) -> SQLite cache. The
 * hardcoded static catalog only fills gaps: where a feed lists a declared model under
 * its own provider, what the feed states wins (selection/model-facts.ts).
 * Refresh interval: 24h by default (configured by runtime config).
 */

import { mkdirSync, existsSync } from "node:fs";
import { dirname } from "node:path";
import Database from "better-sqlite3";
import { configureSqlitePragmas } from "../../memory/unified/sqlite-pragmas.js";
import { getLogger } from "../../utils/logger.js";
import {
  DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH,
  extractProviderOfficialSignals,
  loadProviderSourceRegistry,
  type ProviderOfficialSnapshot,
  type ProviderOfficialSource,
} from "./provider-source-registry.js";
import type { ProviderCatalogHealth, RefreshResult } from "./provider-types.js";
import { providerRecordKey } from "./provider-identity.js";
import { CLAUDE_MODEL_CATALOG } from "./claude-model-catalog.js";
import {
  FETCH_TIMEOUT_MS,
  feedProviderKey,
  fetchLiteLLM,
  fetchModelsDev,
  mergeEnrichment,
  safeTextParse,
} from "./selection/model-feeds.js";
import { evidencedPrice, ModelFactsStore } from "./selection/model-facts.js";
import { seatFacts, seatPrice } from "./selection/seat-price.js";
import { installModelShapeLookup } from "./selection/model-shape.js";
import { installModelPriceLookup, type ModelRates } from "../../common/cost-model.js";

// Re-export RefreshResult so existing consumers of this module are unaffected
export type { RefreshResult } from "./provider-types.js";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export interface ModelInfo {
  readonly id: string;
  readonly provider: string;
  readonly contextWindow: number;
  readonly maxOutputTokens: number;
  /** Absent: the price is unknown. 0 means free by rule, never "not stated". */
  readonly inputPricePerMillion?: number;
  readonly outputPricePerMillion?: number;
  readonly supportsVision: boolean;
  readonly supportsThinking: boolean;
  readonly supportsToolCalling: boolean;
  readonly supportsStreaming: boolean;
  readonly lastUpdated: number;
}

// ---------------------------------------------------------------------------
// Hardcoded fallback registry
// ---------------------------------------------------------------------------

function buildHardcoded(): Map<string, ModelInfo> {
  const now = Date.now();
  const entries: Array<Omit<ModelInfo, "lastUpdated">> = [
    ...CLAUDE_MODEL_CATALOG,
    {
      id: "gpt-5.4",
      provider: "openai",
      contextWindow: 1_050_000,
      maxOutputTokens: 128_000,
      inputPricePerMillion: 2.5,
      outputPricePerMillion: 15,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "gpt-5.2",
      provider: "openai",
      contextWindow: 128_000,
      maxOutputTokens: 128_000,
      inputPricePerMillion: 1.75,
      outputPricePerMillion: 14,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "gemini-3.1-pro-preview",
      provider: "gemini",
      contextWindow: 1_000_000,
      maxOutputTokens: 65_000,
      inputPricePerMillion: 2,
      outputPricePerMillion: 12,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "gemini-3-flash-preview",
      provider: "gemini",
      contextWindow: 1_000_000,
      maxOutputTokens: 65_000,
      inputPricePerMillion: 0.5,
      outputPricePerMillion: 3,
      supportsVision: true,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "deepseek-chat",
      provider: "deepseek",
      contextWindow: 128_000,
      maxOutputTokens: 8_000,
      inputPricePerMillion: 0.28,
      outputPricePerMillion: 0.42,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "kimi-for-coding",
      provider: "kimi",
      contextWindow: 262_000,
      maxOutputTokens: 65_000,
      inputPricePerMillion: 0.6,
      outputPricePerMillion: 2.5,
      supportsVision: false,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "MiniMax-M2.7",
      provider: "minimax",
      contextWindow: 204_800,
      maxOutputTokens: 131_072,
      inputPricePerMillion: 0.30,
      outputPricePerMillion: 1.20,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "MiniMax-M2.7-highspeed",
      provider: "minimax",
      contextWindow: 204_800,
      maxOutputTokens: 131_072,
      inputPricePerMillion: 0.30,
      outputPricePerMillion: 1.20,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "MiniMax-M2.5",
      provider: "minimax",
      contextWindow: 196_608,
      maxOutputTokens: 65_536,
      inputPricePerMillion: 0.12,
      outputPricePerMillion: 0.99,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "MiniMax-M2.5-highspeed",
      provider: "minimax",
      contextWindow: 196_608,
      maxOutputTokens: 65_536,
      inputPricePerMillion: 0.12,
      outputPricePerMillion: 0.99,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "qwen3.5-plus",
      provider: "qwen",
      contextWindow: 1_000_000,
      maxOutputTokens: 65_000,
      inputPricePerMillion: 0.18,
      outputPricePerMillion: 1.56,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "mistral-large-3",
      provider: "mistral",
      contextWindow: 262_000,
      maxOutputTokens: 8_000,
      inputPricePerMillion: 0.5,
      outputPricePerMillion: 1.5,
      supportsVision: true,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "llama3.3",
      provider: "ollama",
      contextWindow: 8_000,
      maxOutputTokens: 4_000,
      inputPricePerMillion: 0,
      outputPricePerMillion: 0,
      supportsVision: false,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    // OpenCode (Zen/Go) catalog. Only the Zen DEFAULT is keyed BARE, because the
    // configured default (stored bare in OPENCODE_DEFAULT_MODEL) must resolve in
    // getModelInfo() to price correctly, and "qwen3.6-plus" is a Zen-specific id
    // absent from the live LiteLLM catalog. Every other entry keeps the "opencode/"
    // namespace: bare names like gpt-5.5 / claude-sonnet-4-6 / kimi-k2.6 also exist
    // in LiteLLM as native openai/anthropic/kimi rows, and the refresh merge keeps
    // the live row (adds hardcoded only `if (!this.models.has(id))`), so a bare key
    // would be shadowed and mis-attributed away from opencode. See opencode.ts.
    {
      id: "qwen3.6-plus",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 0.60,
      outputPricePerMillion: 3.00,
      supportsVision: true,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "opencode/gpt-5.5",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 1.75,
      outputPricePerMillion: 14.00,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "opencode/claude-sonnet-4-6",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 3.00,
      outputPricePerMillion: 15.00,
      supportsVision: true,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "opencode/deepseek-v4-flash",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 0.50,
      outputPricePerMillion: 2.00,
      supportsVision: false,
      supportsThinking: true,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "opencode/glm-5.1",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 0.30,
      outputPricePerMillion: 1.20,
      supportsVision: false,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
    {
      id: "opencode/kimi-k2.6",
      provider: "opencode",
      contextWindow: 128_000,
      maxOutputTokens: 8_192,
      inputPricePerMillion: 0.60,
      outputPricePerMillion: 3.00,
      supportsVision: false,
      supportsThinking: false,
      supportsToolCalling: true,
      supportsStreaming: true,
    },
  ];

  const map = new Map<string, ModelInfo>();
  for (const entry of entries) {
    map.set(entry.id, { ...entry, lastUpdated: now });
  }
  return map;
}

export const HARDCODED_MODELS: Map<string, ModelInfo> = buildHardcoded();

/**
 * Add the models the static catalog declares. A declared row keeps its id and
 * provider (Strada's identity for it) and fills whatever the feeds do not state.
 * Where a feed lists the model under that provider, the feed's limits, price and
 * capabilities win: the hand-written figures go stale (Claude Sonnet 5 was held
 * at 3/15 dollars long after its price fell). A listing without a price leaves
 * the price unknown, and another provider's listing says nothing about this row.
 */
function fillFromStaticCatalog(models: Map<string, ModelInfo>, facts: ModelFactsStore): void {
  for (const [id, declared] of HARDCODED_MODELS) {
    const feed = facts.get(declared.provider, id);
    models.set(
      id,
      feed
        ? {
            ...declared,
            contextWindow: feed.contextWindow ?? declared.contextWindow,
            maxOutputTokens: feed.maxOutputTokens ?? declared.maxOutputTokens,
            inputPricePerMillion: feed.inputPricePerMillion,
            outputPricePerMillion: feed.outputPricePerMillion,
            supportsVision: feed.supportsVision ?? declared.supportsVision,
            supportsToolCalling: feed.supportsToolCalling ?? declared.supportsToolCalling,
            supportsThinking: feed.supportsThinking ?? declared.supportsThinking,
          }
        : declared,
    );
  }
}

// ---------------------------------------------------------------------------
// SQLite row types
// ---------------------------------------------------------------------------

interface ModelRow {
  id: string;
  provider: string;
  context_window: number;
  max_output_tokens: number;
  input_price_per_million: number;
  output_price_per_million: number;
  supports_vision: number;
  supports_thinking: number;
  supports_tool_calling: number;
  supports_streaming: number;
  last_updated: number;
}

interface MetaRow {
  key: string;
  value: string;
}

interface ProviderSnapshotRow {
  provider: string;
  last_updated: number;
  source_urls_json: string;
  signals_json: string;
  feature_tags_json: string;
}

// ---------------------------------------------------------------------------
// Row conversion helper
// ---------------------------------------------------------------------------

function rowToModelInfo(row: ModelRow): ModelInfo {
  return {
    id: row.id,
    provider: row.provider,
    contextWindow: row.context_window,
    maxOutputTokens: row.max_output_tokens,
    // The column holds 0 for unknown; free by rule is read back as 0.
    inputPricePerMillion: evidencedPrice(row.input_price_per_million, row.provider, row.id),
    outputPricePerMillion: evidencedPrice(row.output_price_per_million, row.provider, row.id),
    supportsVision: row.supports_vision === 1,
    supportsThinking: row.supports_thinking === 1,
    supportsToolCalling: row.supports_tool_calling === 1,
    supportsStreaming: row.supports_streaming === 1,
    lastUpdated: row.last_updated,
  };
}

// ---------------------------------------------------------------------------
// ModelIntelligenceService
// ---------------------------------------------------------------------------

const DEFAULT_REFRESH_HOURS = 24;

export interface ModelIntelligenceServiceOptions {
  readonly refreshHours?: number;
  readonly providerSourcesPath?: string;
}

export interface InitializeModelIntelligenceOptions {
  readonly refreshOnInitialize?: boolean;
}

export class ModelIntelligenceService {
  private db: Database.Database | null = null;
  private models: Map<string, ModelInfo> = new Map();
  private readonly facts = new ModelFactsStore();
  private providerSnapshots: Map<string, ProviderOfficialSnapshot> = new Map();
  private refreshTimer: NodeJS.Timeout | null = null;
  private lastRefreshTimestamp = 0;
  private uninstallLookups: (() => void) | null = null;

  private stmtUpsert!: Database.Statement;
  private stmtGetAll!: Database.Statement;
  private stmtClearModels!: Database.Statement;
  private stmtUpsertProviderSnapshot!: Database.Statement;
  private stmtGetProviderSnapshots!: Database.Statement;
  private stmtClearProviderSnapshots!: Database.Statement;
  private stmtSetMeta!: Database.Statement;
  private stmtGetMeta!: Database.Statement;

  constructor(private readonly options: ModelIntelligenceServiceOptions = {}) {}

  private get refreshIntervalMs(): number {
    const hours = this.options.refreshHours ?? DEFAULT_REFRESH_HOURS;
    return hours * 60 * 60 * 1000;
  }

  private needsRefresh(): boolean {
    // A cache from a build without per-provider facts is stale however new it is.
    return this.isStale() || this.facts.isEmpty;
  }

  /**
   * Initialize the service: open/create DB, load cache, refresh if stale,
   * and start the periodic refresh timer.
   */
  async initialize(
    dbPath: string,
    options: InitializeModelIntelligenceOptions = {},
  ): Promise<void> {
    const logger = getLogger();

    try {
      const dir = dirname(dbPath);
      if (dir && dir !== "." && !existsSync(dir)) {
        mkdirSync(dir, { recursive: true });
      }

      this.db = new Database(dbPath);
      configureSqlitePragmas(this.db, "preferences");
      this.createTables();
      this.prepareStatements();
      this.facts.attach(this.db);
      this.loadFromDb();
      // Self-installed, so no construction site can forget them. The lookups read
      // the live facts, so a later refresh reaches providers already built.
      const uninstallPrice = installModelPriceLookup((provider, model) => this.getSeatPrice(provider, model));
      const uninstallShape = installModelShapeLookup((seat, model) => seatFacts(seat, model, this.facts));
      this.uninstallLookups = () => {
        uninstallPrice();
        uninstallShape();
      };

      logger.info("ModelIntelligence initialized", {
        cachedModels: this.models.size,
        dbPath,
      });

      const shouldRefreshOnInitialize = options.refreshOnInitialize ?? true;
      if (shouldRefreshOnInitialize && this.needsRefresh()) {
        const result = await this.refresh();
        logger.info("ModelIntelligence initial refresh", {
          modelsUpdated: result.modelsUpdated,
          source: result.source,
          errors: result.errors.length,
        });
      }

      this.startRefreshTimer();

      if (!shouldRefreshOnInitialize && this.needsRefresh()) {
        const initialRefresh = setTimeout(() => {
          this.refresh().catch((error) => {
            logger.warn("ModelIntelligence deferred refresh failed", {
              error: error instanceof Error ? error.message : String(error),
            });
          });
        }, 0);
        if (initialRefresh.unref) {
          initialRefresh.unref();
        }
      }
    } catch (error) {
      logger.warn("ModelIntelligence DB init failed, using hardcoded fallback", {
        error: error instanceof Error ? error.message : String(error),
      });
      this.uninstallLookups?.();
      this.uninstallLookups = null;
      this.facts.detach();
      this.db?.close();
      this.db = null;
      this.models = new Map(HARDCODED_MODELS);
    }
  }

  /**
   * Fetch model data from external sources, merge, and persist.
   * Falls back gracefully through the source chain.
   */
  async refresh(): Promise<RefreshResult> {
    const logger = getLogger();
    const errors: string[] = [];

    const officialSourceErrors = await this.refreshProviderOfficialSnapshots();
    errors.push(...officialSourceErrors);

    // 1. Try LiteLLM (primary)
    let fetched: Map<string, ModelInfo>;
    try {
      const feed = await fetchLiteLLM();
      this.facts.replace("litellm", feed.facts);
      fetched = feed.models;
    } catch (error) {
      const msg = `LiteLLM: ${error instanceof Error ? error.message : String(error)}`;
      errors.push(msg);
      fetched = new Map();
    }

    // 2. Try models.dev (enrichment)
    let enrichment: Map<string, Partial<ModelInfo>>;
    try {
      const feed = await fetchModelsDev();
      this.facts.replace("models.dev", feed.facts);
      enrichment = feed.models;
    } catch (error) {
      const msg = `models.dev: ${error instanceof Error ? error.message : String(error)}`;
      errors.push(msg);
      enrichment = new Map();
    }

    // 3. Merge enrichment into primary
    if (fetched.size > 0) {
      mergeEnrichment(fetched, enrichment);
      fillFromStaticCatalog(fetched, this.facts);
      this.models = fetched;

      this.saveToDb();
      this.setLastRefresh(Date.now());

      logger.info("ModelIntelligence refreshed from LiteLLM", {
        modelCount: this.models.size,
      });

      return { modelsUpdated: this.models.size, source: "litellm", errors };
    }

    // 4. models.dev only (LiteLLM returned nothing)
    if (enrichment.size > 0) {
      const fromEnrichment = new Map<string, ModelInfo>();
      mergeEnrichment(fromEnrichment, enrichment);

      for (const [id, model] of fromEnrichment) {
        if (!this.models.has(id)) {
          this.models.set(id, model);
        }
      }
      fillFromStaticCatalog(this.models, this.facts);

      this.saveToDb();
      this.setLastRefresh(Date.now());

      logger.info("ModelIntelligence refreshed from models.dev", {
        modelCount: this.models.size,
      });

      return { modelsUpdated: this.models.size, source: "models.dev", errors };
    }

    // 5. Both fetchers failed — use cached data if available
    if (this.models.size > 0) {
      logger.warn("ModelIntelligence refresh failed, using cached data", { errors });
      return { modelsUpdated: 0, source: "cache", errors };
    }

    // 6. No cache either — use hardcoded
    this.models = new Map(HARDCODED_MODELS);
    this.setLastRefresh(Date.now());
    this.saveToDb();
    logger.warn("ModelIntelligence using hardcoded fallback", { errors });

    return { modelsUpdated: HARDCODED_MODELS.size, source: "hardcoded", errors };
  }

  /**
   * Look up a model by its id. Falls back to hardcoded if not found in live registry.
   *
   * Preset default model ids are sometimes slash-prefixed/aliased
   * (e.g. "openai/gpt-oss-120b", "meta-llama/Llama-4-...", "accounts/fireworks/models/...").
   * The remote catalog (LiteLLM) stores entries under the prefix-stripped id
   * (everything after the last "/"). To reconcile the keyspace we try the exact id
   * first, then the prefix-stripped tail, against both the live and hardcoded maps.
   */
  getModelInfo(modelId: string): ModelInfo | undefined {
    // The registry holds the declared models already filled from the feeds; the
    // static catalog alone answers only before a registry is loaded.
    const exact = this.models.get(modelId) ?? HARDCODED_MODELS.get(modelId);
    if (exact) return exact;

    const slashIdx = modelId.lastIndexOf("/");
    if (slashIdx >= 0) {
      const stripped = modelId.slice(slashIdx + 1);
      if (stripped && stripped !== modelId) {
        return this.models.get(stripped) ?? HARDCODED_MODELS.get(stripped);
      }
    }
    return undefined;
  }

  /** The price of `model` on the seat that serves it; undefined when unknown (selection/seat-price.ts). */
  getSeatPrice(seat: string, model: string): ModelRates | undefined {
    return seatPrice(seat, model, this.facts, HARDCODED_MODELS);
  }

  /** Return all models for a given provider name. */
  getProviderModels(provider: string): ModelInfo[] {
    // Rows are stored under Strada's provider key (see feedProviderKey), so a
    // lookup by any accepted spelling ("anthropic", "Kimi (Moonshot)") folds too.
    const key = providerRecordKey(provider);
    const results: ModelInfo[] = [];
    for (const model of this.models.values()) {
      if (model.provider === key) {
        results.push(model);
      }
    }
    return results;
  }

  getProviderOfficialSnapshot(provider: string): ProviderOfficialSnapshot | undefined {
    return this.providerSnapshots.get(provider.toLowerCase());
  }

  getCatalogHealth(provider?: string): ProviderCatalogHealth | undefined {
    const normalizedProvider = provider?.trim().toLowerCase();
    const snapshot = normalizedProvider ? this.providerSnapshots.get(normalizedProvider) : undefined;
    const snapshotAgeMs = snapshot ? Math.max(0, Date.now() - snapshot.lastUpdated) : undefined;
    return {
      refreshIntervalMs: this.refreshIntervalMs,
      stale: snapshotAgeMs !== undefined
        ? snapshotAgeMs > this.refreshIntervalMs
        : this.isStale(),
      snapshotAgeMs,
    };
  }

  /** Returns true if the last refresh was more than the configured interval ago. */
  isStale(): boolean {
    const lastRefresh = this.lastRefreshTimestamp || this.getLastRefresh();
    if (lastRefresh === 0) return true;
    return Date.now() - lastRefresh > this.refreshIntervalMs;
  }

  /**
   * Every model currently in the registry.
   *
   * The registry is the merge of (a) the SQLite cache written by the last
   * successful refresh and (b) the embedded seed list, so this reflects live
   * catalog data whenever a refresh has ever succeeded on this machine, and
   * degrades to the seed list otherwise. Callers that need to rank or offer
   * models — delegation tier derivation, the setup wizard — read this rather
   * than embedding their own list.
   */
  getAllModels(): ModelInfo[] {
    return [...this.models.values()];
  }

  /** Total number of models currently in the registry. */
  get size(): number {
    return this.models.size;
  }

  /** Stop the refresh timer and close the database. */
  shutdown(): void {
    if (this.refreshTimer) {
      clearInterval(this.refreshTimer);
      this.refreshTimer = null;
    }
    this.uninstallLookups?.();
    this.uninstallLookups = null;
    this.facts.detach();
    this.db?.close();
    this.db = null;
  }

  // -------------------------------------------------------------------------
  // Private: SQLite operations
  // -------------------------------------------------------------------------

  private createTables(): void {
    this.db!.exec(`
      CREATE TABLE IF NOT EXISTS model_info (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        context_window INTEGER NOT NULL,
        max_output_tokens INTEGER NOT NULL,
        input_price_per_million REAL NOT NULL,
        output_price_per_million REAL NOT NULL,
        supports_vision INTEGER NOT NULL DEFAULT 0,
        supports_thinking INTEGER NOT NULL DEFAULT 0,
        supports_tool_calling INTEGER NOT NULL DEFAULT 0,
        supports_streaming INTEGER NOT NULL DEFAULT 0,
        last_updated INTEGER NOT NULL
      )
    `);

    this.db!.exec(`
      CREATE TABLE IF NOT EXISTS model_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      )
    `);

    this.db!.exec(`
      CREATE TABLE IF NOT EXISTS provider_official_snapshot (
        provider TEXT PRIMARY KEY,
        last_updated INTEGER NOT NULL,
        source_urls_json TEXT NOT NULL,
        signals_json TEXT NOT NULL,
        feature_tags_json TEXT NOT NULL
      )
    `);
  }

  private prepareStatements(): void {
    this.stmtUpsert = this.db!.prepare(`
      INSERT OR REPLACE INTO model_info
        (id, provider, context_window, max_output_tokens,
         input_price_per_million, output_price_per_million,
         supports_vision, supports_thinking, supports_tool_calling, supports_streaming,
         last_updated)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    `);

    this.stmtGetAll = this.db!.prepare("SELECT * FROM model_info");

    this.stmtClearModels = this.db!.prepare("DELETE FROM model_info");

    this.stmtUpsertProviderSnapshot = this.db!.prepare(`
      INSERT OR REPLACE INTO provider_official_snapshot
        (provider, last_updated, source_urls_json, signals_json, feature_tags_json)
      VALUES (?, ?, ?, ?, ?)
    `);

    this.stmtGetProviderSnapshots = this.db!.prepare(
      "SELECT * FROM provider_official_snapshot",
    );

    this.stmtClearProviderSnapshots = this.db!.prepare(
      "DELETE FROM provider_official_snapshot",
    );

    this.stmtSetMeta = this.db!.prepare(
      "INSERT OR REPLACE INTO model_meta (key, value) VALUES (?, ?)",
    );

    this.stmtGetMeta = this.db!.prepare(
      "SELECT value FROM model_meta WHERE key = ?",
    );
  }

  private loadFromDb(): void {
    if (!this.db) return;

    try {
      const rows = this.stmtGetAll.all() as ModelRow[];
      for (const row of rows) {
        // A cache written before feed names were mapped holds rows under
        // "anthropic", "together_ai", …; read them under Strada's key.
        const model = rowToModelInfo(row);
        this.models.set(row.id, { ...model, provider: feedProviderKey(model.provider) });
      }
      if (this.models.size > 0) fillFromStaticCatalog(this.models, this.facts);
    } catch {
      // DB might be empty on first run
    }

    try {
      const snapshotRows = this.stmtGetProviderSnapshots.all() as ProviderSnapshotRow[];
      for (const row of snapshotRows) {
        try {
          this.providerSnapshots.set(row.provider, {
            provider: row.provider,
            lastUpdated: row.last_updated,
            sourceUrls: JSON.parse(row.source_urls_json) as string[],
            signals: JSON.parse(row.signals_json) as ProviderOfficialSnapshot["signals"],
            featureTags: JSON.parse(row.feature_tags_json) as string[],
          });
        } catch (err) {
          getLogger().warn("ModelIntelligence: skipping corrupt provider snapshot row", {
            provider: row.provider,
            err,
          });
        }
      }
    } catch {
      // DB might be empty or older schema on first run
    }
  }

  private saveToDb(): void {
    if (!this.db) return;

    try {
      const upsertMany = this.db.transaction((models: ModelInfo[]) => {
        // The in-memory map is the whole registry, so the table is replaced
        // rather than upserted: rows a refresh no longer produces (non-chat
        // models, rows under a feed's own provider name) must not reload.
        this.stmtClearModels.run();
        for (const m of models) {
          this.stmtUpsert.run(
            m.id,
            m.provider,
            m.contextWindow,
            m.maxOutputTokens,
            m.inputPricePerMillion ?? 0,
            m.outputPricePerMillion ?? 0,
            m.supportsVision ? 1 : 0,
            m.supportsThinking ? 1 : 0,
            m.supportsToolCalling ? 1 : 0,
            m.supportsStreaming ? 1 : 0,
            m.lastUpdated,
          );
        }
      });

      upsertMany([...this.models.values()]);
    } catch (error) {
      getLogger().warn("ModelIntelligence DB save failed", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  private saveProviderSnapshotsToDb(): void {
    if (!this.db) return;

    try {
      const upsertMany = this.db.transaction((snapshots: ProviderOfficialSnapshot[]) => {
        this.stmtClearProviderSnapshots.run();
        for (const snapshot of snapshots) {
          this.stmtUpsertProviderSnapshot.run(
            snapshot.provider,
            snapshot.lastUpdated,
            JSON.stringify(snapshot.sourceUrls),
            JSON.stringify(snapshot.signals),
            JSON.stringify(snapshot.featureTags),
          );
        }
      });

      upsertMany([...this.providerSnapshots.values()]);
    } catch (error) {
      getLogger().warn("Provider official snapshot save failed", {
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  private getLastRefresh(): number {
    if (!this.db) return 0;
    try {
      const row = this.stmtGetMeta.get("last_refresh") as MetaRow | undefined;
      return row ? Number(row.value) : 0;
    } catch {
      return 0;
    }
  }

  private setLastRefresh(timestamp: number): void {
    this.lastRefreshTimestamp = timestamp;
    if (!this.db) return;
    try {
      this.stmtSetMeta.run("last_refresh", String(timestamp));
    } catch {
      // Non-critical
    }
  }

  // -------------------------------------------------------------------------
  // Private: Refresh timer
  // -------------------------------------------------------------------------

  private startRefreshTimer(): void {
    if (this.refreshTimer) return;

    this.refreshTimer = setInterval(() => {
      this.refresh().catch((error) => {
        getLogger().warn("ModelIntelligence periodic refresh failed", {
          error: error instanceof Error ? error.message : String(error),
        });
      });
    }, this.refreshIntervalMs);

    // Allow the process to exit even if the timer is running
    if (this.refreshTimer.unref) {
      this.refreshTimer.unref();
    }
  }

  private async fetchOfficialSourceContent(source: ProviderOfficialSource): Promise<string> {
    const response = await fetch(source.url, {
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
      headers: {
        "User-Agent": "Strada.Brain/1.0 (+https://github.com/okandemirel/Strada.Brain)",
      },
    });

    if (!response.ok) {
      throw new Error(`HTTP ${response.status}`);
    }

    return safeTextParse(response, source.label ?? source.url);
  }

  private async refreshProviderOfficialSnapshots(): Promise<string[]> {
    const logger = getLogger();
    const registry = loadProviderSourceRegistry(
      this.options.providerSourcesPath ?? DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH,
    );
    const providers = Object.entries(registry.providers);
    if (providers.length === 0) {
      return [];
    }

    const errors: string[] = [];
    const nextSnapshots = new Map<string, ProviderOfficialSnapshot>();
    let hadSuccessfulFetch = false;

    for (const [provider, sources] of providers) {
      const providerSignals: ProviderOfficialSnapshot["signals"] = [];
      const sourceUrls: string[] = [];
      let fetchedSourceCount = 0;

      for (const source of sources) {
        try {
          const content = await this.fetchOfficialSourceContent(source);
          fetchedSourceCount += 1;
          hadSuccessfulFetch = true;
          providerSignals.push(...extractProviderOfficialSignals(provider, source, content));
          sourceUrls.push(source.url);
        } catch (error) {
          errors.push(`${provider}:${source.url} — ${error instanceof Error ? error.message : String(error)}`);
        }
      }

      if (providerSignals.length === 0) {
        const cached = this.providerSnapshots.get(provider);
        if (cached && fetchedSourceCount === 0) {
          nextSnapshots.set(provider, cached);
        }
        continue;
      }

      const featureTags = [...new Set(providerSignals.flatMap((signal) => signal.tags))];
      nextSnapshots.set(provider, {
        provider,
        lastUpdated: Date.now(),
        sourceUrls,
        signals: providerSignals.slice(0, 20),
        featureTags,
      });
    }

    if (hadSuccessfulFetch || nextSnapshots.size > 0) {
      this.providerSnapshots = nextSnapshots;
      this.saveProviderSnapshotsToDb();
      logger.info("Provider official sources refreshed", {
        providers: nextSnapshots.size,
      });
    }

    return errors;
  }
}

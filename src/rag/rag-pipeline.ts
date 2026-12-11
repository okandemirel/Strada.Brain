import { readFile } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { createHash } from "node:crypto";
import { glob } from "glob";
import type {
  FormattedContext,
  IRAGPipeline,
  IEmbeddingProvider,
  IVectorStore,
  SearchOptions,
  SearchResult,
  RAGSearchResult,
  ContextBudget,
  IndexingStats,
  VectorEntry,
} from "./rag.interface.js";
import { isCodeChunk, isRagIndexableFile, RAG_INDEXABLE_EXTENSIONS } from "./rag.interface.js";
import { createBrand } from "../types/index.js";
import { chunkCSharpFile } from "./chunker.js";
import { rerankResults } from "./reranker.js";
import { createFilePatternFilter } from "./file-pattern.js";
import { getLogger } from "../utils/logger.js";
import { FileVectorStore } from "./vector-store.js";
import { createHNSWVectorStore, isHnswAvailable, type IHNSWVectorStore } from "./hnsw/hnsw-vector-store.js";
import { existsSync } from "node:fs";

const DEFAULT_TOP_K = 8;
const DEFAULT_MIN_SCORE = 0.15;
const DEFAULT_CANDIDATE_MULTIPLIER = 3;

const DEFAULT_BUDGET: ContextBudget = {
  maxTokens: 4000,
  truncationStrategy: "drop_lowest",
  contextLines: 2,
};

/**
 * Recorded for a file the store holds chunks for but whose file hash it cannot
 * report (chunks written before the stamp existed, or disagreeing with each
 * other). It matches no real digest, so the file is re-indexed — while still
 * being known to the deletion sweep.
 */
const UNKNOWN_FILE_HASH = "unknown";

/** 16-char hex SHA-256 digest of content. */
function hashContent(content: string): string {
  return createHash("sha256").update(content).digest("hex").substring(0, 16);
}

export interface RAGPipelineConfig {
  /** Use HNSW index for vector search (default: true) */
  useHNSW?: boolean;
  /** HNSW configuration options */
  hnswConfig?: {
    M?: number;
    efConstruction?: number;
    efSearch?: number;
    maxElements?: number;
  };
  /** Force migration from legacy format */
  forceMigration?: boolean;
  /** RAG_CONTEXT_MAX_TOKENS: the token budget of an unbudgeted format call (default 4000). */
  contextMaxTokens?: number;
}

export class RAGPipeline implements IRAGPipeline {
  private readonly embeddingProvider: IEmbeddingProvider;
  private readonly vectorStore: IVectorStore;
  private useHNSW: boolean;
  private hnswStore?: IHNSWVectorStore;

  /** filePath → content hash of the last indexed version */
  private fileHashes: Map<string, string> = new Map();

  /** Every project root indexProject has walked; chunk paths sit under these. */
  private readonly indexedRoots = new Set<string>();

  /**
   * ONE UPDATE OF A FILE AT A TIME, IN THE ORDER THEY WERE ASKED FOR.
   *
   * Bootstrap's indexProject runs in the background while the same boot
   * salvages crashed leases into the checkout, and runs publish into it. The
   * walk read a file, embedded it, and stored what it had read: a newer
   * version published and indexed meanwhile was overwritten with the old one,
   * and a file an undo had removed came back (board task #141, measured in
   * rag-pipeline-concurrent-index.test.ts). Now every update of a file waits
   * for the one asked before it, and the walk reads the file in its own turn.
   */
  private readonly fileUpdates = new Map<string, Promise<unknown>>();
  /** Per file, the number of the last update asked for it (`asked` counts them all). */
  private readonly lastAsked = new Map<string, number>();
  private asked = 0;

  private stats: IndexingStats = {
    totalFiles: 0,
    totalChunks: 0,
    indexedAt: createBrand(Date.now(), "TimestampMs" as const),
    durationMs: createBrand(0, "DurationMs" as const),
    changedFiles: 0,
    errors: [],
  };

  private config: RAGPipelineConfig;

  constructor(
    embeddingProvider: IEmbeddingProvider, 
    vectorStore: IVectorStore,
    config: RAGPipelineConfig = {}
  ) {
    this.embeddingProvider = embeddingProvider;
    this.vectorStore = vectorStore;
    this.config = {
      useHNSW: true,
      ...config,
    };
    this.useHNSW = (this.config.useHNSW ?? true) && isHnswAvailable();
  }

  get contextMaxTokens(): number {
    return this.config.contextMaxTokens ?? DEFAULT_BUDGET.maxTokens;
  }

  // ---------------------------------------------------------------------------
  // Lifecycle
  // ---------------------------------------------------------------------------

  async initialize(): Promise<void> {
    // Check if we should use HNSW
    if (this.useHNSW && this.vectorStore instanceof FileVectorStore) {
      const storePath = this.getStorePath();
      
      if (storePath) {
        await this.initializeHNSW(storePath);
      } else {
        // Fall back to provided vector store
        await this.vectorStore.initialize();
      }
    } else {
      await this.vectorStore.initialize();
    }

    this.rebuildFileHashesFromStore();
  }

  /**
   * A BOOT MUST KNOW WHAT THE INDEX ALREADY HAS. fileHashes only ever lived in
   * memory, so after a restart it was empty: indexProject's sweep had nothing to
   * compare the project against (a deleted file's chunks answered searches for
   * ever) and every single file was re-chunked and re-embedded on every boot
   * (D46 / audit 05.F2). Rebuild it from the store's own chunk metadata — the
   * file hash each chunk was stamped with at indexing time.
   */
  private rebuildFileHashesFromStore(): void {
    const store: IVectorStore = this.hnswStore ?? this.vectorStore;
    const indexed = store.listIndexedFiles?.();
    if (!indexed) {
      getLogger().debug("[RAGPipeline] Store cannot list indexed files; every file will be re-indexed");
      return;
    }

    const rebuilt = new Map<string, string>();
    let unknownHashes = 0;
    for (const entry of indexed) {
      if (!entry.filePath) continue;
      // UNKNOWN_FILE_HASH never equals a real 16-hex digest, so the file is
      // re-embedded on this boot — but it IS in the map, so the deletion sweep
      // can still drop it when the file is gone.
      if (entry.fileContentHash === undefined) unknownHashes += 1;
      rebuilt.set(entry.filePath, entry.fileContentHash ?? UNKNOWN_FILE_HASH);
    }

    this.fileHashes = rebuilt;
    getLogger().info("[RAGPipeline] Recovered indexed-file hashes from the store", {
      files: rebuilt.size,
      unknownHashes,
    });
  }

  private getStorePath(): string | null {
    // Try to extract path from FileVectorStore
    // This is a bit hacky but necessary for migration
    const store = this.vectorStore as unknown as { storePath?: string };
    return store.storePath ?? null;
  }

  private async initializeHNSW(storePath: string): Promise<void> {
    try {
      const hnswPath = join(storePath, "hnsw");
      const legacyVectorsPath = join(storePath, "vectors.bin");
      const legacyChunksPath = join(storePath, "chunks.json");
      const hnswIndexPath = join(hnswPath, "hnsw.index");

      // Check if HNSW index exists
      const hnswExists = existsSync(hnswIndexPath);
      // Check if legacy format exists
      const legacyExists = existsSync(legacyVectorsPath) && existsSync(legacyChunksPath);

      if (hnswExists) {
        // Use existing HNSW index
        getLogger().info("[RAGPipeline] Loading existing HNSW index");
        this.hnswStore = await createHNSWVectorStore(hnswPath, {
          dimensions: this.embeddingProvider.dimensions,
          maxElements: this.config.hnswConfig?.maxElements ?? 100000,
          M: this.config.hnswConfig?.M ?? 16,
          efConstruction: this.config.hnswConfig?.efConstruction ?? 200,
          efSearch: this.config.hnswConfig?.efSearch ?? 128,
          metric: "cosine",
        });
      } else if (legacyExists || this.config.forceMigration) {
        // Migrate from legacy format
        getLogger().info("[RAGPipeline] Migrating to HNSW index");
        this.hnswStore = await createHNSWVectorStore(hnswPath, {
          dimensions: this.embeddingProvider.dimensions,
          maxElements: this.config.hnswConfig?.maxElements ?? 100000,
          M: this.config.hnswConfig?.M ?? 16,
          efConstruction: this.config.hnswConfig?.efConstruction ?? 200,
          efSearch: this.config.hnswConfig?.efSearch ?? 128,
          metric: "cosine",
        });
        
        // Migration is handled automatically in HNSWVectorStore.initialize()
      } else {
        // Create new HNSW index
        getLogger().info("[RAGPipeline] Creating new HNSW index");
        this.hnswStore = await createHNSWVectorStore(hnswPath, {
          dimensions: this.embeddingProvider.dimensions,
          maxElements: this.config.hnswConfig?.maxElements ?? 100000,
          M: this.config.hnswConfig?.M ?? 16,
          efConstruction: this.config.hnswConfig?.efConstruction ?? 200,
          efSearch: this.config.hnswConfig?.efSearch ?? 128,
          metric: "cosine",
        });
      }

      // HNSW is now the source of truth. Any legacy vectors.bin/chunks.json
      // were migrated into HNSW by createHNSWVectorStore().initialize() above,
      // so we deliberately do NOT keep mirroring writes to the legacy store
      // (it was never read for search — only double disk/memory + divergence).
      getLogger().info("[RAGPipeline] HNSW initialized", {
        dimensions: this.embeddingProvider.dimensions,
        storePath: hnswPath,
      });
    } catch (error) {
      getLogger().warn("[RAGPipeline] HNSW initialization failed, falling back to legacy store", {
        error: error instanceof Error ? error.message : String(error),
      });
      this.useHNSW = false;
      await this.vectorStore.initialize();
    }
  }

  async shutdown(): Promise<void> {
    if (this.hnswStore) {
      await this.hnswStore.shutdown();
    } else {
      await this.vectorStore.shutdown();
    }
  }

  // ---------------------------------------------------------------------------
  // Indexing
  // ---------------------------------------------------------------------------

  async indexFile(filePath: string, content: string): Promise<number> {
    // Only extensions with a chunker are indexable (see RAG_INDEXABLE_EXTENSIONS).
    if (!isRagIndexableFile(filePath)) {
      return 0;
    }
    return this.inTurn(filePath, () => this.indexContent(filePath, content));
  }

  /** Run `update` once every update of `filePath` asked for before it has settled (see fileUpdates). */
  private inTurn<T>(filePath: string, update: () => Promise<T>): Promise<T> {
    this.asked += 1;
    this.lastAsked.set(filePath, this.asked);
    const previous = this.fileUpdates.get(filePath);
    const run = previous ? previous.then(update) : update();
    const settled = run.then(() => undefined, () => undefined);
    this.fileUpdates.set(filePath, settled);
    void settled.then(() => {
      if (this.fileUpdates.get(filePath) === settled) this.fileUpdates.delete(filePath);
    });
    return run;
  }

  private async indexContent(filePath: string, content: string): Promise<number> {
    const contentHash = hashContent(content);

    // Skip unchanged files.
    if (this.fileHashes.get(filePath) === contentHash) {
      return 0;
    }

    const chunks = chunkCSharpFile(filePath, content);
    // A FILE THAT NOW CHUNKS TO NOTHING STILL HAD CHUNKS. The early return
    // recorded the new hash and left the old vectors in place, so a file
    // emptied (or gutted to comments) kept answering searches with the
    // implementation it no longer has — for ever, because the next index sees
    // an unchanged hash (Codex 2026-09-13 AG#14).
    await this.removeByFile(filePath);
    if (chunks.length === 0) {
      this.fileHashes.set(filePath, contentHash);
      return 0;
    }

    // Embed all chunk contents in a single batch.
    const texts = chunks.map((c) => c.content);
    const embeddingResult = await this.embeddingProvider.embed(texts);
    const logger = getLogger();
    const entries: VectorEntry[] = [];
    let skippedChunkCount = 0;

    for (const [index, chunk] of chunks.entries()) {
      const vector = embeddingResult.embeddings[index];
      if (!Array.isArray(vector) || vector.length === 0) {
        skippedChunkCount += 1;
        continue;
      }

      entries.push({
        id: chunk.id,
        vector,
        // Stamp the FILE hash on the chunk: this is what a later boot reads back
        // to know it already has this version of the file (D46).
        chunk: { ...chunk, fileContentHash: contentHash },
        addedAt: Date.now(),
        accessCount: 0,
      });
    }

    if (entries.length === 0) {
      throw new Error(
        `Embedding provider returned no valid vectors for ${chunks.length} chunk(s) in ${relative(process.cwd(), filePath) || filePath}`,
      );
    }

    if (skippedChunkCount > 0) {
      logger.warn("[RAGPipeline] Skipping chunk(s) with missing embeddings", {
        filePath,
        totalChunks: chunks.length,
        indexedChunks: entries.length,
        skippedChunks: skippedChunkCount,
      });
    }

    // HNSW is the source of truth when active; otherwise use the legacy store.
    if (this.hnswStore) {
      await this.hnswStore.upsert(entries);
    } else {
      await this.vectorStore.upsert(entries);
    }
    
    this.fileHashes.set(filePath, contentHash);

    return entries.length;
  }

  async removeFile(filePath: string): Promise<void> {
    await this.inTurn(filePath, async () => {
      await this.removeByFile(filePath);
      this.fileHashes.delete(filePath);
    });
  }

  private async removeByFile(filePath: string): Promise<void> {
    if (this.hnswStore) {
      await this.hnswStore.removeByFile(filePath);
    } else {
      await this.vectorStore.removeByFile(filePath);
    }
  }

  async indexProject(projectPath: string): Promise<IndexingStats> {
    const startTime = Date.now();
    const logger = getLogger();
    this.indexedRoots.add(resolve(projectPath));
    // Updates asked for after this point are newer than anything the glob below sees.
    const began = this.asked;

    // The glob must match what indexFile accepts. It had drifted to twelve
    // extensions while indexFile only ever chunked .cs, so every .ts/.md/.json
    // match was read from disk, dropped at the gate, and still counted in
    // totalFiles — the report claimed ~2x the files it indexed. Scan only the
    // indexable set so totalFiles is the number of files actually handed to
    // the chunker (audited 2026-09-02).
    const files = await glob(
      RAG_INDEXABLE_EXTENSIONS.map((ext) => `**/*${ext}`),
      {
        cwd: projectPath,
        absolute: true,
        ignore: ["**/Library/**", "**/Temp/**", "**/node_modules/**", "**/.git/**", "**/dist/**", "**/build/**"],
      },
    );

    logger.info("[RAGPipeline] Indexing project", {
      projectPath,
      fileCount: files.length,
    });

    let changedFiles = 0;
    const errors: Array<{ filePath: string; error: string }> = [];

    for (const filePath of files) {
      try {
        // Read in this file's turn: an update asked for before it has landed, one asked after it lands after.
        const indexed = await this.inTurn(filePath, async () => this.indexContent(filePath, await readFile(filePath, "utf8")));
        if (indexed > 0) {
          changedFiles++;
        }
      } catch (err) {
        const errorMsg = err instanceof Error ? err.message : String(err);
        logger.warn("[RAGPipeline] Failed to index file", { filePath, error: errorMsg });
        errors.push({ filePath, error: errorMsg });
      }
    }

    // A FILE THAT IS GONE MUST STOP ANSWERING. Indexing only walked what
    // exists, so a deleted file's vectors stayed in the store and kept being
    // retrieved as the project's code (Codex 2026-09-13 AG#14).
    // ...BUT ONLY WHAT IS GONE. The glob is as old as the walk: a file
    // published, salvaged or put back while it ran is not in it, and its
    // update, asked for after the walk began, stands (board task #141).
    const present = new Set(files);
    let removedFiles = 0;
    for (const indexed of [...this.fileHashes.keys()]) {
      if (present.has(indexed)) continue;
      if ((this.lastAsked.get(indexed) ?? 0) > began) continue;
      try {
        // An update asked for from here on lands after this removal.
        await this.inTurn(indexed, async () => {
          await this.removeByFile(indexed);
          this.fileHashes.delete(indexed);
        });
        removedFiles++;
      } catch (err) {
        const errorMsg = err instanceof Error ? err.message : String(err);
        logger.warn("[RAGPipeline] Failed to drop a deleted file from the index", { filePath: indexed, error: errorMsg });
        errors.push({ filePath: indexed, error: errorMsg });
      }
    }
    if (removedFiles > 0) logger.info("[RAGPipeline] Dropped files that no longer exist", { removedFiles });

    // Get count from appropriate store
    const chunkCount = this.hnswStore?.count() ?? this.vectorStore.count();

    this.stats = {
      // Every globbed file has an indexable extension, so this is the count of
      // files handed to the chunker — not a raw scan count.
      totalFiles: files.length,
      totalChunks: chunkCount,
      indexedAt: createBrand(Date.now(), "TimestampMs" as const),
      durationMs: createBrand(Date.now() - startTime, "DurationMs" as const),
      changedFiles,
      errors,
    };

    logger.info("[RAGPipeline] Indexing complete", this.stats);
    return this.stats;
  }

  // ---------------------------------------------------------------------------
  // Search
  // ---------------------------------------------------------------------------

  async search(query: string, options?: SearchOptions): Promise<SearchResult[]> {
    const topK = options?.topK ?? DEFAULT_TOP_K;
    const minScore = options?.minScore ?? DEFAULT_MIN_SCORE;
    const candidateMultiplier = options?.candidateMultiplier ?? DEFAULT_CANDIDATE_MULTIPLIER;

    // Use pre-computed embedding if provided, otherwise embed the query.
    let queryVector: number[];
    if (options?.queryEmbedding) {
      queryVector = options.queryEmbedding;
    } else {
      const embeddingResult = await this.embeddingProvider.embed([query]);
      queryVector = embeddingResult.embeddings[0]!;
      if (!Array.isArray(queryVector) || queryVector.length === 0) {
        throw new Error("Embedding provider returned no query vector");
      }
    }

    // Determine which store to use for search
    const store = this.hnswStore ?? this.vectorStore;
    const inScope = this.fileScopeFilter(options);

    // Retrieve an oversized candidate set to allow filtering and reranking.
    // A file filter over the global top-K window answered "no results"
    // whenever the in-scope code ranked below unrelated files, so a scoped
    // search ranks the whole store.
    const candidates = await store.search(
      queryVector,
      inScope ? Math.max(store.count(), topK * candidateMultiplier) : topK * candidateMultiplier
    );

    // Optional pre-filters.
    const filtered = candidates.filter((hit) => {
      if (options?.kinds && !options.kinds.includes(hit.chunk.kind)) {
        return false;
      }
      if (inScope && !inScope(hit.chunk.filePath)) {
        return false;
      }
      return true;
    });

    // Convert to RAGSearchResult format
    const searchResults: RAGSearchResult[] = filtered.map(hit => ({
      chunk: hit.chunk,
      vectorScore: hit.score,
      finalScore: hit.score,
    }));

    // Rerank.
    const reranked = rerankResults(searchResults, query);

    // Apply minimum score threshold and slice to topK.
    return reranked.filter((r) => r.finalScore >= minScore).slice(0, topK);
  }

  /**
   * The options' filePattern as a predicate over chunk paths, or undefined when
   * there is none. The glob is tried against the caller's root and every root
   * this index was built from: a run's tools see its lease, while the chunks
   * carry the paths of the checkout indexProject walked.
   */
  fileScopeFilter(options?: SearchOptions): ((filePath: string) => boolean) | undefined {
    if (!options?.filePattern) return undefined;
    return createFilePatternFilter(options.filePattern, [
      options.filePatternRoot ?? process.cwd(),
      ...this.indexedRoots,
    ]);
  }

  // ---------------------------------------------------------------------------
  // Context formatting
  // ---------------------------------------------------------------------------

  formatContext(results: SearchResult[], budget?: ContextBudget): string {
    return this.formatContextWithSpans(results, budget).text;
  }

  /**
   * WHAT WAS SHOWN IS WHAT FIT. Callers used to mark every result they handed in
   * as injected — including the spans this method dropped for the budget — so a
   * span nobody ever saw was reported as shown and could never be retrieved
   * again (D48 / audit 05.F5). The included list carries the content as
   * rendered, truncation included.
   */
  formatContextWithSpans(results: SearchResult[], budget?: ContextBudget): FormattedContext {
    if (results.length === 0) return { text: "", included: [], dropped: [] };

    // The memory refresher formats with no budget of its own: the operator's
    // cap, not the built-in 4000, is what it may inject.
    const b: ContextBudget = { ...DEFAULT_BUDGET, maxTokens: this.contextMaxTokens, ...budget };
    const charBudget = b.maxTokens * 4;

    // Build chunks to include, respecting the character budget.
    const toInclude: RAGSearchResult[] = [];
    /** The ORIGINAL results behind toInclude (entries may be truncated copies). */
    const shown = new Set<SearchResult>();
    let usedChars = 0;

    if (b.truncationStrategy === "drop_lowest") {
      // Results arrive sorted by finalScore descending; iterate in order and
      // stop when the budget is exhausted.
      for (const result of results) {
        const chunkChars = result.chunk.content.length;
        if (usedChars + chunkChars > charBudget) break;
        toInclude.push(result);
        shown.add(result);
        usedChars += chunkChars;
      }
      // Guarantee at least one chunk: if nothing fit (the top chunk alone exceeds
      // the budget) we'd otherwise drop ALL context and return "". Include the
      // highest-scored result truncated to the budget instead.
      if (toInclude.length === 0 && charBudget > 0) {
        const top = results[0]!;
        toInclude.push({
          ...top,
          chunk: { ...top.chunk, content: top.chunk.content.slice(0, charBudget) },
        });
        shown.add(top);
      }
    } else {
      // truncate_content: include all chunks but truncate the last one.
      for (const result of results) {
        const remaining = charBudget - usedChars;
        if (remaining <= 0) break;
        if (result.chunk.content.length <= remaining) {
          toInclude.push(result);
          shown.add(result);
          usedChars += result.chunk.content.length;
        } else {
          // Truncate the content of this chunk to fit the remaining budget.
          const truncated: RAGSearchResult = {
            ...result,
            chunk: {
              ...result.chunk,
              content: result.chunk.content.slice(0, remaining),
            },
          };
          toInclude.push(truncated);
          shown.add(result);
          break;
        }
      }
    }

    const sections = toInclude.map((result) => {
      const { chunk, finalScore } = result;
      // Only CodeChunk has line numbers and symbol
      const location = isCodeChunk(chunk) 
        ? `${chunk.filePath}:${chunk.startLine}-${chunk.endLine}`
        : chunk.filePath;
      const symbolLine = isCodeChunk(chunk) && chunk.symbol ? ` · ${chunk.symbol}` : "";
      const header = `### ${chunk.kind}${symbolLine} (${location}) [score: ${finalScore.toFixed(3)}]`;
      return `${header}\n\`\`\`csharp\n${chunk.content}\n\`\`\``;
    });

    return {
      text: sections.join("\n\n"),
      included: toInclude,
      dropped: results.filter((result) => !shown.has(result)),
    };
  }

  // ---------------------------------------------------------------------------
  // Stats
  // ---------------------------------------------------------------------------

  getStats(): IndexingStats {
    return { ...this.stats };
  }

  /**
   * Get HNSW statistics if HNSW is enabled
   */
  getHNSWStats(): import("./hnsw/hnsw-vector-store.js").HNSWStats | null {
    if (!this.hnswStore) return null;
    return this.hnswStore.getHNSWStats();
  }

  /**
   * Check if HNSW is being used
   */
  isUsingHNSW(): boolean {
    return this.useHNSW && !!this.hnswStore;
  }
}

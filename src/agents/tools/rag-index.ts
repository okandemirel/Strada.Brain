import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { extname, resolve } from "node:path";
import { leaseOwnerRootOf, projectRelativeTarget, validatePath } from "../../security/path-guard.js";
import type { ITool, ToolContext, ToolExecutionResult } from "./tool.interface.js";
import type { IRAGPipeline } from "../../rag/rag.interface.js";
import { isRagIndexableFile, RAG_INDEXABLE_EXTENSIONS } from "../../rag/rag.interface.js";

/**
 * Appended to what the tool reports in a workspace lease, so the run knows
 * which tree it indexed (see {@link RAGIndexTool}).
 */
const LEASE_NOTE =
  " (indexed from the project this workspace lease was copied from, not from the lease: " +
  "the code index is shared and holds that project's files, so this lease's own edits " +
  "become searchable only after the lease publishes them and the project is indexed again, at the next start or by a later rag_index)";

/**
 * Tool that allows the LLM to trigger RAG indexing.
 *
 * THE INDEX IS SHARED; A LEASE IS NOT. One pipeline serves every run of the
 * process, and it holds the checkout bootstrap indexed. A run in a workspace
 * lease works in a copy elsewhere that is deleted when the lease ends.
 * Indexing that copy put lease paths into the index (and indexProject drops
 * what its glob did not see, so every checkout path went), and once the lease
 * was released the root run and later delegates were shown files that no
 * longer exist (measured, board task #138). So a lease run indexes the
 * checkout its owner file names, whole or file by file, with that checkout's
 * content under that checkout's paths. code_search shows those paths to the
 * lease relative to its root (chunkPathForRun), as it does for bootstrap's.
 *
 * Run without arguments for a full incremental project index.
 * Pass a file_path to re-index a single file after edits.
 */
export class RAGIndexTool implements ITool {
  readonly name = "rag_index";
  readonly description =
    "Index the project codebase for semantic code search. " +
    "Run without arguments for a full project index, or specify a file path for incremental update. " +
    "Indexing is incremental — only changed files are re-embedded.";

  readonly inputSchema = {
    type: "object",
    properties: {
      file_path: {
        type: "string",
        description:
          "Optional: specific file to re-index (relative path). " +
          "If omitted, indexes the entire project.",
      },
    },
    required: [],
  };

  constructor(private readonly rag: IRAGPipeline) {}

  async execute(
    input: Record<string, unknown>,
    context: ToolContext
  ): Promise<ToolExecutionResult> {
    const filePath = typeof input["file_path"] === "string" ? input["file_path"].trim() : "";

    if (filePath) {
      return this.indexSingleFile(filePath, context);
    }

    return this.indexProject(context);
  }

  private async indexSingleFile(
    filePath: string,
    context: ToolContext
  ): Promise<ToolExecutionResult> {
    const pathCheck = await validatePath(context.projectPath, filePath);
    if (!pathCheck.valid) {
      return { content: `Error: ${pathCheck.error}`, isError: true };
    }

    // In a lease: the checkout's copy of the file, at the same project-relative
    // path, whichever spelling validatePath accepted (relative, the lease's
    // absolute path, or the checkout's own).
    const checkout = leaseOwnerRootOf(context.projectPath);
    let absolutePath = resolve(context.projectPath, filePath);
    let leaseCopy: string | undefined;
    if (checkout !== undefined) {
      const rel = projectRelativeTarget(context.projectPath, filePath);
      if (rel === undefined) {
        return { content: `Error: not a file in the project: ${filePath}`, isError: true };
      }
      absolutePath = resolve(checkout, rel);
      leaseCopy = resolve(context.projectPath, rel);
    }
    const note = checkout === undefined ? "" : LEASE_NOTE;

    // indexFile returns 0 both for "unchanged" and for "no chunker for this
    // extension"; the tool used to report the second as "no changes detected",
    // a false statement of cause. Name the real reason (audited 2026-09-02).
    if (!isRagIndexableFile(absolutePath)) {
      const ext = extname(absolutePath) || "(no extension)";
      return {
        content:
          `Not indexable: ${ext} is not a supported source type for ${filePath} ` +
          `(RAG indexes ${RAG_INDEXABLE_EXTENSIONS.join(", ")} only)`,
      };
    }

    let content: string;
    try {
      content = await readFile(absolutePath, "utf-8");
    } catch {
      if (leaseCopy !== undefined && existsSync(leaseCopy)) {
        return {
          content:
            `Not indexed: ${filePath} is in this workspace lease but not yet in the project it was copied from. ` +
            "The code index is shared and holds that project's files; this lease's own files become searchable only after " +
            "the lease publishes them and the project is indexed again, at the next start or by a later rag_index.",
        };
      }
      return {
        content: `Error: file not found or unreadable: ${filePath}`,
        isError: true,
      };
    }

    try {
      const chunksIndexed = await this.rag.indexFile(absolutePath, content);

      if (chunksIndexed === 0) {
        return {
          content: `Skipped: no changes detected in ${filePath}${note}`,
        };
      }

      return {
        content: `Indexed ${chunksIndexed} chunk(s) from ${filePath}${note}`,
      };
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      return {
        content: `Error: failed to index ${filePath}: ${message}`,
        isError: true,
      };
    }
  }

  private async indexProject(context: ToolContext): Promise<ToolExecutionResult> {
    try {
      const checkout = leaseOwnerRootOf(context.projectPath);
      const stats = await this.rag.indexProject(checkout ?? context.projectPath);

      const changed =
        stats.changedFiles !== undefined ? ` (${stats.changedFiles} changed)` : "";
      const duration = (stats.durationMs / 1000).toFixed(1);

      // totalFiles counts files with an indexable extension that were handed
      // to the chunker. A zero here means the scan found nothing it could
      // index — say so rather than let it read as a clean pass (audited 2026-09-02).
      const emptyNote =
        stats.totalFiles === 0
          ? ` — no ${RAG_INDEXABLE_EXTENSIONS.join("/")} sources found under project path`
          : "";

      return {
        content:
          `Indexed project: ${stats.totalFiles} file(s)${changed}, ` +
          `${stats.totalChunks} chunk(s) in ${duration}s${emptyNote}${checkout === undefined ? "" : LEASE_NOTE}`,
      };
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      return {
        content: `Error: project indexing failed: ${message}`,
        isError: true,
      };
    }
  }
}

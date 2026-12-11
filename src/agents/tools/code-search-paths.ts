import { sep } from "node:path";
import type { IRAGPipeline, SearchOptions, SearchResult } from "../../rag/rag.interface.js";
import { redirectRealCheckoutPath } from "../../security/path-guard.js";

/**
 * How a run rooted at `runRoot` is shown the file a code chunk came from.
 *
 * The index is built from the real checkout, so every chunk carries that
 * checkout's absolute path. A run in a workspace lease works in a copy of it
 * elsewhere: it is shown the path relative to its own root, "/"-separated, as
 * grep_search and glob_search show paths. That is the file the path guard
 * already opens for the absolute path (redirectRealCheckoutPath), so no reader
 * changes; but a relative path also lands in the lease for a tool the guard
 * does not cover. A run in the checkout itself, or a chunk from anywhere
 * else, is shown the path as indexed.
 */
export function chunkPathForRun(runRoot: string, filePath: string): string {
  const rel = redirectRealCheckoutPath(runRoot, filePath);
  return rel === undefined || rel === "." ? filePath : rel.split(sep).join("/");
}

/** The results with each chunk's path as {@link chunkPathForRun} shows it; unchanged results are the same objects. */
export function resultsForRun(results: SearchResult[], runRoot: string): SearchResult[] {
  return results.map((result) => {
    const shown = chunkPathForRun(runRoot, result.chunk.filePath);
    return shown === result.chunk.filePath ? result : { ...result, chunk: { ...result.chunk, filePath: shown } };
  });
}

/**
 * The code index as a run rooted at `runRoot` sees it: search() answers through
 * {@link resultsForRun}, so every formatter and re-retrieval of that run names
 * the files its tools open. Everything else is the pipeline's own.
 */
export function ragPipelineForRun(rag: IRAGPipeline | undefined, runRoot: string): IRAGPipeline | undefined {
  if (!rag) return undefined;
  return new Proxy(rag, {
    get(target, prop) {
      if (prop === "search") {
        return async (query: string, options?: SearchOptions) => resultsForRun(await target.search(query, options), runRoot);
      }
      const value: unknown = Reflect.get(target, prop, target);
      return typeof value === "function" ? (value as (...args: unknown[]) => unknown).bind(target) : value;
    },
  });
}

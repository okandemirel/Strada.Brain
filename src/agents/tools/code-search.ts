import type { ITool, ToolContext, ToolExecutionResult } from "./tool.interface.js";
import type { IRAGPipeline, SearchOptions } from "../../rag/rag.interface.js";
import { isCodeChunk } from "../../rag/rag.interface.js";
import { filePatternProblem } from "../../rag/file-pattern.js";
import { isSafeGlobPattern } from "./search.js";
import { resultsForRun } from "./code-search-paths.js";

const DEFAULT_LIMIT = 8;
const MAX_LIMIT = 15;
const MIN_LIMIT = 1;

/**
 * Tool that exposes semantic (vector) code search to the LLM.
 *
 * Unlike grep, this understands intent and concept — "damage calculation logic"
 * will surface relevant methods even if the words don't appear literally.
 */
export class CodeSearchTool implements ITool {
  readonly name = "code_search";
  readonly description =
    "Search the codebase using natural language. Unlike grep (literal text matching), " +
    "this uses semantic understanding to find relevant code. Examples: " +
    "'damage calculation logic', 'systems that use PhysicsComponent', " +
    "'how modules are registered'. Use grep_search for exact text; " +
    "use code_search for conceptual queries.";

  readonly inputSchema = {
    type: "object",
    properties: {
      query: {
        type: "string",
        description: "Natural language description of what you're looking for",
      },
      kind: {
        type: "string",
        enum: ["class", "struct", "method", "constructor", "file_header"],
        description: "Optional: filter by code structure type",
      },
      file_pattern: {
        type: "string",
        description:
          "Optional: glob over project-relative paths to restrict the search, as in grep_search " +
          "(e.g., '**/Combat/**', 'Assets/Scripts/**/*.{cs,shader}'; case-insensitive on macOS and Windows); " +
          "a directory path also takes the files under it",
      },
      limit: {
        type: "number",
        description: "Maximum results to return (default: 8, max: 15)",
      },
    },
    required: ["query"],
  };

  constructor(private readonly rag: IRAGPipeline) {}

  async execute(
    input: Record<string, unknown>,
    context: ToolContext
  ): Promise<ToolExecutionResult> {
    const query = String(input["query"] ?? "");
    if (!query) {
      return { content: "Error: 'query' is required", isError: true };
    }

    const rawLimit = input["limit"];
    const limit = Math.min(
      Math.max(typeof rawLimit === "number" ? Math.floor(rawLimit) : DEFAULT_LIMIT, MIN_LIMIT),
      MAX_LIMIT
    );

    const kind = input["kind"] as SearchOptions["kinds"] extends (infer K)[] ? K : never | undefined;
    const rawPattern = input["file_pattern"];
    const filePattern = typeof rawPattern === "string" && rawPattern.trim() ? rawPattern.trim() : undefined;
    if (filePattern !== undefined) {
      // Refused as grep_search refuses it: an absolute pattern never matched
      // a project-relative path, so it answered "No results found".
      if (!isSafeGlobPattern(filePattern)) {
        return { content: "Error: file_pattern must not contain '..' or absolute paths", isError: true };
      }
      const problem = filePatternProblem(filePattern);
      if (problem !== undefined) return { content: `Error: ${problem}`, isError: true };
    }

    const options: SearchOptions = {
      topK: limit,
      ...(kind !== undefined && { kinds: [kind as "class" | "struct" | "method" | "constructor" | "file_header"] }),
      ...(filePattern !== undefined && { filePattern, filePatternRoot: context.projectPath }),
    };
    // A scoped answer names its scope: "No results found" alone read as an
    // absence over the whole codebase.
    const scope = filePattern !== undefined ? ` in files matching '${filePattern}'` : "";

    try {
      // A run in a workspace lease is shown its own copy's path, not the checkout's.
      const results = resultsForRun(await this.rag.search(query, options), context.projectPath);

      if (results.length === 0) {
        return {
          content: `No results found for: "${query}"${scope}` +
            (filePattern !== undefined
              ? " (a glob relative to the project root). Files outside that pattern were NOT searched; " +
                "retry without file_pattern to search the whole index."
              : ""),
        };
      }

      const lines: string[] = [`Found ${results.length} result(s) for: "${query}"${scope}\n`];

      for (const result of results) {
        const { chunk, finalScore } = result;
        const score = (finalScore * 100).toFixed(1);
        const kindLabel = chunk.kind.toUpperCase();
        
        // Use type guard to safely access CodeChunk-specific properties
        const symbol = isCodeChunk(chunk) && chunk.symbol ? ` — ${chunk.symbol}` : "";
        const namespace = isCodeChunk(chunk) && chunk.namespace ? ` [${chunk.namespace}]` : "";
        const lineRange = isCodeChunk(chunk) ? `L${chunk.startLine}–${chunk.endLine}` : "";

        lines.push(`### [${kindLabel}] ${chunk.filePath}${lineRange ? ":" + lineRange : ""}${symbol}${namespace} (${score}% match)`);
        lines.push("```");
        lines.push(chunk.content);
        lines.push("```");
        lines.push("");
      }

      return { content: lines.join("\n") };
    } catch {
      return { content: "Error: code search failed", isError: true };
    }
  }
}

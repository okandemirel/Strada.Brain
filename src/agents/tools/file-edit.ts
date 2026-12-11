import { readFile } from "node:fs/promises";
import { validatePath } from "../../security/path-guard.js";
import { manifestWriteRefusal } from "../../security/framework-package-path.js";
import { GIT_INTERNALS_ERROR, isGitInternalsPath } from "./git-internals-guard.js";
import { writeFileInsideRoot } from "./file-write.js";
import { indexRunFileChanges } from "../multi/lease-code-index.js";
import type { ITool, ToolContext, ToolExecutionResult } from "./tool.interface.js";

export class FileEditTool implements ITool {
  readonly name = "file_edit";
  readonly description =
    "Edit a file by replacing a specific string with a new string. " +
    "The old_string must match exactly (including whitespace and indentation). " +
    "Always read the file first to get the exact content to replace.";

  readonly inputSchema = {
    type: "object",
    properties: {
      path: {
        type: "string",
        description: "Relative path from project root",
      },
      old_string: {
        type: "string",
        description: "The exact string to find and replace (must be unique in the file)",
      },
      new_string: {
        type: "string",
        description: "The replacement string",
      },
      replace_all: {
        type: "boolean",
        description: "Replace all occurrences instead of just the first. Default: false",
      },
    },
    required: ["path", "old_string", "new_string"],
  };

  async execute(
    input: Record<string, unknown>,
    context: ToolContext
  ): Promise<ToolExecutionResult> {
    if (context.readOnly) {
      return {
        content: "Error: file editing is disabled in read-only mode",
        isError: true,
      };
    }

    // Input context for error messages (truncated to first 200 chars)
    const inputPreview = summarizeInput(input);

    // Explicit type + presence validation BEFORE String() coercion.
    // String(undefined) silently yields "undefined" which masks missing fields.
    const pathResult = requireNonEmptyString(input, "path", inputPreview);
    if (!pathResult.ok) return pathResult.error;
    const oldResult = requireNonEmptyString(input, "old_string", inputPreview);
    if (!oldResult.ok) return oldResult.error;
    const newResult = requireString(input, "new_string", inputPreview);
    if (!newResult.ok) return newResult.error;

    const relPath = pathResult.value;
    let oldString = oldResult.value;
    let newString = newResult.value;
    const replaceAll = Boolean(input["replace_all"] ?? false);

    if (oldString === newString) {
      return {
        content: `Error: old_string and new_string are identical. Received input: ${inputPreview}`,
        isError: true,
      };
    }

    const pathCheck = await validatePath(context.projectPath, relPath, { write: true });
    if (!pathCheck.valid) {
      return {
        content: `Error: ${pathCheck.error} (path="${relPath}")`,
        isError: true,
      };
    }
    if (await isGitInternalsPath(context.projectPath, pathCheck.fullPath)) {
      return { content: GIT_INTERNALS_ERROR, isError: true };
    }

    const release = await lockPathForEdit(pathCheck.fullPath);
    let edited = false;
    try {
      let content: string;
      try {
        content = await readFile(pathCheck.fullPath, "utf-8");
      } catch (e) {
        if ((e as NodeJS.ErrnoException).code === "ENOENT") {
          // Measured in a live campaign: a run whose earlier writes were lost
          // burned turn after turn editing files it remembered creating.
          // The generic old_string miss hid the real fact — the file is not on
          // disk at all. Say so, and name the tool that creates files.
          return {
            content:
              `Error: file not found: ${relPath} — there is nothing to edit. ` +
              `Create it with file_write first (parent directories are created automatically).`,
            isError: true,
          };
        }
        throw e;
      }

      // file_read shows a CRLF file's \r, but a model writes old_string with
      // bare \n, so every multi-line edit of a Windows-authored script missed
      // (audit orchestrator#1). Match it against the file's own line endings,
      // and give new_string the same ones so the file stays CRLF.
      let matchedCrlf = false;
      if (!content.includes(oldString) && oldString.includes("\n") && content.includes("\r\n")) {
        const asCrlf = oldString.replace(/\r?\n/g, "\r\n");
        if (content.includes(asCrlf)) {
          oldString = asCrlf;
          newString = newString.replace(/\r?\n/g, "\r\n");
          matchedCrlf = true;
        }
      }

      if (!content.includes(oldString)) {
        return {
          content:
            `Error: old_string not found in ${relPath}. Make sure it matches exactly (including whitespace). ` +
            `First 80 chars of old_string: "${oldString.slice(0, 80).replace(/\n/g, "\\n")}"`,
          isError: true,
        };
      }

      if (!replaceAll) {
        const firstIndex = content.indexOf(oldString);
        const secondIndex = content.indexOf(oldString, firstIndex + 1);
        if (secondIndex !== -1) {
          return {
            content:
              `Error: old_string appears multiple times in ${relPath}. ` +
              "Provide more surrounding context to make it unique, or use replace_all: true.",
            isError: true,
          };
        }
      }

      let newContent: string;
      let replacementCount: number;

      if (replaceAll) {
        const parts = content.split(oldString);
        replacementCount = parts.length - 1;
        newContent = parts.join(newString);
      } else {
        // Spliced by index, not String.prototype.replace: a string replacement
        // there expands `$&`, `$'`, `` $` `` and `$$`, so new_string holding
        // any of them (shell, PowerShell, regex, C# text) was written mangled
        // while the result still said "1 replacement made".
        const at = content.indexOf(oldString);
        newContent = content.slice(0, at) + newString + content.slice(at + oldString.length);
        replacementCount = 1;
      }

      const manifestRefusal = await manifestWriteRefusal(context.projectPath, pathCheck.fullPath, newContent, content);
      if (manifestRefusal) {
        return { content: `Error: ${manifestRefusal}`, isError: true };
      }

      // The same contained write file_write uses: a plain writeFile followed
      // whatever was swapped in at the path after validation (review TLS-12).
      await writeFileInsideRoot(context.projectPath, pathCheck.fullPath, newContent);
      edited = true;

      return {
        content:
          `File edited: ${relPath} (${replacementCount} replacement${replacementCount > 1 ? "s" : ""} made` +
          `${matchedCrlf ? "; matched with the file's CRLF line endings, which new_string now uses too" : ""})`,
        metadata: { path: relPath, replacementCount, originalContent: content.slice(0, 500_000) },
      };
    } catch (error) {
      const err = error as NodeJS.ErrnoException;
      if (err.code === "ENOENT") {
        return {
          content: `Error: file not found (path="${relPath}", fullPath="${pathCheck.fullPath}")`,
          isError: true,
        };
      }
      const msg = err instanceof Error ? err.message : String(err);
      return {
        content: `Error: could not edit file (path="${relPath}", code=${err.code ?? "unknown"}): ${msg}`,
        isError: true,
      };
    } finally {
      release();
      // After the lock, so the next edit of this file does not wait on the index.
      if (edited) await indexRunFileChanges(context, [pathCheck.fullPath]);
    }
  }
}

/**
 * One edit of a file at a time. Parallel tool calls (or batch_execute) that
 * edit one file each read it before either wrote, so the later write dropped
 * the earlier edit while both reported success (review TLS-12).
 */
const editLocks = new Map<string, Promise<void>>();

async function lockPathForEdit(fullPath: string): Promise<() => void> {
  const previous = editLocks.get(fullPath) ?? Promise.resolve();
  let release = (): void => undefined;
  const held = new Promise<void>((resolve) => (release = resolve));
  const tail = previous.then(() => held);
  editLocks.set(fullPath, tail);
  await previous;
  return () => {
    release();
    if (editLocks.get(fullPath) === tail) editLocks.delete(fullPath);
  };
}

// ─── Input validation helpers ─────────────────────────────────────────────────

const INPUT_PREVIEW_MAX = 200;

type FieldResult<T> =
  | { ok: true; value: T }
  | { ok: false; error: ToolExecutionResult };

function summarizeInput(input: Record<string, unknown>): string {
  try {
    const s = JSON.stringify(input);
    return s.length > INPUT_PREVIEW_MAX ? `${s.slice(0, INPUT_PREVIEW_MAX)}…(truncated)` : s;
  } catch {
    return "[unserializable input]";
  }
}

/** Require the field to be present AND a string (may be empty). */
function requireString(
  input: Record<string, unknown>,
  field: string,
  preview: string,
): FieldResult<string> {
  const raw = input[field];
  if (raw === undefined || raw === null) {
    return {
      ok: false,
      error: {
        content: `Error: '${field}' is required. Received input: ${preview}`,
        isError: true,
      },
    };
  }
  if (typeof raw !== "string") {
    return {
      ok: false,
      error: {
        content: `Error: '${field}' must be a string, got ${typeof raw}. Received input: ${preview}`,
        isError: true,
      },
    };
  }
  return { ok: true, value: raw };
}

/** Like requireString but also rejects empty strings. */
function requireNonEmptyString(
  input: Record<string, unknown>,
  field: string,
  preview: string,
): FieldResult<string> {
  const result = requireString(input, field, preview);
  if (!result.ok) return result;
  if (result.value.length === 0) {
    return {
      ok: false,
      error: {
        content: `Error: '${field}' is required (must be a non-empty string). Received input: ${preview}`,
        isError: true,
      },
    };
  }
  return result;
}

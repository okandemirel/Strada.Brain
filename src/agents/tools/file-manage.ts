import { unlink, rename, stat, readdir, rm, realpath, mkdir, readFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { validatePath } from "../../security/path-guard.js";
import { isProjectManifest, manifestWriteRefusal } from "../../security/framework-package-path.js";
import { GIT_INTERNALS_ERROR, isGitInternalsPath } from "./git-internals-guard.js";
import { checkSafeToDelete } from "../../intelligence/unity-guid-resolver.js";
import { metaPathFor, shouldGenerateMeta } from "./unity/meta-file-utils.js";
import { indexRunFileChanges } from "../multi/lease-code-index.js";
import type { ITool, ToolContext, ToolExecutionResult } from "./tool.interface.js";

/**
 * The project-relative form of a path validatePath already accepted.
 *
 * validatePath returns the realpath'd full path for an existing file, while the
 * project root may be given un-realpath'd (macOS /var vs /private/var), so both
 * spellings of the root are tried. Falls back to the full path only if neither
 * contains it, which validatePath has already ruled out.
 */
async function toProjectRelative(projectPath: string, fullPath: string): Promise<string> {
  const roots = [resolve(projectPath)];
  try {
    roots.push(await realpath(projectPath));
  } catch {
    /* an unreadable root already failed validatePath */
  }
  for (const root of roots) {
    const rel = relative(root, fullPath);
    // `..` as a whole segment, not as a prefix: `..cache/` is inside the root.
    if (rel && rel !== ".." && !rel.startsWith(`..${sep}`) && !isAbsolute(rel)) return rel;
  }
  return fullPath;
}

// ─── file_delete ──────────────────────────────────────────────────────────────

export class FileDeleteTool implements ITool {
  readonly name = "file_delete";
  readonly description =
    "Delete a file from the Unity project. " +
    "Only single files can be deleted (not directories). " +
    "Deletion is blocked when the asset-reference (GUID) check finds referrers " +
    "or cannot finish; pass force: true to delete without that check. " +
    "Use with caution — this operation cannot be undone.";

  readonly inputSchema = {
    type: "object",
    properties: {
      path: {
        type: "string",
        description: "Relative path from project root to the file to delete.",
      },
      force: {
        type: "boolean",
        description:
          "Delete without running the asset-reference (GUID) check. Use only when the " +
          "check cannot complete (e.g. an unreadable directory) and you accept that " +
          "references to this asset were never verified. The result says the check was skipped.",
      },
    },
    required: ["path"],
  };

  async execute(
    input: Record<string, unknown>,
    context: ToolContext,
  ): Promise<ToolExecutionResult> {
    if (context.readOnly) {
      return { content: "Error: file deletion is disabled in read-only mode", isError: true };
    }

    const relPath = String(input["path"] ?? "").trim();
    if (!relPath) {
      return { content: "Error: 'path' is required", isError: true };
    }

    const pathCheck = await validatePath(context.projectPath, relPath, { write: true });
    if (!pathCheck.valid) {
      return { content: `Error: ${pathCheck.error}`, isError: true };
    }
    if (await isGitInternalsPath(context.projectPath, pathCheck.fullPath)) {
      return { content: GIT_INTERNALS_ERROR, isError: true };
    }
    const manifestRefusal = await manifestWriteRefusal(context.projectPath, pathCheck.fullPath, undefined);
    if (manifestRefusal) {
      return { content: `Error: ${manifestRefusal}`, isError: true };
    }

    // GUID safety check: warn if file is referenced by other assets.
    // Audited 2026-09-02: the check was handed the RAW input. validatePath
    // accepts an in-project absolute path, but checkSafeToDelete joins its
    // argument onto the project root, so an absolute path became
    // <project>/<project>/X.meta, found no GUID, and answered "safe" — a
    // referenced prefab was deleted with a bare "Deleted:" that read exactly
    // like a passed check (a "./" prefix likewise made the file's own .meta
    // count as an external reference). The check now gets the same normalised
    // project-relative path the delete uses, and a check that could not run
    // says so in the result instead of vanishing.
    //
    // Audited 2026-09-02: fail-closed is right, but with no way past it an
    // unreadable directory (EACCES) or the scan's depth cap blocked every
    // Unity-tracked delete forever. `force` is the caller's explicit
    // "proceed without the check" — it is the only thing that skips it, and a
    // skipped check is never reported as a passed one.
    const force = input["force"] === true;
    let checkNote = "";
    if (force) {
      checkNote =
        "\nAsset-reference (GUID) check SKIPPED on request (force: true): " +
        "references to this asset were never scanned, so nothing here says the delete was safe.";
    } else {
      try {
        const checkRel = await toProjectRelative(context.projectPath, pathCheck.fullPath);
        const safetyCheck = await checkSafeToDelete(context.projectPath, checkRel);
        if (!safetyCheck.safe && safetyCheck.warning) {
          return {
            content:
              safetyCheck.warning +
              "\nPass force: true to delete without the asset-reference check.",
            isError: true,
            metadata: { guid: safetyCheck.guid, referenceCount: safetyCheck.references.length },
          };
        }
        if (safetyCheck.guid) {
          // A bare "Deleted:" read as an all-clear for every kind of
          // reference; the check reads only Unity's text asset types
          // (vault-intelligence#2).
          checkNote =
            `\nAsset-reference (GUID) check: no reference found in ${safetyCheck.scannedFileTypes.length} Unity text asset types ` +
            `under ${safetyCheck.scannedRoots.map((r) => `${r}/`).join(", ")}; scripts and binary files were not searched.`;
        }
      } catch (error) {
        // Was: swallowed and proceeded, so a check that never ran read exactly
        // like a check that passed. A delete on an unverified verdict is refused
        // and says why. Audited 2026-09-02.
        const msg = error instanceof Error ? error.message : String(error);
        return {
          content:
            `Error: the asset-reference safety check for ${relPath} could not run (${msg}); ` +
            "not deleting on an unverified verdict. Pass force: true to delete without the check.",
          isError: true,
        };
      }
    }

    try {
      await unlink(pathCheck.fullPath);

      // Also delete the companion .meta file if it exists
      if (shouldGenerateMeta(pathCheck.fullPath, context.projectPath)) {
        try {
          await unlink(metaPathFor(pathCheck.fullPath));
        } catch {
          // .meta may not exist — non-fatal
        }
      }
      await indexRunFileChanges(context, [pathCheck.fullPath]);

      return {
        content: `Deleted: ${relPath}${checkNote}`,
        metadata: { path: relPath, guidCheckSkipped: force },
      };
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code === "ENOENT") {
        return { content: "Error: file not found", isError: true };
      }
      if (code === "EPERM" || code === "EISDIR") {
        return { content: "Error: target is not a file. Use file_delete_directory for directories.", isError: true };
      }
      return { content: "Error: could not delete file", isError: true };
    }
  }
}

// ─── file_rename ──────────────────────────────────────────────────────────────

export class FileRenameTool implements ITool {
  readonly name = "file_rename";
  readonly description =
    "Rename or move a file within the Unity project (not a directory). " +
    "Can move files between directories; missing parent directories are created. " +
    "An existing destination is only replaced with overwrite: true.";

  readonly inputSchema = {
    type: "object",
    properties: {
      old_path: {
        type: "string",
        description: "Current relative path from project root.",
      },
      new_path: {
        type: "string",
        description: "New relative path from project root (the full file path, not a directory).",
      },
      overwrite: {
        type: "boolean",
        description: "Replace new_path if a file already exists there. Default: false.",
      },
    },
    required: ["old_path", "new_path"],
  };

  async execute(
    input: Record<string, unknown>,
    context: ToolContext,
  ): Promise<ToolExecutionResult> {
    if (context.readOnly) {
      return { content: "Error: file renaming is disabled in read-only mode", isError: true };
    }

    const oldPath = String(input["old_path"] ?? "").trim();
    const newPath = String(input["new_path"] ?? "").trim();

    if (!oldPath) return { content: "Error: 'old_path' is required", isError: true };
    if (!newPath) return { content: "Error: 'new_path' is required", isError: true };

    const oldCheck = await validatePath(context.projectPath, oldPath, { write: true });
    if (!oldCheck.valid) {
      return { content: `Error (old_path): ${oldCheck.error}`, isError: true };
    }

    // The rename TARGET may point into a directory that does not exist yet;
    // oldPath above must still resolve to something real.
    const newCheck = await validatePath(context.projectPath, newPath, {
      allowMissingParents: true,
      write: true,
    });
    if (!newCheck.valid) {
      return { content: `Error (new_path): ${newCheck.error}`, isError: true };
    }
    if (
      (await isGitInternalsPath(context.projectPath, oldCheck.fullPath)) ||
      (await isGitInternalsPath(context.projectPath, newCheck.fullPath))
    ) {
      return { content: GIT_INTERNALS_ERROR, isError: true };
    }

    // Review TLS-16: a missing destination directory surfaced as "source file
    // not found", POSIX rename replaced an existing destination silently, and
    // a directory could be moved although the tool (and the delete guard)
    // assume files only. Each case is now named before anything moves.
    // bigint: compared by dev/ino below, and a Windows file id does not fit in a double.
    const source = await stat(oldCheck.fullPath, { bigint: true }).catch(() => undefined);
    if (!source) return { content: `Error: source file not found: ${oldPath}`, isError: true };
    if (source.isDirectory()) {
      return { content: `Error: ${oldPath} is a directory — file_rename moves one file at a time`, isError: true };
    }
    const existing = await stat(newCheck.fullPath, { bigint: true }).catch(() => undefined);
    // Same file (a case-only rename on a case-insensitive disk) is not a clash.
    const sameFile = existing !== undefined && existing.ino === source.ino && existing.dev === source.dev;
    if (existing?.isDirectory()) {
      return { content: `Error: ${newPath} is an existing directory — give the destination file's full path`, isError: true };
    }
    if (existing && !sameFile && input["overwrite"] !== true) {
      return { content: `Error: ${newPath} already exists — pass overwrite: true to replace it`, isError: true };
    }
    // Moving the manifest away drops its Strada lines; moving a file onto it
    // brings its own.
    const manifestRefusal =
      (await manifestWriteRefusal(context.projectPath, oldCheck.fullPath, undefined)) ??
      (isProjectManifest(context.projectPath, newCheck.fullPath)
        ? await manifestWriteRefusal(
            context.projectPath,
            newCheck.fullPath,
            await readFile(oldCheck.fullPath, "utf8").catch(() => undefined),
          )
        : undefined);
    if (manifestRefusal) {
      return { content: `Error: ${manifestRefusal}`, isError: true };
    }

    try {
      const parent = dirname(newCheck.fullPath);
      await mkdir(parent, { recursive: true });
      // Re-derived after mkdir, as file_write does: the parent must still be inside the project.
      const [realParent, realRoot] = await Promise.all([realpath(parent), realpath(context.projectPath)]);
      if (realParent !== realRoot && !realParent.startsWith(realRoot + sep)) {
        return { content: "Error (new_path): destination directory resolves outside the project", isError: true };
      }
      await rename(oldCheck.fullPath, newCheck.fullPath);

      // The companion .meta follows only while the file stays a Unity asset;
      // moved out of Assets it is left for Unity to clean up.
      let metaNote = "";
      if (shouldGenerateMeta(oldCheck.fullPath, context.projectPath)) {
        if (shouldGenerateMeta(newCheck.fullPath, context.projectPath)) {
          try {
            await rename(metaPathFor(oldCheck.fullPath), metaPathFor(newCheck.fullPath));
          } catch {
            // .meta may not exist — non-fatal
          }
        } else {
          metaNote = " (its .meta was left in place: the destination is outside Assets)";
        }
      }
      await indexRunFileChanges(context, [oldCheck.fullPath, newCheck.fullPath]);

      return {
        content: `Renamed: ${oldPath} → ${newPath}${metaNote}`,
        metadata: { oldPath, newPath },
      };
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code === "ENOENT") {
        return { content: "Error: source file not found", isError: true };
      }
      if (code === "ENOTDIR" || code === "EISDIR") {
        return { content: "Error: source is not a file", isError: true };
      }
      return {
        content: `Error: could not rename file — ${(error as Error).message}`,
        isError: true,
      };
    }
  }
}

// ─── file_delete_directory ────────────────────────────────────────────────────

/**
 * Files a commit never publishes and a person never authored. Anchored to the
 * project root, which is where Unity and this system write their output: the
 * same names deeper in the tree (Assets/Scripts/Build, Assets/Audio/Recordings)
 * are a person's folders, and matched at any depth they got the 2000-file cap.
 * Matched against the project-relative path toProjectRelative returns.
 *
 * Every entry is a root this side of the system demonstrably writes: Unity's
 * own (Temp, Logs, obj, Build, Builds), Unity Recorder's default output and
 * where capture-retention.ts prunes frames (Recordings), and this system's own
 * state (.strada). A root nothing writes does not belong here — naming one
 * hands a person's folder of that name the 2000-file cap for nothing.
 */
const SYSTEM_OUTPUT_DIR_RE =
  /^(?:Recordings|Logs|Temp|obj|Build|Builds|\.strada)(?:[\\/]|$)/i;

/** Ordinary directories: a low cap, because this guard exists for a person's files. */
const DELETE_DIR_LIMIT = 50;
/** The system's own output: a capture folder holds more frames than that. */
const SYSTEM_OUTPUT_DELETE_LIMIT = 2000;

export function isSystemOutputDirectory(relPath: string): boolean {
  return SYSTEM_OUTPUT_DIR_RE.test(relPath);
}

export class FileDeleteDirectoryTool implements ITool {
  readonly name = "file_delete_directory";
  readonly description =
    "Delete a directory and all its contents from the Unity project. " +
    "USE WITH EXTREME CAUTION — this recursively deletes all files and subdirectories. " +
    "The directory must contain fewer than 50 files as a safety limit.";

  readonly inputSchema = {
    type: "object",
    properties: {
      path: {
        type: "string",
        description: "Relative path from project root to the directory to delete.",
      },
    },
    required: ["path"],
  };

  async execute(
    input: Record<string, unknown>,
    context: ToolContext,
  ): Promise<ToolExecutionResult> {
    if (context.readOnly) {
      return { content: "Error: directory deletion is disabled in read-only mode", isError: true };
    }

    const relPath = String(input["path"] ?? "").trim();
    if (!relPath) {
      return { content: "Error: 'path' is required", isError: true };
    }

    // Block deleting project root
    if (relPath === "." || relPath === "/" || relPath === "") {
      return { content: "Error: cannot delete the project root", isError: true };
    }

    const pathCheck = await validatePath(context.projectPath, relPath, { write: true });
    if (!pathCheck.valid) {
      return { content: `Error: ${pathCheck.error}`, isError: true };
    }

    // Every decision below is made on the RESOLVED target, never on the raw
    // input: `relPath` can name one directory (a `Temp/` segment, a `..`) while
    // validatePath resolves it to another. toProjectRelative compares against
    // the realpath'd root as well as the raw one (a symlinked or trailing-slash
    // projectPath never equalled the realpath'd fullPath), and it only returns
    // an absolute path when the target is not strictly below the root — i.e.
    // when the target IS the project root.
    const relTarget = await toProjectRelative(context.projectPath, pathCheck.fullPath);
    if (isAbsolute(relTarget)) {
      return { content: "Error: cannot delete the project root", isError: true };
    }
    if (await isGitInternalsPath(context.projectPath, pathCheck.fullPath)) {
      return { content: GIT_INTERNALS_ERROR, isError: true };
    }

    try {
      const dirStat = await stat(pathCheck.fullPath);
      if (!dirStat.isDirectory()) {
        return { content: "Error: target is not a directory. Use file_delete for files.", isError: true };
      }

      // Safety: count files. The cap is higher for a directory that holds the
      // SYSTEM'S OWN output — a PlayMode capture folder routinely holds more
      // than fifty frames, and the flat limit cost sixteen refused calls in a
      // single ten-minute window while a sprint tried to clean up after itself
      // (measured live 2026-09-12 03:50). A directory holding anything else
      // keeps the low cap: mass deletion of a person's files is the danger
      // this guard exists for. The counter stops one past the limit that
      // applies (it used to stop at 51 whatever the limit, so the higher cap
      // let a directory of any size through and reported "51 files removed").
      const limit = isSystemOutputDirectory(relTarget) ? SYSTEM_OUTPUT_DELETE_LIMIT : DELETE_DIR_LIMIT;
      const files: string[] = [];
      const fileCount = await countFiles(pathCheck.fullPath, limit + 1, 0, new Set(), files);
      if (fileCount > limit) {
        return {
          content: `Error: directory contains more than ${limit} files (limit: ${limit}). ` +
            "Delete files individually or increase the safety limit.",
          isError: true,
        };
      }

      await rm(pathCheck.fullPath, { recursive: true });
      await indexRunFileChanges(context, files);
      return {
        content: `Deleted directory: ${relPath} (${fileCount} files removed)`,
        metadata: { path: relPath, fileCount },
      };
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        return { content: "Error: directory not found", isError: true };
      }
      return { content: "Error: could not delete directory", isError: true };
    }
  }
}

/** Count files under `dir`, stopping as soon as the count reaches `stopAt`; each one counted is pushed onto `found`. */
async function countFiles(
  dir: string,
  stopAt: number,
  count = 0,
  visited = new Set<string>(),
  found: string[] = [],
): Promise<number> {
  const resolved = resolve(dir);
  if (visited.has(resolved)) return count; // Symlink cycle guard
  visited.add(resolved);

  const entries = await readdir(dir, { withFileTypes: true });
  let total = count;
  for (const entry of entries) {
    if (total >= stopAt) return total;
    if (entry.isDirectory()) {
      total = await countFiles(join(dir, entry.name), stopAt, total, visited, found);
    } else {
      found.push(join(dir, entry.name));
      total++;
    }
  }
  return total;
}

/**
 * Shared constants for the autonomy layer.
 *
 * Single source of truth for tool classification and input extraction.
 * All lookups are O(1) via ReadonlySet.has().
 * 
 * NOTE: WRITE_OPERATIONS is now defined in common/constants.ts
 * and re-exported here for backward compatibility.
 */

// Re-export from common/constants for backward compatibility
export { WRITE_OPERATIONS } from "../../common/constants.js";

/**
 * Every Strada code generator the agent can be offered: Brain's built-ins and
 * the ones only Strada.MCP provides. One list, because three copies named only
 * the built-in four: a module made through strada_create_service recorded no
 * module root for the conformance rules and read as "reading" to the stall check.
 */
export const STRADA_GENERATOR_TOOLS: ReadonlySet<string> = new Set([
  "strada_create_module", "strada_create_component",
  "strada_create_mediator", "strada_create_system",
  "strada_create_service", "strada_create_controller", "strada_create_model",
  "strada_scaffold_feature",
]);

/** Tools that mutate source files (subset of WRITE_OPERATIONS). */
export const MUTATION_TOOLS: ReadonlySet<string> = new Set([
  "file_write", "file_edit", "file_delete", "file_rename",
  // file_create was missing: work landed exclusively through it produced
  // hasCompilableChanges=false, so the build gate never armed and the run
  // approved with zero build evidence.
  "file_create",
  // Deleting a folder of scripts changes what compiles as surely as editing
  // one; it was missing, so the build gate never armed (audited 2026-09-24).
  "file_delete_directory",
  "shell_exec",
  ...STRADA_GENERATOR_TOOLS,
  // The deterministic writers of 2026-09-07: each changes the project.
  "unity_bind_sprite", "unity_place_prefab",
  "unity_generate_sprite", "unity_generate_mesh", "unity_generate_audio",
  // Writes a scene and the assets its spec names.
  "unity_scene_build",
]);

/**
 * Mutations that are EVIDENCE of progress for the loop arbiter. shell_exec is
 * a mutation for gating purposes (it may write), but `git status` through it
 * is not progress — Codex review, 2026-09-07.
 */
export const PROGRESS_MUTATION_TOOLS: ReadonlySet<string> = new Set([...MUTATION_TOOLS].filter((t) => t !== "shell_exec"));

/** Tools that verify correctness. */
export const VERIFY_TOOLS: ReadonlySet<string> = new Set([
  "dotnet_build", "dotnet_test",
  "csharp_symbol_search",
  "unity_console_read", "unity_console_analyze",
  "unity_verify_change", "unity_compile_status", "unity_compile_wait",
  "unity_fix_compile_loop", "unity_test_run", "unity_test_results",
  "unity_playmode_test", "unity_editmode_test",
  // Runs the game itself, with no Editor open — the strongest verification
  // available here, and the only one that catches a scene that boots into a
  // module that throws.
  "unity_playmode_verify",
  // Plays the game — starts a level, taps, judges the frames. Delivery proof.
  "unity_playthrough",
  // Builds the player headlessly and measures the artifact.
  "unity_build_player",
  // Plays the game inside the built player: the only frame rate that speaks for what a person sees.
  "unity_run_player",
  // Installs the built player on an emulator, simulator or device and watches it.
  "unity_install_player",
]);

const VERIFY_TOOL_NAME_RE =
  /(?:^|[_-])(build|test|check|verify|lint|typecheck|compile|playmode|editmode|smoke)(?:$|[_-])/iu;

/** File extensions that affect .NET compilation. */
export const COMPILABLE_EXT: ReadonlySet<string> = new Set([
  ".cs", ".csproj", ".sln", ".props", ".targets",
]);

/**
 * Extract the file path from a tool's input object.
 * Handles the different key names used by various tools.
 */
export function extractFilePath(input: Record<string, unknown>): string {
  return String(input["path"] ?? input["file"] ?? input["name"] ?? "");
}

/**
 * Every file path a tool's input names: both ends of a rename as well as the
 * usual single path. file_rename takes old_path/new_path, so a renamed
 * script (a MonoBehaviour whose file no longer matches its class) was
 * invisible to the compile gate (audited 2026-09-24).
 */
export function extractFilePaths(input: Record<string, unknown>): string[] {
  const paths = [extractFilePath(input), input["old_path"], input["new_path"]];
  return paths.filter((p): p is string => typeof p === "string" && p !== "");
}

/**
 * The compilable files a Strada generator reports writing.
 *
 * strada_create_module takes a module folder and MCP's generators an output
 * folder as `path`, so the input names no file: read from it, the compile gate
 * never saw what they wrote. The result does name them — metadata.createdFiles
 * (strada_create_module: made, not kept) or metadata.filesAffected (MCP) — and
 * inside a batch, where only each result's text survives, the text does. A
 * refusal's text names files it did not write, so it is not read.
 */
export function generatorWrittenFiles(
  call: { readonly output: string; readonly isError: boolean },
  metadata?: Readonly<Record<string, unknown>>,
): string[] {
  const listed = [metadata?.["createdFiles"], metadata?.["filesAffected"]].filter(Array.isArray);
  const named =
    listed.length > 0
      ? listed.flat().filter((f): f is string => typeof f === "string")
      : call.isError
        ? []
        : call.output.split(/[\s,;'"`()]+/u).map((word) => word.replace(/[.:]+$/u, ""));
  return [...new Set(named.filter((f) => COMPILABLE_EXT.has(f.slice(f.lastIndexOf(".")))))];
}

/**
 * How a bridge tool's answer begins when the Editor has another copy of the
 * project open (core/strada-mcp-lease-bridge.ts writes it). A verdict that
 * starts this way is not about the run's tree.
 */
export const OTHER_TREE_NOTE_PREFIX = "[Answered by the Unity Editor on another copy of the project";

export function isVerificationToolName(toolName: string): boolean {
  return VERIFY_TOOLS.has(toolName) || VERIFY_TOOL_NAME_RE.test(toolName);
}

/**
 * Verification tools that inspect rather than run a check: a symbol search, a
 * console read, an earlier test run's results, the list of tests. For the
 * read-only stall they are reading.
 */
const INSPECTING_VERIFY_TOOLS: ReadonlySet<string> = new Set([
  "csharp_symbol_search", "unity_console_read", "unity_console_analyze", "unity_test_results", "unity_test_list",
]);

/**
 * Verification tools whose success never says the code compiles or the tests
 * pass: the inspections, and the build settings, which the name pattern above
 * matches by its "build" — a settings read cleared the compile debt of every
 * edited file (audit autonomy#2). For the read-only stall the build settings
 * stay a check, not an inspection: the same tool also sets them and its
 * registry metadata says it writes, so stallClassOf's metadata rule made every
 * get "progress", ending the read-only streak of a run that only read. An
 * install runs an EARLIER build, so its success says nothing about the tree.
 */
export const NON_MEASURING_VERIFY_TOOLS: ReadonlySet<string> = new Set([...INSPECTING_VERIFY_TOOLS, "unity_build_settings", "unity_install_player"]);

/** A verification tool that RUNS a check — a compile, tests, the game, a build — rather than reading. */
export function runsVerificationCheck(toolName: string): boolean {
  return isVerificationToolName(toolName) && !NON_MEASURING_VERIFY_TOOLS.has(toolName);
}

export type StallClass = "progress" | "neutral" | "reading";

/**
 * How one tool call counts toward the read-only stall (AUT-21).
 *  - progress: it changes the project. A PROGRESS_MUTATION_TOOLS writer, or a
 *    Unity tool whose registry metadata declares it a writer (an MCP writer
 *    such as unity_import_asset_package that no list here names).
 *  - neutral: it runs a check (compile, tests, the game, a player build). A
 *    run that spends fifteen minutes in playmode verification is not reading,
 *    and a passing check is not a change either.
 *  - reading: everything else, shell_exec included (`grep -r` through it is reading).
 * Metadata is trusted for Unity tools only: memory, vault, version-control and
 * shell tools declare writes too, and none of those changes the game.
 */
export function stallClassOf(toolName: string, metadata?: { readonly readOnly?: boolean }): StallClass {
  if (PROGRESS_MUTATION_TOOLS.has(toolName)) return "progress";
  if (isVerificationToolName(toolName) && !INSPECTING_VERIFY_TOOLS.has(toolName)) return "neutral";
  if (toolName.startsWith("unity_") && metadata?.readOnly === false) return "progress";
  return "reading";
}

/**
 * Names and shapes that mean a tool changes things.
 *
 * Used for tools registered at runtime, which cannot appear in WRITE_OPERATIONS
 * because they did not exist when it was written. Measured: an agent registered
 * `dynamic_write_minified_file`, a shell-backed file writer, and the policy
 * classified it as a non-write operation — so it ran with no confirmation, would
 * have run in read-only mode, and corrupted five .asmdef files while reporting
 * success.
 *
 * Deliberately broad. An unnecessary confirmation costs a prompt; an unguarded
 * write costs a corrupted project, and in read-only mode it breaks a promise the
 * user was given.
 */
const WRITE_VERB_RE =
  /(^|_)(write|create|add|append|edit|update|modify|patch|delete|remove|rename|move|copy|save|generate|install|apply|format|fix|refactor|migrate|commit|push|exec|run|shell|bash)(_|$)/i;

/** Parameter names that only make sense when something is being written. */
const WRITE_PARAM_NAMES = new Set(["content", "contents", "text", "body", "data", "patch", "diff"]);

/**
 * Best-effort classification for a tool the allowlist does not know.
 *
 * Returns true when the name reads like a mutation, or when the parameters pair
 * a target with a payload — the shape of every file writer.
 */
export function looksLikeWriteTool(toolName: string, tool?: { inputSchema?: unknown }): boolean {
  if (WRITE_VERB_RE.test(toolName)) return true;

  const schema = tool?.inputSchema as { properties?: Record<string, unknown> } | undefined;
  const params = Object.keys(schema?.properties ?? {});
  const hasTarget = params.some((p) => /^(path|file|file_path|filePath|filename|target)$/i.test(p));
  const hasPayload = params.some((p) => WRITE_PARAM_NAMES.has(p.toLowerCase()));
  return hasTarget && hasPayload;
}

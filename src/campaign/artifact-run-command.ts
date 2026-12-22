/**
 * The command that RUNS the built artifact, when the artifact is a thing a
 * command can run.
 *
 * Read from the path's own shape, never from the host platform: a macOS bundle
 * is opened, an executable is executed, and a WebGL build is NOT a command at
 * all — it has to be served over HTTP, and offering a shell line for it would
 * be a command that cannot work.
 */
export function artifactRunCommand(artifactPath: string | undefined): { command?: string; note?: string } {
  if (artifactPath === undefined || artifactPath === "") return { note: "the build recorded no artifact path" };
  const lower = artifactPath.toLowerCase();
  if (lower.endsWith(".app")) return { command: `open "${artifactPath}"` };
  if (lower.endsWith("index.html")) {
    return { note: "a WebGL build is not a command — it must be served over HTTP from its own folder" };
  }
  if (lower.endsWith(".apk")) return { command: `adb install "${artifactPath}"` };
  return { command: `"${artifactPath}"` };
}

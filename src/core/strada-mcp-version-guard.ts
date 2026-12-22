import { getLogger } from "../utils/logger.js";

/**
 * Version skew guard: a vendored copy older than what this Brain expects is
 * accepted silently, and missing metadata fields (e.g. timeoutMs) resurrect
 * known regressions like the 30s cap on unity_verify_change. Warn loudly
 * rather than fail: an old copy still beats no tools.
 */
const MIN_EXPECTED_MCP_VERSION = "0.4.0";

export function warnIfStradaMcpOutdated(source: { version?: string | null; path: string | null }): void {
  const parse = (v: string): number[] => v.split(".").map((n) => Number.parseInt(n, 10) || 0);
  const [a, b] = [parse(String(source.version ?? "0.0.0")), parse(MIN_EXPECTED_MCP_VERSION)];
  for (let i = 0; i < 3; i++) {
    if ((a[i] ?? 0) > (b[i] ?? 0)) return;
    if ((a[i] ?? 0) < (b[i] ?? 0)) {
      getLogger().warn("Vendored Strada.MCP is OLDER than this Brain expects — tool metadata/behavior may be stale", {
        vendoredVersion: source.version,
        expectedAtLeast: MIN_EXPECTED_MCP_VERSION,
        sourcePath: source.path,
        fix: "update the Strada.MCP submodule in the project",
      });
      return;
    }
  }
}

/** The fenced block a producer stamps for the run it was asked to answer for. */
export const EVIDENCE_FENCE = "strada-evidence";

/**
 * The producer's receipt, verbatim, out of its own report.
 *
 * Verbatim matters: the receiver hashes the bytes it validates, so anything
 * that re-serialises the record breaks the identity it is there to establish
 * (Codex 2026-09-12 AB).
 */
export function extractReceipt(content: string): string | undefined {
  const match = new RegExp("```" + EVIDENCE_FENCE + "\\s*\\n([\\s\\S]*?)\\n```").exec(content);
  const body = match?.[1]?.trim();
  if (body !== undefined && body !== "") return body;
  // …OR A FIELD, for a producer whose whole report is one JSON document and
  // cannot append a fenced block without breaking every reader of it (Codex
  // 2026-09-13 AI, the compile row). The bytes are the same either way, which
  // is what the receiver hashes.
  try {
    const parsed: unknown = JSON.parse(content);
    if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
      const raw = (parsed as { receipt?: unknown }).receipt;
      if (typeof raw === "string" && raw.trim() !== "") return raw;
    }
  } catch {
    /* not a JSON report: the fence was the only place a receipt could be */
  }
  return undefined;
}

/**
 * The record of a tool call's own arguments, as the run's trace keeps it. A
 * leaf with no imports, so the engine's tool turn and the shell's tracking can
 * share one producer.
 */

/** As long as a declared evidence value may be (required-evidence.ts), so one still compares whole. */
const MAX_VALUE_CHARS = 200;

/**
 * What a trace row carries for a call. A call made with no arguments is
 * recorded as that, not as nothing: it can be seen to have filtered nothing.
 */
export function recordToolArgs(input: unknown): string | undefined {
  const recorded = summarizeToolArgs(input);
  if (recorded !== undefined) return recorded;
  const none = input !== null && typeof input === "object" && !Array.isArray(input)
    && Object.values(input).every((value) => isBlank(value));
  return none ? "{}" : undefined;
}

/**
 * Nothing was asked for: absent, "", or a list or object holding only such
 * values. A model often writes the filter it is not using (`filter: {}`), and a
 * recorded one reads as a filter.
 */
function isBlank(value: unknown, depth = 0): boolean {
  if (value === null || value === undefined || value === "") return true;
  if (typeof value !== "object" || depth > 3) return false;
  return Object.values(value).every((inner) => isBlank(inner, depth + 1));
}

/**
 * A capped, redacted copy of a tool call's arguments for the trace. Long
 * values (prompts, file bodies) are cut; anything that looks like a secret is
 * replaced. The required-evidence gate reads this to tell "ran the tool" from
 * "ran the tool the way the task asked".
 */
export function summarizeToolArgs(input: unknown): string | undefined {
  if (input === null || typeof input !== "object") return undefined;
  try {
    const out: Record<string, string> = {};
    for (const [key, value] of Object.entries(input as Record<string, unknown>)) {
      if (SECRET_NAME_RE.test(key)) {
        out[key] = "<redacted>";
        continue;
      }
      if (isBlank(value)) continue;
      const text = redactSecrets(typeof value === "object" ? stringifySafe(value) : String(value));
      // Cap each FIELD, never the finished JSON: slicing the JSON left it
      // unparseable and a satisfied argument then read as missing (Codex
      // 2026-09-11 D#15).
      out[key] = text.length > MAX_VALUE_CHARS ? `${text.slice(0, MAX_VALUE_CHARS)}…` : text;
      if (Object.keys(out).length >= 12) break;
    }
    return Object.keys(out).length === 0 ? undefined : JSON.stringify(out);
  } catch {
    // Recording an argument must never interrupt a call that already ran
    // (D#16): BigInt, a circular object and a hostile toJSON all threw here.
    return undefined;
  }
}

/** Property names that name a credential. */
const SECRET_NAME_RE = /(?:key|token|secret|password|credential|auth|bearer|cookie|session_id)/i;
/** Credentials embedded in a VALUE rather than named by its key (D#1). */
const SECRET_VALUE_RE =
  /(?:--?(?:token|key|secret|password|apikey)[= ]\S+|\bbearer\s+[\w.\-]{8,}|\bsk-[A-Za-z0-9_\-]{8,}|\bgh[pousr]_[A-Za-z0-9]{8,}|\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{6,})/gi;

function redactSecrets(text: string): string {
  return text.replace(SECRET_VALUE_RE, "<redacted>");
}

/**
 * JSON for the trace, with nested credentials removed by NAME at every depth
 * — the first version looked only at top-level keys, so
 * `{headers:{Authorization:"Bearer …"}}` travelled verbatim (D#1).
 */
function stringifySafe(value: unknown): string {
  const seen = new WeakSet<object>();
  const text = JSON.stringify(value, (key, v) => {
    if (SECRET_NAME_RE.test(key)) return "<redacted>";
    if (typeof v === "bigint") return `${v}n`;
    if (typeof v === "object" && v !== null) {
      if (seen.has(v as object)) return "<circular>";
      seen.add(v as object);
    }
    return v;
  });
  return typeof text === "string" ? text : String(value);
}

import type { ToolExecutionResult } from "./tool.interface.js";

/**
 * An integer tool argument: a number, or a string of digits (models often
 * send "20"). Anything else is refused by name instead of becoming NaN:
 * `count: "abc"` ran `git log -NaN`, and `offset: "x"` read nothing under a
 * NaN header (review TLS-17). Range clamping stays with the caller.
 */
export function integerArg(
  input: Record<string, unknown>,
  name: string,
): { ok: true; value: number | undefined } | { ok: false; error: string } {
  const raw = input[name];
  if (raw === undefined || raw === null) return { ok: true, value: undefined };
  const value = typeof raw === "number" ? raw : typeof raw === "string" && /^\s*-?\d+\s*$/.test(raw) ? Number(raw) : NaN;
  if (!Number.isInteger(value)) {
    return { ok: false, error: `Error: '${name}' must be an integer, got ${JSON.stringify(raw)}` };
  }
  return { ok: true, value };
}

// ─── Input validation helpers ─────────────────────────────────────────────────

const INPUT_PREVIEW_MAX = 200;

type FieldResult<T> =
  | { ok: true; value: T }
  | { ok: false; error: ToolExecutionResult };

export function summarizeInput(input: Record<string, unknown>): string {
  try {
    const s = JSON.stringify(input);
    return s.length > INPUT_PREVIEW_MAX ? `${s.slice(0, INPUT_PREVIEW_MAX)}…(truncated)` : s;
  } catch {
    return "[unserializable input]";
  }
}

/** Require the field to be present AND a string (may be empty). */
export function requireString(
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
export function requireNonEmptyString(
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

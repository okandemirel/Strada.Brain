// The log lines since the last call, from the logger's ring buffer.
import { getLogRingBuffer } from "../../../../src/utils/logger.js";

let last: unknown;
export function logs(): string[] {
  const all = getLogRingBuffer();
  const from = last === undefined ? 0 : all.lastIndexOf(last as any) + 1;
  if (last !== undefined && from === 0) throw new Error("the log ring lost the last line read");
  const fresh = all.slice(from);
  if (all.length > 0) last = all[all.length - 1];
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

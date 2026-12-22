/** "What the previous run already achieved", for a follow-up submission; "" when nothing is known. */
export function formatPriorProgress(touched: readonly string[], resultTail: string): string {
  if (touched.length === 0 && !resultTail) return "";
  const lines: string[] = ["\n\nPREVIOUS ATTEMPT PROGRESS (verify before redoing any of it):"];
  if (touched.length > 0) {
    lines.push(`Files the previous attempt already created/modified:\n${touched.map((f) => `- ${f}`).join("\n")}`);
  }
  if (resultTail) {
    lines.push(`Its final report ended with:\n${resultTail}`);
  }
  return lines.join("\n");
}

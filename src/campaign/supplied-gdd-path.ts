/**
 * Where a supplied design that nobody has confirmed yet is kept: nothing is
 * overwritten for it. A file sent with no words opens the gate, and its text
 * replaced docs/<name>.md before anyone had answered.
 */

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

/** The first of docs/<name>.md, docs/<name>-2.md, … that is free or already holds this text. */
export function unusedDocsPath(projectRoot: string, baseName: string, text: string): string {
  for (let copy = 1; ; copy++) {
    const relPath = copy === 1 ? `docs/${baseName}.md` : `docs/${baseName}-${copy}.md`;
    const absPath = join(projectRoot, relPath);
    if (!existsSync(absPath)) return relPath;
    try {
      if (readFileSync(absPath, "utf8") === text) return relPath;
    } catch {
      // Something unreadable stands there; it is not ours to replace.
    }
  }
}

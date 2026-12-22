/**
 * Spec scope coverage — the system checks the DESIGN DOC against the CODE.
 *
 * Every gate judged code health and none compared code with the design
 * document, so a run could deliver part of what the document lists and call
 * it done. A one-shot planner sees a summary, not every section.
 *
 * This module makes the spec itself the checklist: the document's table of
 * when each element arrives is read row by row, then each element is searched
 * for in the delivered source. What the spec promises and the code lacks is
 * named, verbatim, at delivery time.
 */

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { stripCsComments } from "./csharp-source.js";

export interface ScheduledElement {
  /** When the element arrives, as the schedule table writes it, e.g. "Cave 38". */
  readonly unlock: string;
  /** Element name as the spec spells it, e.g. "Gas Vent". */
  readonly name: string;
}

/** Strip formatting from a spec element name for code search. */
export function elementCodeTokens(name: string): string[] {
  const tokens = new Set<string>();
  // A PARENTHETICAL IS AN ANNOTATION, not part of the name. A name with a
  // note in parentheses produced only its annotated spellings, so code that
  // used the plain name was reported missing (Codex 2026-09-12 Y).
  // The annotated spelling stays a candidate: some code keeps it.
  const spellings = new Set<string>([name]);
  const withoutNotes = name.replace(/\s*\([^)]*\)\s*/g, " ").trim();
  if (withoutNotes !== "" && withoutNotes !== name) spellings.add(withoutNotes);
  for (const spelling of spellings) {
    const words = spelling.replace(/[^\w\s]/g, " ").split(/\s+/).filter(Boolean);
    if (words.length === 0) continue;
    const pascalOf = (ws: readonly string[]): string =>
      ws.map((w) => (w[0] ?? "").toUpperCase() + w.slice(1).toLowerCase()).join("");
    tokens.add(pascalOf(words));
    tokens.add(words.join("").toLowerCase());
    // Common compound splits the code might choose instead ("CrystalSeamCluster" vs "CrystalSeam").
    if (words.length > 1) tokens.add(pascalOf(words.slice(0, 2)));
  }
  return [...tokens];
}

/**
 * Parse a table listing when each feature arrives out of a design document.
 *
 * Recognizes markdown pipe tables whose rows start with an arrival id
 * (e.g. `Ch33` or `Cave 47`) followed by an element name — a common way for a
 * GDD to say when each piece of content first appears.
 */
// The walker lives in csharp-source.ts, shared by every C# rule; re-exported
// here for the callers that import it from this module.
export { stripCsComments };

/** Second-cell text that names a person or a role rather than a game element. */
const NOT_AN_ELEMENT_RE = /\((?:producer|designer|artist|engineer|programmer|lead|qa|pm|owner|manager)\b|\b(?:producer|designer|artist|engineer|programmer|lead|qa|manager)\s*$/i;

/**
 * A header cell that, WHOLE, names a record about the document or the work, or
 * a control list. "Key mechanic" and "New Control" name game content.
 */
const ADMIN_HEADER_RE =
  /^(?:(?:change|release|due|start|end)\s+)?(?:version|revision|date|change(?:log)?|author|reviewer|status|owner|assignee|task|deliverable|deadline|due|estimate|milestone|sprint|priority|risk|cost|price|budget|control|key|button|input|action|binding|gesture|shortcut|goal|focus|note|sürüm|tarih|değişiklik|yazar|görev|teslim|hafta|tuş|kontrol)s?(?:\s+(?:date|notes?|list|log))?$/iu;
/** A first column that makes the table a history or a plan of the work, whatever follows. */
const RECORD_HEADER_RE = /^(?:version|revision|date|change(?:log)?|milestone|sprint|sürüm|tarih)$/iu;
/** A period of the game or of the plan: the second column says which. */
const PERIOD_HEADER_RE = /^(?:week|phase|hafta)$/iu;
/** Beside a period, a column of prose about the work. */
const DESCRIBES_THE_WORK_RE = /^(?:description|summary|details|activity|activities|work|output|açıklama)$/iu;
/** A version ("v0.2") or a plan's period ("Week 1") is not when an element arrives. */
const NOT_AN_ARRIVAL_RE = /^(?:v\s?\d|(?:week|sprint|version|ver|rev|phase|hafta)\b)/i;
/** "1.0" is a version in a change history and a world and level anywhere else. */
const DOTTED_ID_RE = /^\d+\.\d/;
const CHANGE_NOTE_RE =
  /\|\s*(?:added|removed|cut|changed|updated|fixed|revised|renamed|moved|reworked|rewrote|dropped|clarified|initial|first (?:draft|version)|new draft)\b|(?:eklendi|çıkarıldı|kaldırıldı|güncellendi|değiştirildi|düzeltildi)\s*\||\|\s*(?:\d{4}-\d{2}-\d{2}|\d{1,2}[./]\d{1,2}[./]\d{2,4})\s*\|/iu;
const SEPARATOR_ROW_RE = /^\s*\|[\s:|-]*-[\s:|-]*$/;

/**
 * What the header over a pipe table says it is: "schedule" (an arrival or an
 * element column), "other", or "unknown" (no header, or words in neither
 * list), where each row still has to look like an arrival. Any numbered table
 * used to be a schedule, so a revision history demanded "Added the shop" as a
 * code identifier and no round could clear it. A first column that only
 * numbers the rows says nothing either way.
 */
function pipeTableKind(header: string): "schedule" | "other" | "unknown" {
  const cells = header.replace(/^\s*\||\|\s*$/g, "").split("|").map((c) => c.replace(/[*_`]/g, "").trim());
  const [first = "", second = ""] = cells;
  if (UNLOCK_HEADER_RE.test(first) || ELEMENT_HEADER_RE.test(second) || UNLOCK_HEADER_RE.test(second)) return "schedule";
  if (RECORD_HEADER_RE.test(first) || ADMIN_HEADER_RE.test(second)) return "other";
  if (!PERIOD_HEADER_RE.test(first)) return "unknown";
  return DESCRIBES_THE_WORK_RE.test(second) ? "other" : "schedule";
}

/** Do the rows of the table around line `at` read as a history of changes? */
function recordsChanges(lines: readonly string[], at: number): boolean {
  let from = at;
  while (from > 0 && /^\s*\|/.test(lines[from - 1]!)) from--;
  for (let i = from; i < lines.length && /^\s*\|/.test(lines[i]!); i++) {
    if (CHANGE_NOTE_RE.test(lines[i]!)) return true;
  }
  return false;
}

/** Blank lines a converter may leave between two rows of one table. */
const MAX_ROW_SEPARATORS = 3;
/** An arrival id in a schedule's first cell: "47", "Ch33", "37-39", "Cave 47". */
const UNLOCK_CELL_RE = /^(?:[A-Za-z][A-Za-z ]{0,9}\s*)?\d{1,4}(?:[.-]\d{1,4})?$/;
/**
 * A header cell naming WHEN an element arrives, and one naming WHAT arrives.
 * One generic synonym set each, so no particular document's column labels are
 * the only ones read; every alternative is pinned by a fixture in
 * spec-scope.test.ts.
 */
const UNLOCK_HEADER_RE = /^(?:unlock(?:s|ed)?(?:\s+at)?|introduced(?:\s+at)?|levels?|stage|arrives?|from|when)$/i;
const ELEMENT_HEADER_RE = /^(?:elements?|features?|mechanics?|items?|obstacles?|content|name)$/i;

/**
 * A schedule table that lost its pipes.
 *
 * Documents converted out of Google Docs, Notion or PDF arrive as one cell per
 * LINE: a header block ("Stage", "Feature", "Effect") and then rows of
 * that many lines. A pipe-table reader finds no rows in this shape, so the
 * whole schedule reads as zero elements, and zero suppresses the coverage
 * check (Codex 2026-09-12 W#12).
 */
export function extractFlattenedSchedule(
  docText: string,
  /** Set to true when a table parsed here STOPPED before its last row. */
  out?: { partial?: boolean },
): ScheduledElement[] {
  const found = new Map<string, ScheduledElement>();
  const raw = docText.split(/\r?\n/).map((l) => l.replace(/^[\s•\t|-]+|[\s|]+$/g, ""));
  // TAB-SEPARATED ROWS are the other converter shape: a whole row on one
  // line. Split those into cells first, so one reader serves both (Codex
  // 2026-09-12 Y#4).
  const lines: string[] = [];
  for (const line of raw) {
    const cells = line.split("\t").map((c) => c.trim());
    if (cells.length >= 2 && cells.filter((c) => c !== "").length >= 2) lines.push(...cells);
    else lines.push(line);
  }
  for (let at = 0; at < lines.length; at++) {
    if (!UNLOCK_HEADER_RE.test(lines[at] ?? "")) continue;
    // BLANK-SEPARATED CELLS: some converters leave an empty line between
    // every cell. Blanks are dropped only where that is the shape — deleting
    // them everywhere would merge genuinely empty cells (Y#4).
    const spaced = (lines[at + 1] ?? "") === "" && (lines[at + 2] ?? "") !== "";
    // Fold the blank separators FIRST when that is the shape, then work in
    // folded coordinates: the backward walk below stepped straight into a
    // blank, so a reversed column order and blank-separated cells worked
    // separately and failed together (Codex 2026-09-12 AB J2.5).
    // …BY DROPPING THE BLANKS, not by counting lines. Parity — the document's
    // or the header's — breaks the moment one row is separated by an extra
    // blank line, and the reader then discarded every later cell (Codex
    // 2026-09-12 AC J1, 2026-09-13 AF#8). In a table whose cells are
    // blank-separated, a blank line is a separator and never a cell.
    const cells = spaced ? lines.filter((cell) => cell.trim() !== "") : lines;
    const here = spaced ? lines.slice(0, at).filter((cell) => cell.trim() !== "").length : at;
    // THE HEADER BLOCK, which may begin BEFORE the arrival column: a document
    // whose table puts the name column first read nothing at all (Y#4).
    const short = (cell: string): boolean => cell !== "" && cell.length <= 30 && !/[.;:!?]$/.test(cell);
    let first = here;
    while (first > 0 && short(cells[first - 1] ?? "") && !UNLOCK_CELL_RE.test(cells[first - 1] ?? "")) {
      if (here - first >= 7) break;
      first -= 1;
    }
    const window = cells.slice(first);
    // THE WIDTH IS WHAT MAKES THE ROWS LINE UP. Reading the header until the
    // first unlock ID assumed the ID is a row's FIRST cell, which is only one
    // of the shapes: every width from two to eight is tried, and the narrowest
    // that actually parses a row wins (Codex 2026-09-12 Y#4).
    for (let width = 2; width <= 8; width++) {
      const header = window.slice(0, width);
      if (header.length < width || !header.every(short)) break;
      const nameAt = header.findIndex((h) => ELEMENT_HEADER_RE.test(h));
      const unlockAt = header.findIndex((h) => UNLOCK_HEADER_RE.test(h));
      if (nameAt < 0 || unlockAt < 0) continue;
      const rows: ScheduledElement[] = [];
      for (let row = width; row + width <= window.length; row += width) {
        let block = window.slice(row, row + width);
        // BLANK LINES BETWEEN ROWS are separators, not the end of the table:
        // they ended the parse and every later row vanished from coverage
        // while the rows already read certified the schedule as complete
        // (Codex 2026-09-12 AB J2.6). Stepping over exactly ONE left the same
        // hole for a table with two blank lines between rows, which is what a
        // converter emits for a paragraph break (AC J1).
        for (let skipped = 0; block[0] === "" && skipped < MAX_ROW_SEPARATORS && row + width + 1 <= window.length; skipped++) {
          row += 1;
          block = window.slice(row, row + width);
        }
        if (!UNLOCK_CELL_RE.test(block[unlockAt] ?? "")) {
          // STOPPED SHORT, and there is more table below. The rows already
          // read would otherwise certify the schedule as complete.
          if (rows.length > 0 && window.slice(row).some((cell) => UNLOCK_CELL_RE.test(cell))) {
            if (out) out.partial = true;
          }
          break;
        }
        const name = (block[nameAt] ?? "").trim();
        if (name === "" || name.length > 60 || NOT_AN_ELEMENT_RE.test(name)) continue;
        rows.push({ unlock: block[unlockAt]!, name });
      }
      if (rows.length === 0) continue;
      // A TRAILING ROW THE WIDTH DOES NOT COMPLETE is a row this reader did
      // not read: "Stage/Feature/Cave 1/Rotor/Cave 2" loses Cave 2's element silently
      // (Codex 2026-09-13 AF#8).
      const consumed = width + rows.length * width;
      if (out && window.slice(consumed).some((cell) => UNLOCK_CELL_RE.test(cell))) out.partial = true;
      for (const el of rows) {
        const key = el.name.toLowerCase();
        if (!found.has(key)) found.set(key, el);
      }
      break;
    }
  }
  return [...found.values()];
}

/**
 * Does the document LOOK like it holds a schedule table, whether or not this
 * reader could parse its rows?
 *
 * Zero parsed elements suppressed the whole coverage check, so an unreadable
 * schedule was indistinguishable from a document that schedules nothing
 * (Codex 2026-09-12 Y#4). The caller can then say "present but unreadable"
 * instead of "no requirements".
 */
export function scheduleLooksPresent(docText: string): boolean {
  const lines = docText.split(/\r?\n/).map((l) => l.replace(/^[\s•\t|-]+|[\s|]+$/g, ""));
  for (let i = 0; i < lines.length; i++) {
    if (!UNLOCK_HEADER_RE.test(lines[i] ?? "")) continue;
    const near = lines.slice(Math.max(0, i - 7), i + 8);
    if (near.some((l) => ELEMENT_HEADER_RE.test(l))) return true;
  }
  // A header ROW on one line, whatever separates its cells (pipes, tabs).
  for (const line of docText.split(/\r?\n/)) {
    const cells = line.split(/[|\t]/).map((c) => c.trim()).filter((c) => c !== "");
    if (cells.length < 2) continue;
    if (cells.some((c) => UNLOCK_HEADER_RE.test(c)) && cells.some((c) => ELEMENT_HEADER_RE.test(c))) return true;
  }
  return false;
}

export function extractScheduledElements(docText: string, out?: { partial?: boolean }): ScheduledElement[] {
  const found = new Map<string, ScheduledElement>();
  const lines = docText.split("\n");
  let table: ReturnType<typeof pipeTableKind> = "unknown";
  for (let i = 0; i < lines.length; i++) {
    if (!/^\s*\|/.test(lines[i]!)) table = "unknown";
    else if (SEPARATOR_ROW_RE.test(lines[i + 1] ?? "")) table = pipeTableKind(lines[i]!);
    // Any arrival id in the first cell: 47, Ch33, 37-39, "Cave 47",
    // "Depth 58" — one fixed id shape was the only one recognized
    // (Codex 2026-09-11 B#18, C#29).
    const m = /^\s*\|\s*((?:[A-Za-z][A-Za-z ]{0,9}\s*)?\d{1,4}(?:[.-]\d{1,4})?)\s*\|\s*([^|]+?)\s*\|/.exec(lines[i]!);
    if (!m || table === "other") continue;
    if (table === "unknown" && (NOT_AN_ARRIVAL_RE.test(m[1]!) || (DOTTED_ID_RE.test(m[1]!) && recordsChanges(lines, i)))) continue;
    const name = m[2]!.trim();
    // A header row repeated inside the table ("| Act 2 | Item |") names a
    // column, not an element.
    if (!name || UNLOCK_HEADER_RE.test(name) || ELEMENT_HEADER_RE.test(name)) continue;
    // A table of PEOPLE is not a table of game elements: a row whose second
    // cell reads like a person with a role was read as a scheduled element
    // (Codex 2026-09-11 C#29).
    if (NOT_AN_ELEMENT_RE.test(name)) continue;
    const key = name.toLowerCase();
    if (!found.has(key)) found.set(key, { unlock: m[1]!, name });
  }
  // …and the same table with its pipes stripped by a document converter.
  for (const el of extractFlattenedSchedule(docText, out)) {
    const key = el.name.toLowerCase();
    if (!found.has(key)) found.set(key, el);
  }
  return [...found.values()];
}

/** Find the likeliest design-doc file inside the project (largest docs markdown). */
export function findDesignDoc(projectPath: string): string | null {
  const roots = [join(projectPath, "docs"), join(projectPath, "Docsets"), projectPath];
  let best: { path: string; size: number } | null = null;
  for (const root of roots) {
    if (!existsSync(root)) continue;
    try {
      for (const entry of readdirSync(root)) {
        void entry;
      }
    } catch {
      /* unreadable root — skip */
    }
    break;
  }
  // Walk docs/ for markdown files; pick the largest (the GDD dwarfs notes).
  const walk = (dir: string): void => {
    if (!existsSync(dir)) return;
    for (const entry of safeReaddir(dir)) {
      const p = join(dir, entry);
      try {
        const st = statSafe(p);
        if (st === null) continue;
        if (st.isDirectory()) walk(p);
        else if (/\.md$/i.test(entry)) {
          const size = st.size;
          if (!best || size > best.size) best = { path: p, size };
        }
      } catch { /* skip */ }
    }
  };
  walk(join(projectPath, "docs"));
  if (best === null) {
    // Fall back to a single top-level GDD-style markdown beside the project root.
    for (const entry of safeReaddir(projectPath)) {
      if (/gdd|design.*doc/i.test(entry) && /\.md$/i.test(entry)) {
        return join(projectPath, entry);
      }
    }
    return null;
  }
  return best!.path;
}

function safeReaddir(dir: string): string[] {
  try {
    return readdirSync(dir) as string[];
  } catch {
    return [];
  }
}

function statSafe(path: string): { size: number; isDirectory(): boolean } | null {
  try {
    const st = statSync(path);
    return { size: st.size, isDirectory: () => st.isDirectory() };
  } catch {
    return null;
  }
}

export interface SpecCoverageReport {
  readonly scheduled: number;
  readonly missing: ScheduledElement[];
  readonly gddPath: string | null;
  /**
   * Set when the document plainly HOLDS a schedule table and this reader
   * could not parse a single row of it. Zero elements used to suppress the
   * whole coverage check, so an unreadable schedule was indistinguishable
   * from a document that schedules nothing (Codex 2026-09-12 Y#4).
   */
  readonly scheduleUnreadable?: boolean;
  /**
   * Set when a schedule table WAS parsed but the reader stopped before its
   * last row. The rows it did read would otherwise certify the schedule as
   * complete, hiding every element below the break (Codex 2026-09-12 AC J1).
   */
  readonly schedulePartial?: boolean;
  /**
   * Set when the code walk stopped on its budget: an element reported missing
   * may be implemented in a file that was never read.
   */
  readonly corpusPartial?: boolean;
}

/**
 * Which spec-scheduled elements have NO implementation signal in Assets code?
 * An element counts as present when any of its code-token shapes appears in
 * any .cs file (class/enum/identifier/comment) — the bar is deliberately low:
 * this names what the SPEC still owes, and the deeper quality gates judge the
 * rest.
 */
export function assessSpecScope(
  projectPath: string,
  gddPath?: string,
  listFiles?: (assetsRoot: string) => string[],
  readFile?: (path: string) => string,
): SpecCoverageReport {
  const doc = gddPath ?? findDesignDoc(projectPath);
  if (!doc || !existsSync(doc)) return { scheduled: 0, missing: [], gddPath: null };
  let text: string;
  try {
    text = readFile?.(doc) ?? readFileSync(doc, "utf8");
  } catch {
    return { scheduled: 0, missing: [], gddPath: doc };
  }
  return assessSpecScopeOfText(projectPath, text, doc, listFiles, readFile);
}

/**
 * The same check against a document the caller already holds. A design that
 * lives only as text (never saved into the project) has no path to give, and
 * passing none made `assessSpecScope` discover one: the largest markdown under
 * docs/, which is another document (review campaign-artifacts P2).
 */
export function assessSpecScopeOfText(
  projectPath: string,
  text: string,
  /** What the report names as the document: its path, or null for text alone. */
  doc: string | null,
  listFiles?: (assetsRoot: string) => string[],
  readFile?: (path: string) => string,
): SpecCoverageReport {
  const read: { partial?: boolean } = {};
  const elements = extractScheduledElements(text, read);
  if (elements.length === 0) {
    return {
      scheduled: 0,
      missing: [],
      gddPath: doc,
      ...(scheduleLooksPresent(text) ? { scheduleUnreadable: true } : {}),
    };
  }

  const assetsRoot = join(projectPath, "Assets");
  const walked = listFiles ? { files: listFiles(assetsRoot), truncated: false } : walkCs(assetsRoot);
  const files = walked.files.filter((f) => f.endsWith(".cs"));
  const rawCorpus = files
    .map((f) => {
      try {
        // Comments are not an implementation: a TODO naming every element
        // satisfied this gate (Codex 2026-09-11 B#18).
        return stripCsComments(readFile?.(f) ?? readFileSync(f, "utf8"));
      } catch {
        return "";
      }
    })
    .join("\n");
  const corpus = rawCorpus.toLowerCase();

  // A long token anywhere in the code is a signal; a short one ("Moss",
  // "Vent", "Seam") only as a whole identifier word — as a substring it would
  // match "eventually" or "seamless", but ignoring it outright reports every
  // short-named element missing even when it has its own class.
  // A TOKEN TWO ELEMENTS SHARE PROVES NEITHER. "Gate (one-way)" and "Gate
  // (two-way)" both strip to "Gate", so one `class Gate` covered both
  // scheduled variants (Codex 2026-09-12 Z#8). A shared candidate is dropped
  // from both; each variant is then judged by the spelling that is its own.
  const tokensFor = new Map(elements.map((el) => [el.name, elementCodeTokens(el.name)]));
  const timesUsed = new Map<string, number>();
  for (const tokens of tokensFor.values()) {
    for (const tok of new Set(tokens.map((t) => t.toLowerCase()))) {
      timesUsed.set(tok, (timesUsed.get(tok) ?? 0) + 1);
    }
  }
  const asIdentifier = (needle: string, text: string): boolean =>
    new RegExp(`(?<![A-Za-z0-9_])${needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?![A-Za-z0-9_])`).test(text);
  const present = (tok: string, wholeOnly: boolean): boolean => {
    const needle = tok.toLowerCase();
    // One or two letters ("Ox") are searched as the spec's own capitalised
    // spelling, whole: returning false here made such an element permanently
    // missing, and case-blind they would match every `ox` offset variable.
    if (needle.length < 3) return tok !== needle && asIdentifier(tok, rawCorpus);
    if (needle.length >= 5 && !wholeOnly) return corpus.includes(needle);
    return asIdentifier(needle, corpus);
  };
  const missing = elements.filter((el) => {
    const tokens = tokensFor.get(el.name) ?? [];
    const own = tokens.filter((tok) => (timesUsed.get(tok.toLowerCase()) ?? 0) === 1);
    if (own.length > 0) return !own.some((tok) => present(tok, false));
    // Every spelling is shared ("Gate" beside "Gate (two-way)"), and with no
    // own token nothing could ever satisfy it (audited 2026-09-24). The shared
    // spelling counts only as a whole identifier, so `class GateTwoWay` still
    // proves nothing about the base "Gate".
    return !tokens.some((tok) => present(tok, true));
  });
  return {
    scheduled: elements.length,
    missing,
    gddPath: doc,
    ...(read.partial === true ? { schedulePartial: true } : {}),
    ...(walked.truncated ? { corpusPartial: true } : {}),
  };
}

/** How many .cs files, and directory entries, the spec-scope walk reads before it stops. */
export const SPEC_SCOPE_CS_BUDGET = 20_000;
export const SPEC_SCOPE_VISIT_CAP = 120_000;

/**
 * Every .cs under `root`, bounded. The walk had no budget at all, so a
 * symlink loop or a vendored tree made one synchronous call walk without end
 * (audited 2026-09-25). `truncated` says the corpus is partial.
 */
function walkCs(root: string): { files: string[]; truncated: boolean } {
  const out: string[] = [];
  const stack = [root];
  let visited = 0;
  while (stack.length > 0 && out.length < SPEC_SCOPE_CS_BUDGET && visited < SPEC_SCOPE_VISIT_CAP) {
    const dir = stack.pop()!;
    for (const entry of safeReaddir(dir)) {
      visited++;
      const p = join(dir, entry);
      const st = statSafe(p);
      if (st === null) continue;
      if (st.isDirectory()) stack.push(p);
      else if (/\.cs$/i.test(entry)) out.push(p);
    }
  }
  return { files: out, truncated: stack.length > 0 };
}

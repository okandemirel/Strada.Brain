/**
 * Evidence a task demanded by name, checked against what actually ran.
 *
 * Measured 2026-09-10 18:17: a mission whose prompt said "run unity_playthrough
 * … a verdict that is not ok is not done" completed in three minutes with a
 * final answer after a unity_verify_change, and the cross-provider verifier
 * approved it — the play-through never ran in that node. The worker's words
 * were the only evidence. A tool the task names with "run" is a mechanical
 * requirement: a successful call of it must be in the node's own trace, or
 * the node is not done, whatever the report says. Nothing here knows a game's
 * names — it reads the task's own sentence.
 */

// The producer's per-run cap: "all" resolves to sessions 1..min(catalogue,
// cap), so coverage of "all" is judged against it (round 5 #7).
import { MAX_SESSIONS_PER_RUN } from "../campaign/producer-evidence.js";
import { negationBefore } from "../campaign/negation-scope.js";

/** Tools the task's text tells the worker to run: "run unity_playthrough", "Run the unity_build_player". */
/**
 * Words that make an instruction CONDITIONAL: the tool runs only in a case
 * that may not arise.
 *
 * Measured live 2026-09-11: a mission told the worker to call a generator and
 * repeat batches until a measured count fell below a threshold; the threshold
 * already held, so the run correctly generated nothing — and this gate failed
 * the node every round for hours. A gate that demands an action the work does
 * not need is the unsatisfiable gate this whole review week has been about.
 *
 * "until it passes" is NOT in here: that governs how often, not whether.
 */
const CONDITIONAL_RE =
  /\b(?:if|unless|as needed|if needed|where necessary|only\s+(?:if|when)|in case)\b/i;

/**
 * A procedure that REPEATS UNTIL A MEASURED THRESHOLD: "repeat batches until
 * the measured count is below 3". When the threshold already holds, the
 * work inside the loop correctly does not run, so the tools named inside it
 * cannot each be demanded — but the node must still have MEASURED something,
 * which is what the rule below keeps.
 */
const THRESHOLD_LOOP_RE =
  /\b(?:repeat|loop|continue|keep going|again)\b[^.\n]{0,80}?\buntil\b[^.\n]{0,80}?\b(?:below|under|fewer|less than|at most|reaches|drops|<=?|zero|none)\b/i;

/**
 * Where one instruction ends and the next begins.
 *
 * The full stop and the newline are not the only boundaries people write:
 * "Run unity_playthrough; if it fails, run unity_playthrough again." is two
 * instructions, and judging the whole line as one made the conditional clause
 * govern the unconditional one — the prompt then required nothing at all
 * (Codex 2026-09-12 P#4).
 */
const CLAUSE_BREAK = /[.\n;—–]/;

/** A sub-clause boundary — the comma included, which the instruction one is not. */
const SUB_CLAUSE_BREAK = /[.\n;,—–]/;

/**
 * Does a condition govern the instruction at `at`?
 *
 * A condition reaches FORWARD, and only as far as the clause it introduces.
 * "If it fails, run X" and "If the scene stalls; run X" are conditional; "Run
 * X; if it fails, run X again" is not — the second clause cannot un-demand the
 * first (Codex 2026-09-12 P#4). Neither does it reach past that clause: "If
 * needed, run A; then always run B" demands B, and treating everything after
 * the "if" as conditional made that prompt require nothing at all (Codex
 * 2026-09-12 Q#9).
 *
 * So a condition counts when it is in the instruction's OWN clause ("run X
 * only if needed") or in the clause immediately before it inside the same
 * sentence.
 */
function instructionIsConditional(text: string, at: number): boolean {
  let from = 0;
  for (let i = at; i >= 0; i--) {
    if (SUB_CLAUSE_BREAK.test(text[i]!)) { from = i + 1; break; }
  }
  const ownEnd = text.slice(at).search(SUB_CLAUSE_BREAK);
  if (CONDITIONAL_RE.test(text.slice(from, ownEnd === -1 ? text.length : at + ownEnd))) return true;
  if (from === 0) return false;
  const separator = text[from - 1]!;
  if (separator === "." || separator === "\n") return false; // a sentence of its own
  let previousFrom = 0;
  for (let i = from - 2; i >= 0; i--) {
    if (SUB_CLAUSE_BREAK.test(text[i]!)) { previousFrom = i + 1; break; }
  }
  return CONDITIONAL_RE.test(text.slice(previousFrom, from - 1));
}

/** "Do not forget to run X" demands X. */
const REMINDER_RE = /\b(?:forget|fail|omit|neglect|skip|hesitate)\b/i;
const DOUBLE_DENIAL_RE = /(?:\b(?:not|never|cannot|no)\b|n['’]t\b)[^.\n;,]*\bwithout\b/i;
/**
 * "The scene built using unity_x" reports what was done; "must be built using"
 * and "scenes are created using" still ask.
 */
const REPORTS_DONE_RE =
  /(?<!\b(?:be|is|are|gets)\s(?:\w+ly\s)?)\b(?:built|created|made|generated|produced|assembled|written|saved|placed|added|spawned|imported|configured)\b(?:\s+[\w'-]+){0,2}\s*$/i;
/** "Make sure the menu is not blank using unity_x": what is denied is what gets checked. */
const CHECKS_A_DENIAL_RE =
  /\b(?:make\s+sure|ensure|verify|check|confirm|prove)\b[^.\n;]*?(?:\b(?:not|no|never|nothing|without)\b|n['’]t\b)/i;

/**
 * Is the instruction a prohibition, or no instruction at all? "Do not run
 * unity_x" was demanded as evidence, and the retry then told the worker the
 * task says to run it.
 */
function instructionIsDenied(text: string, call: { at: number; words: string }): boolean {
  if (/\b(?:no|not|never)\b/i.test(call.words)) return true;
  // A denial stops at "until"/"before": "do not report done until you run X".
  const before = text.slice(Math.max(0, call.at - 120), call.at).split(/\b(?:before|until|then|after)\b/i).pop()!;
  const method = /^(?:using|via|through)\b/i.test(call.words);
  if (method && REPORTS_DONE_RE.test(before)) return true;
  // Two denials demand: "never deliver without using unity_x".
  if (REMINDER_RE.test(before) || DOUBLE_DENIAL_RE.test(before)) return false;
  if (method && CHECKS_A_DENIAL_RE.test(before)) return false;
  return negationBefore(before, method ? "method" : "verb").negated;
}

/** The offset at which the clause containing `from` ends. */
function clauseEnd(text: string, from: number): number {
  const stop = text.slice(from).search(CLAUSE_BREAK);
  return stop === -1 ? text.length : from + stop;
}

/**
 * Every "run <tool>" the prompt writes, with where it sits.
 *
 * ONE matcher for both questions. The tool matcher learned to read a
 * code-formatted name (``Run `unity_playthrough` ``) and the argument matcher
 * did not, so a prompt written the ordinary way named a tool with no
 * requirement on how it is called (Codex 2026-09-12 P#4).
 */
function toolCalls(prompt: string): Array<{ tool: string; at: number; after: number; words: string }> {
  const calls: Array<{ tool: string; at: number; after: number; words: string }> = [];
  for (const m of prompt.matchAll(/\b(?:run|execute|invoke|call|use|using|via|through)\b(?:\s+(?!unity_)[a-z'-]+){0,4}\s*[`'"*_]*\s*(unity_[a-z0-9_]+)/gi)) {
    calls.push({ tool: m[1]!.toLowerCase(), at: m.index ?? 0, after: (m.index ?? 0) + m[0].length, words: m[0].slice(0, -m[1]!.length) });
  }
  return calls;
}

/**
 * The marker a SYSTEM-WRITTEN prompt uses to state its evidence outright.
 *
 * Every classifier that reads prose is defeated by prose moving: a
 * code-formatted name, a semicolon, a French imperative
 * ("Exécutez unity_playthrough") — each one silently emptied the requirement
 * set (Codex 2026-09-12 P#4). Where the system writes the prompt it does not
 * have to be re-read as English: it says what it demands.
 *
 *   STRADA-REQUIRED-EVIDENCE: unity_playthrough sessions="all"; unity_build_player
 *
 * Declared requirements are added to whatever the prose demands — never
 * subtracted from it — and are not waived by a threshold loop, because they
 * were not inferred in the first place.
 */
export const REQUIRED_EVIDENCE_PREFIX = "STRADA-REQUIRED-EVIDENCE:";

export interface DeclaredEvidence {
  readonly tools: string[];
  readonly args: RequiredToolArgument[];
  /**
   * One entry per DECLARATION, with its arguments kept together.
   *
   * Flattening them let separate calls satisfy separate arguments of one
   * declaration — `unity_build_player target="Android" scene="Atrium"` was
   * accepted by an Android/Other call beside an iOS/Atrium one, which is the
   * combination-nobody-made defect the prose path already refuses (Codex
   * 2026-09-12 S#13).
   */
  readonly groups: RequiredArgumentGroup[];
}

/** What the prompt's own STRADA-REQUIRED-EVIDENCE lines declare. */
export function declaredEvidence(prompt: string): DeclaredEvidence {
  const tools = new Set<string>();
  const args: RequiredToolArgument[] = [];
  const groups: RequiredArgumentGroup[] = [];
  const seen = new Set<string>();
  for (const line of prompt.split(/\r?\n/)) {
    const at = line.indexOf(REQUIRED_EVIDENCE_PREFIX);
    if (at < 0) continue;
    // SPLIT OUTSIDE QUOTES. A value with a semicolon in it —
    // scene="Assets/Scenes/Atrium;Cellar.unity" — was cut in half and the whole
    // declaration lost its arguments (Codex 2026-09-12 T#12).
    const declarations: string[] = [];
    {
      let current = "";
      let inQuote = false;
      for (const ch of line.slice(at + REQUIRED_EVIDENCE_PREFIX.length)) {
        if (ch === '"') { inQuote = !inQuote; current += ch; continue; }
        if (ch === ";" && !inQuote) { declarations.push(current); current = ""; continue; }
        current += ch;
      }
      declarations.push(current);
    }
    for (const entry of declarations) {
      const text = entry.trim();
      if (text === "") continue;
      const name = /^(unity_[a-z0-9_]+)/i.exec(text);
      if (!name) continue;
      const tool = name[1]!.toLowerCase();
      tools.add(tool);
      const declared: Array<{ key: string; value: string }> = [];
      // Values up to 200 characters: a path or a scene name easily passes
      // sixty, and the pattern simply dropped the argument (T#12).
      for (const a of text.slice(name[0].length).matchAll(/([a-z_]+)\s*[:=]\s*"([^"]{1,200})"/gi)) {
        const key = a[1]!.toLowerCase();
        const value = a[2]!.trim();
        if (value === "") continue;
        declared.push({ key, value });
        const id = `${tool}:${key}:${value.toLowerCase()}`;
        if (seen.has(id)) continue;
        seen.add(id);
        args.push({ tool, key, value });
      }
      // ONE DECLARATION, ONE CALL — the same rule the prose path follows.
      if (declared.length > 0) groups.push({ tool, args: declared });
    }
  }
  return { tools: [...tools], args, groups };
}

export function requiredToolsInPrompt(prompt: string): string[] {
  const out = new Set<string>();
  // "run X", "execute X", "invoke X", "call X", "use X", "using X", "via X",
  // "through X" — with up to a few words between ("run the full suite using
  // unity_test_run"). "run X" alone let "execute unity_x" through (Codex
  // 2026-09-11 B#13).
  // The name may be CODE-FORMATTED or quoted: ``Run `unity_playthrough` `` is
  // the ordinary way to write an instruction, and the gate saw no requirement
  // at all (Codex 2026-09-11 M#2).
  for (const tool of declaredEvidence(prompt).tools) out.add(tool);
  for (const call of toolCalls(prompt)) {
    // A tool named in a CONDITIONAL instruction is required only when that
    // condition holds, and nothing here can judge that — so it is not demanded
    // on the strength of that mention. An UNCONDITIONAL mention elsewhere
    // still demands it: only unconditional mentions ever reach `out` (M#2).
    if (instructionIsConditional(prompt, call.at) || instructionIsDenied(prompt, call)) continue;
    out.add(call.tool);
  }
  return [...out];
}

export interface EvidenceShortfall {
  readonly tool: string;
  readonly attempts: number;
  /** Set when the tool RAN but not the way the task named it. */
  readonly argument?: { readonly key: string; readonly value: string };
  /**
   * The whole instruction, when it named more than one argument: each may have
   * been used somewhere, and the point is that no single call used them
   * together (Codex 2026-09-12 Q#10).
   */
  readonly combination?: ReadonlyArray<{ readonly key: string; readonly value: string }>;
}

export interface RequiredToolArgument {
  readonly tool: string;
  readonly key: string;
  readonly value: string;
}

/**
 * Arguments the task names beside a tool: `run unity_playthrough with
 * sessions "all"`. Only quoted scalars, only within the same sentence as the
 * tool, so an ordinary mention cannot manufacture a requirement.
 */
/**
 * One instruction's arguments, kept together.
 *
 * `run X with target "Android" and scene "Atrium"` is ONE demand: a call that
 * used the target of one instruction and the scene of another satisfies
 * neither, and flattening every named value into independent sets accepted
 * exactly that combination (Codex 2026-09-12 Q#10).
 */
export interface RequiredArgumentGroup {
  readonly tool: string;
  readonly args: ReadonlyArray<{ readonly key: string; readonly value: string }>;
}

/** The argument demands the prompt makes, one entry per instruction. */
export function requiredArgumentGroups(prompt: string): RequiredArgumentGroup[] {
  const groups: RequiredArgumentGroup[] = [...declaredEvidence(prompt).groups];
  // The tool, then only what follows it up to the next tool name: "…with
  // target \"android\"" after unity_build_player is not unity_playthrough's
  // argument (Codex 2026-09-11 D#14).
  const calls = toolCalls(prompt);
  for (let c = 0; c < calls.length; c++) {
    const m = calls[c]!;
    // A CONDITIONAL instruction demands nothing, and its arguments demand
    // nothing either: "If porting to iOS, run unity_build_player with target
    // \"iOS\"" made an Android-only run unsatisfiable (Codex 2026-09-12 Q#9).
    if (instructionIsConditional(prompt, m.at) || instructionIsDenied(prompt, m)) continue;
    const tool = m.tool;
    const from = m.after;
    const to = Math.min(calls[c + 1]?.at ?? prompt.length, from + 160, clauseEnd(prompt, from));
    const window = prompt.slice(from, to);
    const args: Array<{ key: string; value: string }> = [];
    const seen = new Set<string>();
    // KNOWN argument names only: an arbitrary word before a quote turned
    // `report "all good"` into a requirement (D#14).
    for (const a of window.matchAll(/\b(sessions|filter|categories|target|scene|mode|platform|capture|provider)\b\s*[:=]?\s*"([^"]{1,40})"/gi)) {
      const key = a[1]!.toLowerCase();
      const value = a[2]!.trim();
      if (value === "" || /^[:{}\[\],]+$/.test(value)) continue; // JSON punctuation, not a value
      if (negationBefore(window.slice(0, a.index)).negated) continue; // "…but never with target \"iOS\""
      if (seen.has(`${key}:${value.toLowerCase()}`)) continue;
      seen.add(`${key}:${value.toLowerCase()}`);
      args.push({ key, value });
    }
    // A bare flag the campaign's own directives use: "run the FULL suite
    // UNFILTERED using unity_test_run" (D#11). The window looks backwards too,
    // because the flag usually precedes the tool.
    const flagWindow = prompt.slice(Math.max(0, m.at - 120), to);
    if (/\bunfiltered\b/i.test(flagWindow) && !seen.has("unfiltered:true")) {
      args.push({ key: "unfiltered", value: "true" });
    }
    if (args.length > 0) groups.push({ tool, args });
  }
  return groups;
}

/** Every named argument, flattened and deduplicated — for reporting. */
export function requiredToolArguments(prompt: string): RequiredToolArgument[] {
  const out: RequiredToolArgument[] = [];
  const seen = new Set<string>();
  for (const group of requiredArgumentGroups(prompt)) {
    for (const a of group.args) {
      const id = `${group.tool}:${a.key}:${a.value.toLowerCase()}`;
      if (seen.has(id)) continue;
      seen.add(id);
      out.push({ tool: group.tool, key: a.key, value: a.value });
    }
  }
  return out;
}


/**
 * The tools named inside a threshold loop's own sentences.
 *
 * The exemption exists because a loop whose threshold already holds correctly
 * does not run its body; it has nothing to say about a tool the prompt demands
 * elsewhere (Codex 2026-09-11 M#2).
 */
export function thresholdLoopTools(prompt: string): Set<string> {
  const tools = new Set<string>();
  if (!THRESHOLD_LOOP_RE.test(prompt)) return tools;
  const loopRe = new RegExp(THRESHOLD_LOOP_RE.source, "gi");
  const namesIn = (text: string): string[] =>
    [...text.matchAll(/(unity_[a-z0-9_]+)/gi)].map((m) => m[1]!.toLowerCase());
  for (const paragraph of prompt.split(/\n\s*\n/)) {
    if (!THRESHOLD_LOOP_RE.test(paragraph)) continue;
    // Sentences, in order, so the loop's body can be bounded by the ones that
    // actually describe it. The whole paragraph was exempt, which waived an
    // unconditional build written beside the loop (Codex 2026-09-12 P#4, Q#9).
    const sentences = paragraph.split(/(?<=[.\n])/).filter((x) => x.trim() !== "");
    let last = -1;
    for (let i = 0; i < sentences.length; i++) {
      loopRe.lastIndex = 0;
      if (loopRe.test(sentences[i]!)) last = i;
    }
    if (last < 0) continue;
    // The threshold's own sentence is the body: "call unity_generate_sprite
    // and repeat until the count is below 3". When that sentence names no
    // tool at all — "…call A, then call B. Repeat until the count is below
    // 3." — the body is the sentence before it, and no further (M#2).
    const found = namesIn(sentences[last]!);
    if (found.length > 0) {
      for (const tool of found) tools.add(tool);
      continue;
    }
    for (let i = last - 1; i >= 0; i--) {
      const earlier = namesIn(sentences[i]!);
      if (earlier.length === 0) continue;
      for (const tool of earlier) tools.add(tool);
      break;
    }
  }
  return tools;
}


/** Required tools without a successful call in the trace, with how many times each was tried. */
export function missingRequiredEvidence(
  prompt: string,
  trace: ReadonlyArray<{ readonly toolName: string; readonly success: boolean; readonly args?: string }>,
): EvidenceShortfall[] {
  const required = requiredToolsInPrompt(prompt);
  const shortfalls: EvidenceShortfall[] = [];
  // A THRESHOLD LOOP's tools are demanded as a SET, not one by one: when the
  // threshold already holds the loop body correctly does not run, and
  // demanding each named tool failed the node for work the situation did not
  // call for — measured live 2026-09-11, a mission whose target was already
  // met failed this gate every round for hours. One successful call of a
  // named tool is the evidence that the node did the measuring; a node that
  // ran none of them is still rejected.
  // …and the exemption covers the tools the LOOP names, not every tool in the
  // prompt: a sprite threshold loop followed by an unconditional Android build
  // waived the build nobody had run (Codex 2026-09-11 M#2).
  const loopTools = thresholdLoopTools(prompt);
  // A DECLARED requirement was not inferred from prose, so no prose loop
  // waives it.
  for (const declared of declaredEvidence(prompt).tools) loopTools.delete(declared);
  const ranSomething = [...loopTools].some((tool) => trace.some((t) => t.toolName === tool && t.success));
  for (const tool of required) {
    const calls = trace.filter((t) => t.toolName === tool);
    if (!calls.some((t) => t.success)) {
      if (loopTools.has(tool) && ranSomething) continue;
      shortfalls.push({ tool, attempts: calls.length });
      continue;
    }
    // The tool RAN — now: the way the task named it? ONE call must satisfy
    // EVERY argument the task named for this tool; separate calls used to
    // manufacture a combination neither of them made (Codex 2026-09-11 D#10).
    // A trace row that recorded no arguments cannot contradict the task.
    const groups = requiredArgumentGroups(prompt).filter((g) => g.tool === tool);
    if (groups.length === 0) continue;
    const withArgs = calls.filter((t) => t.success && typeof t.args === "string");
    if (withArgs.length === 0) {
      // A CALL WITH NO RECORDED ARGUMENTS CANNOT SHOW the task's own argument.
      // Accepting it let `sessions: "all"` pass on a run that never said so
      // (Codex 2026-09-11 M#2).
      const first = groups[0]!.args[0]!;
      shortfalls.push({ tool, attempts: calls.length, argument: { key: first.key, value: first.value } });
      continue;
    }
    // ONE INSTRUCTION, ONE CALL. Every argument an instruction names must be
    // satisfied TOGETHER by a single successful call — that is the
    // combination-nobody-made rule (Codex 2026-09-11 D#10, 2026-09-12 Q#10) —
    // while two instructions are two calls, so "target Android" and "target
    // iOS" no longer demand one call that was both at once (P#3).
    const unmet = groups.find(
      (g) => !withArgs.some((t) => g.args.every((a) => argSatisfies(t.args!, a.key, a.value))),
    );
    if (unmet === undefined) continue;
    const firstUnmet = unmet.args.find((a) => !withArgs.some((t) => argSatisfies(t.args!, a.key, a.value))) ?? unmet.args[0]!;
    shortfalls.push({
      tool,
      attempts: calls.length,
      argument: { key: firstUnmet.key, value: firstUnmet.value },
      ...(unmet.args.length > 1 ? { combination: unmet.args.map((a) => ({ key: a.key, value: a.value })) } : {}),
    });
  }
  return shortfalls;
}

/**
 * THE ARGUMENTS THE PRODUCER RAN WITH narrow a test run, whatever a flag
 * beside them declares.
 *
 * `{mode:"play", filter:{testNames:["Smoke"]}, unfiltered:true}` satisfied a
 * demand for an unfiltered suite while the producer's schema executed the
 * filter — one test ran and the node's evidence said the whole suite had
 * (Codex 2026-09-12 U#F6). Every filter key the producers accept counts, and
 * an empty one narrows nothing.
 */
const FILTER_KEYS = ["filter", "categories", "testfilter", "testnames", "categorynames", "assemblynames", "groupnames"];

export function carriesTestFilter(parsed: Record<string, unknown>): boolean {
  for (const [k, v] of Object.entries(parsed)) {
    if (!FILTER_KEYS.includes(k.toLowerCase())) continue;
    if (v === undefined || v === null) continue;
    if (typeof v === "string" && v.trim() === "") continue;
    // A filter whose value IS the whole suite narrows nothing: some producers
    // take `filter: "all"` for exactly that.
    if (typeof v === "string" && /^(?:all|any|\*|everything|full|whole(?:\s+suite)?)$/i.test(v.trim())) continue;
    if (Array.isArray(v) && v.length === 0) continue;
    if (typeof v === "object" && !Array.isArray(v) && Object.keys(v as object).length === 0) continue;
    if (typeof v === "object" && !Array.isArray(v) && !carriesTestFilter(v as Record<string, unknown>)) continue;
    return true;
  }
  return false;
}

/**
 * The largest span a session range may cover before it is refused as
 * unparsable — a guard against materialising "1-999999999", nothing more.
 */
const MAX_SESSION_SPAN = 10_000;

/** A positive session index the loop below can actually step past. */
function isSessionIndex(n: number): boolean {
  return Number.isSafeInteger(n) && n > 0;
}

/**
 * A session spec — "1-3", "13", "2,4,5" — as the set of indices it names.
 * Undefined when any token is not a positive SAFE integer or an ascending
 * range of them: "9007199254740992-9007199254740992" passed the span check
 * while `i++` never advanced at 2^53 — an infinite loop (Codex 2026-09-17
 * round 5 #6).
 */
function parseSessionSet(spec: string): Set<number> | undefined {
  const ordered = parseSessionListRaw(spec);
  return ordered === undefined ? undefined : new Set(ordered);
}

/** The sessions a spec names, IN THE ORDER the producer would play them, repeats kept (they take a slot). */
function parseSessionListRaw(spec: string): number[] | undefined {
  const out: number[] = [];
  const push = (n: number): void => {
    out.push(n);
  };
  for (const raw of spec.split(",")) {
    const token = raw.trim();
    const range = /^(\d+)\s*-\s*(\d+)$/.exec(token);
    if (range) {
      const a = Number(range[1]);
      const b = Number(range[2]);
      if (!isSessionIndex(a) || !isSessionIndex(b) || b < a || b - a > MAX_SESSION_SPAN) return undefined;
      for (let i = a; i <= b; i++) push(i);
      continue;
    }
    if (!/^\d+$/.test(token)) return undefined;
    const n = Number(token);
    if (!isSessionIndex(n)) return undefined;
    push(n);
  }
  return out.length > 0 ? out : undefined;
}

/**
 * Does the `sessions` a call actually ran COVER the `sessions` the task
 * declared? Coverage, not spelling (plan 1.6, AK#3 residue).
 *
 * The coordinator computes the declared value from a batch plan — the
 * catalogue, what fits one run, what was already played — so it may be "all",
 * "1-3", "13" or "2,4,5", and the producer resolves "all" against the game's
 * real catalogue. Two calls can therefore be the same coverage under different
 * spellings, and a prompt persisted before the plan existed (declared "all")
 * must still be satisfiable by the worker that made the call the coordinator
 * now asks for. Literal comparison failed every such run.
 *
 * - Both sides are trimmed and lower-cased; "all" stays "all"; anything else
 *   is parsed as ranges (`a-b`), comma lists and single numbers. Unparsable
 *   on either side is no match.
 * - "all" is what the PRODUCER plays for "all": sessions 1..min(catalogue,
 *   MAX_SESSIONS_PER_RUN), never more than the cap. So declared "all" is
 *   satisfied by "all", or by an explicit leading contiguous batch 1..N with
 *   N ≥ the cap — the same thing the producer would have played. A shorter
 *   batch ("1-3") or a single "1" is missing work, and a spec that skips
 *   sessions ("2,4") is not "all" (Codex 2026-09-17 round 5 #7: "all" was
 *   satisfied by "1").
 * - A declared explicit set S is satisfied by "all" only when every index in
 *   S is ≤ the cap ("13" was satisfied by "all", which plays at most 12), or
 *   by an explicit superset of S.
 */
export function sessionsSatisfy(declared: string, actual: string): boolean {
  const want = declared.trim().toLowerCase();
  const got = actual.trim().toLowerCase();
  if (want === "all") {
    if (got === "all") return true;
    // THE FIRST cap SESSIONS AS NAMED, repeats included: "13,1-12" plays
    // 13,1..11 and omits 12 (round 7 #9). "all" is met only by exactly
    // 1..cap in order.
    const named = parseSessionListRaw(got);
    if (named === undefined) return false;
    const played = named.slice(0, MAX_SESSIONS_PER_RUN);
    if (played.length < MAX_SESSIONS_PER_RUN) return false;
    return played.every((value, i) => value === i + 1);
  }
  const wanted = parseSessionSet(want);
  if (wanted === undefined) return false;
  if (got === "all") {
    for (const i of wanted) if (i > MAX_SESSIONS_PER_RUN) return false;
    return true;
  }
  // WHAT THE PRODUCER ACTUALLY PLAYS of an explicit spec: the first
  // MAX_SESSIONS_PER_RUN in the order named — "1-13" runs 1..12, so it does
  // not cover 13 (Codex 2026-09-17 round 6 #23).
  const named = parseSessionListRaw(got);
  if (named === undefined) return false;
  // Capped BEFORE de-duplication: "1,1,2,…,12" names twelve slots and stops
  // at 11 (round 7 #9).
  const ran = new Set(named.slice(0, MAX_SESSIONS_PER_RUN));
  for (const i of wanted) if (!ran.has(i)) return false;
  return true;
}

/** Does this recorded argument object carry `key` with `value` (case-insensitive)? */
export function argSatisfies(args: string, key: string, value: string): boolean {
  try {
    const parsed = JSON.parse(args) as Record<string, unknown>;
    const wantsWholeSuite = key.toLowerCase() === "unfiltered";
    // The filter decides before the flag does: a call that narrows the suite
    // has not run it, however it labelled itself (U#F6).
    if (wantsWholeSuite && carriesTestFilter(parsed)) return false;
    for (const [k, v] of Object.entries(parsed)) {
      if (k.toLowerCase() !== key.toLowerCase()) continue;
      const got = String(v).toLowerCase();
      const want = value.toLowerCase();
      // "unfiltered" is satisfied by the flag being true OR by the run
      // carrying no filter at all.
      if (wantsWholeSuite) return got === "true" || got === want;
      // `sessions` is compared as COVERAGE, not spelling (plan 1.6); every
      // other argument stays literal.
      if (key.toLowerCase() === "sessions") return sessionsSatisfy(want, got);
      return got === want;
    }
    // The key is absent. For a flag, absence is not proof either way and the
    // sibling keys decide; for a named value, the call did not use it.
    // A NARROWING filter is already refused above, so this only has to judge
    // a filter argument that does not narrow — "filter: all" beside no flag
    // is still not the claim that the suite ran whole.
    if (wantsWholeSuite) return !("filter" in parsed) && !("categories" in parsed);
    return false;
  } catch {
    return false;
  }
}

/** The sentence a rejected node carries, naming each missing proof. */
export function describeEvidenceShortfall(shortfalls: readonly EvidenceShortfall[]): string {
  return (
    "REQUIRED EVIDENCE MISSING: " +
    shortfalls
      .map((s) => {
        if (s.combination !== undefined) {
          const named = s.combination.map((a) => `${a.key} "${a.value}"`).join(" and ");
          return `the task says run ${s.tool} with ${named} in ONE call; it ran, but no successful call used them together`;
        }
        return s.argument
          ? `the task says run ${s.tool} with ${s.argument.key} "${s.argument.value}"; it ran, but no successful call used that argument`
          : `the task says run ${s.tool}; ${s.attempts === 0 ? "it never ran in this node" : `${s.attempts} run(s), none ok`}`;
      })
      .join("; ") +
    " — the result is not done whatever the report says."
  );
}

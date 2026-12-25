// The independent check of the port: held-out inputs with halves of surrogate pairs in every
// text that comes from outside, the whole of Unicode's compatibility forms, and documents put
// together from bounds in five languages. SB_SEED draws other inputs. The first letter of a
// case's name is the replay test that reads it.
import { DURATION_LABEL_RE, assessNumericClaims, bootClauseAsksBeyondServices, claimsRefusal, describeClaims, documentRequiresAnOutcome, extractActionBudget, extractNumericClaims, extractSessionAllowanceSeconds, finishedSessionIndices, isMandatoryFloor, sessionsSharedContent } from "../../../../src/campaign/gdd-claims.js";
import { asksForMobile, gddPlatform, opensWithPlatformName, refusedTargets } from "../../../../src/campaign/gdd-platform.js";
import { TRIVIAL_HEADING_RE, WORK_DEMAND_RE, entryScreenInDocument, extractHeadings, headingClaimedBy, measureGddScope, normalizeHeading, parseHeadingLine, sectionAsksForWork, uncoveredSections } from "../../../../src/campaign/gdd-scope.js";
import { readBound } from "../../../../src/campaign/comparison-reader.js";
import { extractCoreLoop } from "../../../../src/campaign/how-to-run.js";
import { parseProducerEvidence, receiveEvidence, sessionsRequested } from "../../../../src/campaign/producer-evidence.js";
import { contentFingerprint, contentTokens, decodeRequirement, identifyRequirements, measuredContent, normalizeWording, reconcileRequirements, requirementText, stemWord, subjectFingerprint, wordingFingerprint } from "../../../../src/campaign/requirement-identity.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC1 (independent check)");
const rand = random(Number(process.env.SB_SEED ?? 7207));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const many = <T>(most: number, make: () => T): T[] => Array.from({ length: int(most + 1) }, make);
const present = (o: object) => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));

const halves = ["\ud83d", "\udca1"];
const odd = [...halves, ...halves, "😀", "𝒳", "𐐨", "İ", "ı", "ſ", "\u212a", "ẞ", "Σ", "\ufb01", "①", "٣", "\u00a0", "\u2028", "\ufeff", "\u180e", "\u0085", "\u200b", "\u3000", "\r", "\r\n", "\n", "\t", "\0", "**", "_", "|", "constructor", "__proto__", "\ufffd", "\u0558", "\u{1d6a6}", "e\u0301"];
const nouns = ["fps", "frames per second", "levels", "stages", "rounds", "waves", "seconds", "s", "ms", "minutes", "tutorial levels", "worlds with 3 levels each", "taps per level"];
const before = ["at least", "at most", "under", "over", "no more than", "never below", "must not exceed", "not at least", "exactly", "up to", "about", "en az", "en fazla", "mindestens", "weniger als", "nicht mehr als", "moins de", "≥", "<=", "", ""];
const after = ["or more", "or fewer", "maximum", "ve üzeri", "'dan fazla olmamalı", "altına düşmemeli", "'ı geçmemeli", "nicht überschreiten", "each", "in total", "and up to 4 players", "", "", ""];
const subjects = ["Each level has", "Every round lasts", "The demo includes", "Windows", "Android:", "on iOS", "The game boots in", "level load", "Median round length\n", "Session time | ", "Ship", "Runs on macOS at", "No Linux build.", "The orchard keeps", "A player wins by", ""];
const figures = ["12", "60", "3", "1.5", "2,5", "59.94", "1,250", "1.200", "30-60", "30–60", "20 to 40", "45 ile 60", "0"];
const tidy = () => `${pick(subjects)} ${pick(before)} ${pick(figures)} ${pick(nouns)}${pick(["", " "])}${pick(after)}`;
/** `text` with odd characters put into it or over it. */
const bent = (text: string, most = 3) => {
  let out = text;
  for (let i = int(most + 1); i > 0; i--) {
    const at = int(out.length + 1);
    out = out.slice(0, at) + pick(odd) + out.slice(at + int(2));
  }
  return out;
};
const doc = (most = 5) => bent(many(most, tidy).concat(tidy()).join(pick([". ", "; ", ", ", "\n", " and ", "\n\n"])));

// ---- the design document (a) ---------------------------------------------------------------------
const numbers = [0, -0, 1, 2, 3, 0.05, 1.005, 2.675, 59.949999, 1e21, NaN, Infinity, -1, 12, 13, 30, 1e-7];
const outcomes = ["Won", "Won", "None", " None ", "Refused", "", ...halves];
const run = () => present({
  found: int(8) > 0,
  ok: pick([true, true, false, undefined]),
  outcome: pick([undefined, ...outcomes]),
  session: pick([undefined, 1, ...numbers]),
  sessionCount: pick([undefined, 1, 2, 3, 3, 13]),
  sessions: int(5) === 0 ? undefined : many(4, () => present({
    index: pick([1, 2, 3, ...numbers]), outcome: pick([undefined, ...outcomes]), actions: pick([undefined, 4, 4, 0]),
    seconds: pick([undefined, ...numbers]), reachedOutcome: pick([undefined, true, true, false]),
    identityVerified: pick([undefined, true, true, true, false]), contentFingerprint: pick([undefined, "a", "", ...halves]),
  })),
  perf: int(4) === 0 ? undefined : present({
    medium: pick(["player", "player", "editor-playmode-batch", "phone\ud800", ""]), playSeconds: pick(numbers), playFrames: pick(numbers),
    bootSeconds: pick([undefined, ...numbers]), avgFps: pick([undefined, ...numbers]), worstFrameMs: pick([undefined, ...numbers]),
  }),
});
for (let i = 0; i < 100; i++) {
  const text = doc();
  record.case(`a-claims-${i}`, "claims", [text], () => present({
    extracted: extractNumericClaims(text), budget: extractActionBudget(text), allowance: extractSessionAllowanceSeconds(text), ends: documentRequiresAnOutcome(text),
  }));
  record.case(`a-platform-${i}`, "platform", [text], () => ({ platform: gddPlatform(text), refused: refusedTargets(text), mobile: asksForMobile(text), opens: opensWithPlatformName(text) }));
  const [b, a] = [bent(`${pick(["", "each ", "we do "])}${pick(before)} `, 1), bent(` ${pick(["", "fps "])}${pick(after)}`, 1)];
  record.case(`a-bound-${i}`, "bound", [b, a], () => readBound(b, a) ?? null);
  record.case(`a-boot-${i}`, "bootclause", [text, "player"], () => [bootClauseAsksBeyondServices(text, "player") ?? null, isMandatoryFloor(text)]);

  const page = many(7, () => bent(`${pick(["# ", "## ", "  ### ", "1. ", "2.3 ", "", ""])}${pick(["Credits", "Glossary & References", "Sound", "Écrans", "Orchard Map", tidy()])}`, 2)).join(pick(["\n", "\r\n"]));
  const lines = page.split(/\r?\n/);
  const covered = many(3, () => pick(lines));
  record.case(`a-scope-${i}`, "scope", [page, covered], () => {
    const headings = extractHeadings(page);
    return present({
      scope: measureGddScope(page), entry: entryScreenInDocument(page), uncovered: uncoveredSections(headings, covered),
      claimed: headings.map((h) => headingClaimedBy(h, covered)), asks: lines.map((_line, at) => sectionAsksForWork(lines, at)),
    });
  });
  const line = bent(`${pick(["", "# ", "## 3.2 ", "3.2 ", "  1.2.3. ", "###\t"])}${pick(["Orchard Map", "İntro", "Credits", "𝒳yz Ab", "must have a shop"])}`, 2);
  // The key's own text is a comparison key: a half pair in it is shown as U+FFFD.
  record.case(`a-heading-${i}`, "heading", [line], () => present({
    parsed: parseHeadingLine(line) ?? undefined, normal: normalizeHeading(line).toWellFormed(), trivial: TRIVIAL_HEADING_RE.test(normalizeHeading(line)),
    demand: WORK_DEMAND_RE.test(line), label: DURATION_LABEL_RE.test(line),
  }));

  const kinds = ["fps", "boot_seconds", "level_load_seconds", "session_seconds", "level_count"] as const;
  const claims = [...extractNumericClaims(text).claims.slice(0, 2), { kind: pick(kinds), comparator: pick(["min", "max", "eq"] as const), value: pick([1, 2, 3, 30]), text: bent(tidy()) }];
  const [played, player] = [int(8) ? run() : undefined, int(2) ? run() : undefined];
  const opts = present({
    platform: int(2) ? gddPlatform(text) : undefined, builtTarget: pick([undefined, "Android", "StandaloneOSX", "iOS\udc00", ""]),
    outcomeRequired: pick([undefined, true, false]), sessionsPerRun: pick([undefined, 12, 1]), verifiedSessions: pick([undefined, [1], [1, 2, 3]]),
  });
  record.case(`a-assess-${i}`, "assess", [claims, played ?? null, player ?? null, opts], () => {
    const done = assessNumericClaims(claims, played as never, player as never, opts as never).map((a) => present(a) as unknown as typeof a);
    return present({
      assessments: done, lines: describeClaims(done, i % 7 ? 0 : i % 3, i % 5 ? [] : [23, 137, 4, 3, 2, 1, 9].slice(0, i % 8)), refusal: claimsRefusal(done),
      shared: sessionsSharedContent((played as never as { sessions: undefined } | undefined)?.sessions, [1, 2, 3]),
      finished: finishedSessionIndices(played as never, { outcomeRequired: opts.outcomeRequired as undefined }),
    });
  });
}

// ---- requirements (b) ----------------------------------------------------------------------------
const read = (text: string) => ({
  normal: normalizeWording(text).toWellFormed(), tokens: contentTokens(text).map(String), wording: wordingFingerprint(text),
  content: contentFingerprint(text), subject: subjectFingerprint(text) ?? null, shown: requirementText(text),
});
// Every code point whose compatibility form is another one, and code points nobody has assigned.
for (const [from, to] of [[0x80, 0x3400], [0xa000, 0xac00], [0xe000, 0x1b400], [0x1bc00, 0x20000]] as const) {
  const forms: string[] = [];
  for (let c = from; c < to; c++) {
    const form = String.fromCodePoint(c);
    if (form.normalize("NFKC") !== form || (/\p{Cn}/u.test(form) && c % (c < 0x3400 || (c >= 0x1df00 && c < 0x1e000) ? 1 : 29) === 0)) forms.push(form);
  }
  for (let i = 0; i < forms.length; i += 160) {
    const text = forms.slice(i, i + 160).map((form) => `a${form}B`).join(" ");
    record.case(`b-forms-${from}-${i}`, "text", [text], () => read(text));
  }
}
const asks = ["Shop: absent", "The storm boss must spawn during the final wave", "Saving progress across restarts", "Level count: 13 levels", "Set gravity = -10", "Enable AI", "Support WebGL2", "4.500 coins (round 2 of 4)", "The constructor runs", "~60 fps"];
const ask = () => bent(pick(asks), 2);
const tail = () => `⟦rid:${pick(["a", "req-1", ""])}${many(5, () => `${pick([" ", "  ", "\u00a0"])}${pick(["lin", "gdd", "sup", "carry", "tree", "reopen", "x"])}${pick([":", "::", ""])}${pick(["1", "a@2", "a@-0", "@", "a@0x1f", "a@1_0", "a,b,,c", "", "x@1e400", "q@5@6"])}`).join("")}⟧`;
for (let i = 0; i < 100; i++) {
  const text = ask();
  record.case(`b-text-${i}`, "text", [text], () => read(text));
  const encoded = `${ask()}${pick(["", " "])}${tail()}${pick(["", " ", "\n", "x"])}`;
  record.case(`b-decode-${i}`, "decode", [encoded], () => decodeRequirement(encoded));
  const previous = reconcileRequirements({ texts: many(4, ask) }).identities;
  const input = present({
    previous, texts: many(5, () => (int(3) && previous.length ? bent(pick(previous).text, 1) : ask())), proven: previous.filter(() => int(2)).map((p) => p.id),
    provenAtRevision: pick([undefined, "", "r1"]), gdd: pick([undefined, {}, { sha256: "s", revision: 3 }, { revision: -0 }]),
  }) as { previous: typeof previous; texts: string[]; proven: string[] };
  record.case(`b-reconcile-${i}`, "reconcile", [input], () => identifyRequirements({ ...input, proven: new Set(input.proven) }));
  const word = many(6, () => pick([..."sseeiinngdhcxzyo", "𝒳", "é", "ß"])).join("") + pick(["", "s", "es", "ies", "ing", "ed", "sses"]);
  record.case(`b-stem-${i}`, "stem", [word], () => String(stemWord(word)));
  const fact = pick(["landed: ", "shipped tree: ", ""]) + many(8, () => pick(["Assets/", "Scripts/", "Level Editor/", "Editor/", "😀/", "X.cs", "Committed 3 file(s) as `abc`", " and 3 more", ",", ";", " "])).join("");
  record.case(`b-measured-${i}`, "measured", [fact], () => measuredContent(fact));
}

// ---- receipts (c) --------------------------------------------------------------------------------
const ticket = (requestedSessions: unknown) => ({
  binding: { campaignId: "c", generation: 0, milestoneId: "m", attemptId: "a", runId: "r", kind: "playthrough", medium: "editor", revision: "", dirty: false }, issuedAt: 1, requestedSessions,
});
for (let i = 0; i < 100; i++) {
  let sent = JSON.stringify({
    schemaVersion: 1, runId: "r", kind: "playthrough", medium: "editor", revision: "", execution: { completed: true, exitCode: 0, timedOut: false }, sessionCount: pick([1, 2, -0, 1.5]),
    payload: { b: 1, "2": 1, "1": { a: 3 }, "\ud800": "\udfff", constructor: null, text: bent(tidy()) },
    sessions: [{ requestedIndex: 1, index: 1, identityVerified: true, actions: 1, outcome: pick(outcomes), reachedOutcome: true, seconds: 1 }],
  });
  // Half pairs as themselves, not as escapes.
  if (int(2)) sent = sent.replace(/\\ud[89a-f][0-9a-f]{2}/g, (escape) => JSON.parse(`"${escape}"`) as string);
  for (let k = pick([0, 0, 1, 2]); k > 0; k--) {
    const at = int(sent.length);
    sent = sent.slice(0, at) + pick(["\u00a0", "1", "-0", "1e400", "\"", "{", "null", ",", "\n", "\\u0000", "\0", "\"runId\":4,", "\ufeff", "01", "\ud800"]) + sent.slice(at + int(3));
  }
  record.case(`c-parse-${i}`, "parse", [sent], () => parseProducerEvidence(sent));
  const [asked, transport, opts] = [ticket(pick([[1], "all"])), { completed: true, exitCode: null, timedOut: false }, { revisionNow: "", dirtyNow: false }];
  record.case(`c-receive-${i}`, "receive", [asked, sent, transport, opts], () => receiveEvidence(asked as never, sent, transport, opts));
  const spec = many(7, () => pick(["1", "2", "-", ",", "all", " ", "\ufeff", "1e1", "0x2", "9007199254740992", "1_0", "Infinity", ".5", "+1", "0o7", "1n"])).join("");
  record.case(`c-asked-${i}`, "asked", [spec], () => sessionsRequested(spec));
  const loop = `${pick(["**Core loop:** ", "Core Mechanic\n", "| core gameplay loop |", "# Core loop\n", "Core score: "])}${bent(tidy()).toWellFormed()}${int(5) ? "" : `${"x".repeat(540 + int(60))}😀y`}`;
  record.case(`c-loop-${i}`, "loop", [loop], () => extractCoreLoop(loop) ?? null);
}
for (const [i, shape] of ["[", "{\"a\":"].entries()) {
  const sent = `{"schemaVersion":1,"payload":${shape.repeat(3000)}`;
  record.case(`c-deep-${i}`, "parse", [sent], () => parseProducerEvidence(sent));
}
record.write();

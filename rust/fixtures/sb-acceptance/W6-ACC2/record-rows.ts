// Records the original of campaign/requirement-rows at its public surface (rowsToGaps belongs to the
// coverage queue). Every document is invented. SB_SEED draws held-out inputs.
import {
  type CompleteText, assignOwners, extractRequirementRows, isPlannedMilestone, proposeRowsAddOnly,
  requirementLedgerFrom, rowsFromQuotes,
} from "../../../../src/campaign/requirement-rows.js";
import type { RequirementRow } from "../../../../src/campaign/scope-types.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC2 (rows)");
const seed = Number(process.env.SB_SEED ?? 6202);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const maybe = <T>(value: T, odds = 2): T | undefined => (int(odds) === 0 ? value : undefined);
/** What JSON keeps of a result: an absent property and an undefined one read the same. */
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

// ---- documents ------------------------------------------------------------------------------------
const titles = [
  "Orchard Rules", "Introduction", "Contents", "Glossary", "Summary", "Screens", "UI Screens", "Menus", "Main Menu",
  "Results Screen", "Screen Map", "Screen Flow", "Map", "Inventory", "Reef Map Screen", "Popup Inventory", "Pause Menu (draft)",
  "HUD", "Ekranlar", "Ana Menü", "Sonuç Ekranı", "Ekran Akışı", "Hauptmenü", "Ergebnisbildschirm", "Übersicht der Bildschirme",
  "Pantallas", "Menú principal", "Liste des écrans", "Écran des résultats", "Performance", "Store KPIs", "Risks and Countermeasures",
  "Risk Cards", "Team", "Team Size", "Budget", "Water Budget", "Autumn Milestone", "Studio KPIs", "Visual Mood", "Frost Table",
  "Monetization", "Roadmap", "Marketing Plan", "Bütçe Planı", "Gelir Modeli", "Zeitplan", "Presupuesto", "Calendrier",
  "Revenue Targets", "Targets and Goals", "Spell Scope", "Project Scope", "Release Plan", "Harvest 😀 Rules", "Level Design",
];
const sentences = [
  "The player must press a branch to mark it for pruning.", "A graft must take in 38 seconds.", "A pruning order covers at most 23 branches.",
  "Each round lasts 74–95 s.", "The game must hold 53 fps while the trees sway.", "Week-2 returners must be at least 31% of installs.",
  "The look must feel calm and warm.", "The results screen must show the harvest weight.", "Rules FR-1 through FR-5 are the orchard rules.",
  "When the timer ends, the round is lost and a popup appears.", "Tap a tree -> watch it grow -> pick the fruit.",
  "There must be never more than 5 herons on screen.", "The nest value must never drop below 1.", "A nest must hold not exactly 3 seconds of rain.",
  "Players can drag up to 4 seeds, e.g. apple seeds. They should not drop them.", "The app boots in under 6 seconds on a mid phone.",
  "Level load takes less than 3 s.", "The game ships with 40 levels.", "Sessions last about 4-6 minutes.", "Worlds 2–7 add new weather.",
  "A star needs %85 of the fruit.", "Drop rate is 0.17 per second, plus 4,500 coins.", "The bin holds 1.500 apples and 0,37 kg of bark.",
  "Rewards appear 3+ seconds after a win.", "The frame budget is 16 ms; GPU stays under 8 ms.", "K-1: Oyuncu bir dala basılı tutarak onu işaretler.",
  "Bir aşı 38 saniyede tutmalıdır.", "Bir budama emri en fazla 23 dalı kapsar.", "Oyuncu asla aynı anda iki fidan taşıyamaz ve bu bir kuraldır.",
  "Yuvada 5'ten fazla yumurta olmamalı.", "Her tur 74–95 saniye sürmelidir.", "Der Spieler tippt auf einen Ast, um ihn für den Schnitt zu markieren.",
  "Eine Veredelung muss in 38 Sekunden anwachsen.", "Ein Schnittauftrag umfasst höchstens 23 Äste.", "El jugador toca una rama y el juego no puede fallar.",
  "Una orden de poda cubre como máximo 23 ramas.", "Le joueur touche une branche pour la marquer.", "Un ordre de taille couvre au plus 23 branches.",
  "The studio must hire 3 more animators by June.", "Fun and satisfying feedback should be felt on every harvest.", "G-04 and §23.6 and L58 and x/47 name things.",
  "The second boss appears on level 12 with 3 phases.", "Frost checks run 3 /day.", "Speed is 2 m/s and 3 x faster than before.",
  "The gate opens. İstanbul’da açılır. It closes after 2 h.", "Apples (approx. ~12) fall every 5 s.", "No more than 2 goats; fewer than 9 hens; 7 or more ducks.",
  "The score 😀 must double within 10 seconds.", "A \"golden\" apple is worth 250 points.", "The player must never see more than 1 dialog at a time.",
];
const cells = [
  "Graft time", "38 s", "Frost checks", "3 /day", "Average stage time", "3–8 min", "Expected level length", "90 s; 400 s per player in a relay",
  "Target session length", "33–38 min solo; up to 53 min", "Frame budget", "16 ms", "Seed limit", "12", "Hedef seviye süresi", "2–3 dk",
  "Bark cap", "5+", "Key", "Value", "Tool", "Code", "Use", "Crate", "Holds", "≥ 4", "~ 25 %", "at least 2 px", "Loft", "Cider shed", "North row",
  "A scion must come from a tree of the same family as its rootstock.", "Cuts limbs thicker than a thumb.", "Pruning saw", "Average level duration", "weekly 30 min", "1", "2", "3",
];
const series = () => pick(["FR-", "GR-", "T", "C", "K-", "Q-", "NFR-"]);
const odd = ["", "  ", "```", "~~~", "|---|---|", "{", "  \"speed\": 3,", "}", "\t", "\u00a0\u00a0", "• ", "- [ ] ", "> quoted line here now", "1. 2. 3."];

function block(next: () => number): string[] {
  const s = series();
  const n = next();
  switch (int(14)) {
    case 0: return [`${pick(["#", "##", "##", "###", "####"])} ${pick(["", "2. ", "5.1 ", "3.2 ", "7 ", "§4 "])}${pick(titles)}`];
    case 1: return [`${pick(["2.", "2.7", "5.6", "10.", "3)"])} ${pick([pick(titles), pick(sentences)])}`];
    case 2: return [pick(titles).toUpperCase()];
    case 3: return ["| ID | Requirement |", "|---|---|", ...Array.from({ length: 1 + int(4) }, (_, i) => `| ${s}${n + i} | ${pick(sentences)} |`)];
    case 4: return [`${s}${n}${pick([": ", ". ", ") ", " — ", " - ", "\t"])}${pick(sentences)}`, `**${s}${n + 1}** — ${pick(sentences)}`];
    case 5: {
      const width = 1 + int(3);
      const rows = 1 + int(4);
      const blank = int(6) === 0;
      const out: string[] = [...Array.from({ length: maybe(width + int(3), 2) ?? 0 }, () => pick(cells))];
      for (let r = 0; r < rows; r++) {
        if (int(5) === 0) out.push(String(r + 1));
        out.push(`${s}${String(n + r * pick([1, 1, 2])).padStart(pick([1, 1, 2]), "0")}${maybe(pick([".1", "a", ".2b"]), 8) ?? ""}`);
        for (let c = 0; c < width; c++) out.push(pick(cells));
        if (blank) out.push("");
      }
      return out;
    }
    case 6: return Array.from({ length: 2 + int(6) }, () => pick(cells));
    case 7: return [`${pick(["- ", "* ", "• ", "", "  - ", "▪"])}${pick(sentences)} ${pick(sentences)}`];
    case 8: return [`${s}${n} to ${s}${n + int(8)}; see ${s}${n + int(12)}.`];
    case 9: return [pick(odd)];
    case 10: return [`${pick(cells)}\t${pick(sentences)}`, `| ${pick(cells)} | ${pick(sentences)} |`];
    case 11: return [pick(sentences).slice(0, 20), pick(sentences).slice(10)];
    default: return [pick(sentences)];
  }
}

function document(): string {
  let label = 0;
  const next = () => (label += 1 + int(2));
  const out: string[] = [];
  if (int(2) === 0) out.push(`# ${pick(["Orbit Garden", "Tide Lantern", "Yıldız Bahçesi"])} — ${pick(["Game Design Document", "Summary", "Oyun Tasarım Belgesi"])}`, "");
  const blocks = 2 + int(14);
  for (let i = 0; i < blocks; i++) {
    out.push(...block(next));
    if (int(3) === 0) out.push("");
  }
  return out.join(pick(["\n", "\n", "\n", "\r\n"]));
}

const sha = () => pick(["a", "b", "c"]).repeat(64);
function extractOptions() {
  return {
    gddSha256: sha(),
    gddRevision: 1 + int(3),
    ...(int(4) === 0 ? { maxRows: int(8) } : {}),
    ...(int(4) === 0 ? { perSection: int(5) } : {}),
  };
}
type Extracted = { text: string; options: ReturnType<typeof extractOptions> };
const rowsOf = (from: Extracted) => extractRequirementRows(from.text, from.options).rows;

// ---- extraction -----------------------------------------------------------------------------------
for (let i = 0; i < 200; i++) {
  const text = document();
  const options = extractOptions();
  record.case(`extract-${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}
// A later revision over an earlier one: identities carry over.
for (let i = 0; i < 40; i++) {
  const before = { text: document(), options: extractOptions() };
  const lines = before.text.split("\n").map((line) => (int(5) === 0 ? line.replace(/^(\W*)The /, "$1A ").replace("must", pick(["must", "shall", "should"])) : line));
  if (int(2) === 0) lines.splice(int(lines.length), 0, pick(sentences));
  const rows = rowsOf(before);
  const proven = rows.filter(() => int(3) === 0).map((r) => r.rid);
  const text = lines.join("\n");
  const options = extractOptions();
  record.case(`revise-${i}`, "revise", [before, text, options, proven], () =>
    plain(extractRequirementRows(text, { ...options, previous: rows, proven: new Set(proven) })));
}
// Single lines, for the bounds read by code.
const figures = ["3", "5", "12", "0.17", "0,37", "4,500", "1.500", "38", "100000", "2"];
const units = ["", " s", " sec", " seconds", "%", " ms", " minutes", " dk", " saniye", " h", " days", " x", "×", " px", " fps", " m/s", " /day", "coins/min", " Stunden", " m", " °", " MB"];
const lead = ["", "at least ", "at most ", "more than ", "under ", "exactly ", "up to ", "~", "≈", "≥ ", "<= ", "level ", "Worlds ", "chapter ", "%", "en az ", "en fazla ", "not ", "never over ", "max. ", "§", "G-", "x/"];
const tail = ["", " or more", " at most", "+", " maximum", "'ten fazla", " üstünde", " nicht überschreiten", " and above", " tops"];
for (let i = 0; i < 300; i++) {
  const one = () => `${pick(lead)}${pick(figures)}${pick(units)}${pick(tail)}`;
  const two = () => `${pick(lead)}${pick(figures)}${pick(units)}${pick(["–", "-", " - ", " to ", " ile ", " bis ", " à "])}${pick(figures)}${pick(units)}`;
  const text = `## Rules\nThe gate must keep ${int(3) === 0 ? two() : one()} here${int(5) === 0 ? ` and ${one()} there` : ""}.\n${maybe(`Gate ${pick(["budget", "limit", "time", "session length"])}\n${int(2) === 0 ? two() : one()}`, 3) ?? ""}`;
  const options = { gddSha256: "a".repeat(64), gddRevision: 1 };
  record.case(`bounds-${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}

// ---- the ledger -----------------------------------------------------------------------------------
for (let i = 0; i < 40; i++) {
  const campaign = {
    ...(int(8) === 0 ? {} : { gddText: int(8) === 0 ? pick(["", " \n\t ", "\u00a0\ufeff"]) : document() }),
    ...(int(3) === 0 ? { gddSha256: sha() } : {}),
    ...(int(3) === 0 ? { gddRevision: int(4) } : {}),
  };
  const options = { atMs: int(100000), ...(int(5) === 0 ? { maxRows: int(6) } : {}) };
  record.case(`ledger-${i}`, "ledger", [campaign, options], () => plain(requirementLedgerFrom(campaign, options)));
}

// ---- quotes ---------------------------------------------------------------------------------------
/** A quote: mostly a stretch of the document, sometimes reworded, respaced or too short. */
function quoteFrom(text: string): string {
  const lines = text.split("\n").filter((l) => l.trim() !== "");
  if (lines.length === 0 || int(10) === 0) return pick(sentences);
  const at = int(lines.length);
  let quote = lines.slice(at, at + pick([1, 1, 1, 2, 3])).join(pick(["\n", " ", "  "]));
  if (int(5) === 0) quote = quote.slice(int(10), 10 + int(60));
  if (int(8) === 0) quote = quote.replace(/ /g, "   ");
  if (int(15) === 0) quote = `${quote} ${"and so on 😀".repeat(20)}`;
  return quote;
}
const sources = ["audit-added", "review-added", "llm-added"] as const;
for (let i = 0; i < 90; i++) {
  const from = { text: document(), options: { ...extractOptions(), maxRows: int(6) } };
  const rows = rowsOf(from);
  const text = int(6) === 0 ? document() : from.text;
  const quotes = Array.from({ length: int(7) }, () => quoteFrom(text));
  if (quotes.length > 1 && int(3) === 0) quotes.push(quotes[0]!);
  const options = { gddSha256: sha(), gddRevision: 1 + int(3), source: pick(sources) };
  record.case(`quotes-${i}`, "quotes", [from, text, quotes, options], () => plain(rowsFromQuotes(text, quotes, rows, options)));
}

// ---- the add-only pass ----------------------------------------------------------------------------
function reply(text: string): string | null {
  if (int(8) === 0) return null;
  if (int(10) === 0) return pick(["", "no rows", "{\"rows\": 3}", "[1,2]", "{\"rows\":[1,null,\"x\",[\"y\"],{}]}", "{broken", "{\"other\":[]}"]);
  const rows = Array.from({ length: int(14) }, () => {
    const quote = quoteFrom(text);
    const requirement = pick([undefined, "", "  ", 7, quote, quote, quote.slice(0, 30), `${quote} with a dragon`, pick(sentences)]);
    return int(20) === 0 ? { quote: 3, requirement } : { quote, requirement };
  });
  const json = JSON.stringify({ rows });
  return pick([json, json, `Here you go:\n\`\`\`json\n${json}\n\`\`\``, `${json}\nand also {"rows": "none"}`, `{"rows":[]} then ${json}`]);
}
for (let i = 0; i < 90; i++) {
  const from = { text: document(), options: { ...extractOptions(), maxRows: int(8) } };
  const rows = rowsOf(from);
  const text = from.text;
  const options = {
    gddSha256: sha(), gddRevision: 1 + int(3),
    ...(int(2) === 0 ? { chunkChars: pick([1, 40, 120, 400]) } : {}),
    ...(int(4) === 0 ? { maxChunks: int(4) } : {}),
  };
  const replies = Array.from({ length: 1 + int(4) }, () => reply(text));
  const asks: Array<{ system: string; user: string }> = [];
  const ask: CompleteText = async (system, user) => {
    const answer = replies[asks.length % replies.length]!;
    asks.push({ system, user });
    if (answer === null) throw new Error("provider down");
    return answer;
  };
  await record.caseAsync(`add-${i}`, "add", [from, text, replies, options], async () => {
    const result = await proposeRowsAddOnly(text, ask, rows, options);
    return plain({ result, asks });
  });
}

// ---- ownership ------------------------------------------------------------------------------------
const refs = ["§1", "§2", "§2.1", "§3", "§5", "§5.1", "§5.2", "§7", "§10", "§1–§2", "§2-3", "§5.1–§5.2", "§6 – 2", "§§2 to §§5", "§7 bis §3", "§ 4 hasta § 9", "§2.1.3", "§ 5 a § 7"];
const ids = ["m1", "m2", "m3", "m4", "mcov1", "mfinal-4", "7", "12", "final"];
for (let i = 0; i < 150; i++) {
  const from = { text: document(), options: extractOptions() };
  const changes: Array<Record<string, unknown>> = [];
  const rows: RequirementRow[] = rowsOf(from).map((row) => {
    const change: Record<string, unknown> = {
      ...(int(8) === 0 ? { status: pick(["waived", "excluded", "passing", "failing", "open"]) } : {}),
      ...(int(8) === 0 ? { owner: pick(ids) } : {}),
    };
    changes.push(change);
    return { ...row, ...change } as RequirementRow;
  });
  const headings = [...new Set(rows.flatMap((r) => [...(r.sectionPath ?? []), r.section]))].filter((h) => h !== "");
  const heading = () => (headings.length > 0 && int(4) !== 0 ? pick(headings) : pick(titles));
  const milestones = Array.from({ length: int(6) }, () => {
    const id = pick(ids);
    return {
      id,
      ...(int(2) === 0 ? { coveredSections: Array.from({ length: int(3) }, () => pick([heading(), `${pick(["2.", "§5"])} ${heading()}`, heading().toUpperCase()])) } : {}),
      ...(int(5) === 0 ? {} : { prompt: `Build ${some(refs, 3).join(pick([", ", " and ", " "]))} now.` }),
    };
  });
  const options = {
    atMs: int(1000),
    ...(int(2) === 0 ? { excluded: Array.from({ length: int(3) }, () => pick([`${heading()}: later`, `${heading()}`, `Events beyond the ${heading()}: later`, "Map: later", ": nothing", `The ${heading()} : x: y`])) } : {}),
    ...(int(5) === 0 ? { finalId: pick(ids) } : {}),
  };
  record.case(`assign-${i}`, "assign", [from, changes, milestones, options], () => {
    const result = assignOwners(rows, milestones, options);
    return plain({ ...result, byMilestone: Object.entries(result.byMilestone) });
  });
}
for (const id of ["m1", "mcov", "mcov1", "mfinal", "mfinal-4", "xmcov", "Mcov1", ""]) {
  record.case(`planned-${id}`, "planned", [id], () => isPlannedMilestone(id));
}

record.write();

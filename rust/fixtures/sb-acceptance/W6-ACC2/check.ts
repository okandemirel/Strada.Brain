// The independent check's cases for the six files of this unit. A case's name says which test file
// replays it (rows, verdict, view). Everything is invented. SB_SEED draws other inputs; a seed of a
// million or more draws twelve times as many.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  type CompleteText, assignOwners, extractRequirementRows, proposeRowsAddOnly, requirementLedgerFrom, rowsFromQuotes,
} from "../../../../src/campaign/requirement-rows.js";
import type { RequirementRow } from "../../../../src/campaign/scope-types.js";
import { isAcceptanceTestName } from "../../../../src/campaign/scope-types.js";
import { attributeRun, judgeMilestone, modelId, samePath } from "../../../../src/campaign/scope-verdict.js";
import { generateCampaignId, milestoneLadderSchema } from "../../../../src/campaign/types.js";
import {
  deviceArtifactsOf, deviceDefectClause, deviceProofs, deviceReportLines, deviceStageAnswers, oneLine, runDeviceStage,
} from "../../../../src/campaign/device-run.js";
import {
  artDirectionText, extractLookDescription, frameMediaType, parseMatchLine, visualAcceptance,
} from "../../../../src/campaign/visual-conformance.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC2 (check)");
const seed = Number(process.env.SB_SEED ?? 40417);
const rand = random(seed);
const times = (n: number) => (seed >= 1_000_000 ? n * 12 : n);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (odds: number) => int(odds) === 0;
const many = <T>(most: number, one: () => T): T[] => Array.from({ length: int(most + 1) }, one);
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const sorted = (_: string, value: unknown) =>
  value !== null && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1))) : value;
/** Stored rows and the view's results: the port's structs do not keep the order of the keys. */
const plainSorted = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value), sorted));

// ==== requirement rows =============================================================================

/** One design per language, holding every shape a row is read from. */
const DOCUMENTS = [
  `# Kelp Ferry — Design Document

Contents
1. Dock Rules
2. Screens

## 1. Dock Rules
| ID | Rule |
|---|---|
| D-01 | The ferry must never carry more than 12 crates at a time. |
| D-02 | The player must press a buoy to mark it; a mark lasts 3.5 seconds. |
| D-05 | The tide only turns when the bell has rung, i.e. once per round. |
Rules D-01 through D-08 are the dock rules.
- The crane must lift at least 4 crates per minute.
- Each crossing lasts between 40 and 55 s.
Load a crate -> cross the bay -> unload it at the pier.
When the timer runs out the round is lost and the ferry sinks.

### 1.1 Tuning
Rope length
14 px
Crate cap
9
Average session length
12–18 min solo; up to 25 min in a pair
Buoy glow
~ 0.25 s
How long a buoy stays lit after a tap

## 2. Screens
### Harbour Map
The map must show every pier the player has reached.
### Pause Menu
Tap anywhere to resume.
### Screen Flow
Start, dock, results.

## 3. Performance
The game must hold 55 fps on a mid-range phone and boot in under 4 seconds.
Level load takes at most 2.5 s.

## 4. Mood
The palette should feel salty and always calm.

## 5. Budget
The studio must spend no more than 40 days on art.`,
  `# Mercan Feneri — Oyun Tasarım Belgesi

## 1. Fener Kuralları
F-1: Oyuncu bir fenere dokunarak onu yakmalıdır.
F-2: Bir fener en az 6 saniye yanmalı ve bu süre asla kısalmaz.
F-4: Aynı anda en fazla 5 fener yanabilir.
Her tur 60–75 saniye sürmelidir.
Işık %40 altına düştüğünde oyuncu kaybeder ve seviye tamamlanır.
Fırtına yalnızca gece gelir, örn. üçüncü bölümde.

## 2. Ekranlar
### Ana Menü
### Sonuç Ekranı
Sonuç ekranı her zaman toplanan ışığı göstermelidir.
### Ekran Akışı

## 3. Performans
Oyun 50 fps hızında çalışmalı ve 5 saniyenin altında açılmalıdır.
Hedef seviye süresi
2–3 dk
Fener yarıçapı
1,25 cm

## 4. Gelir Hedefleri
Gelir hedefi ilk ay için zorunlu bir sınırdır.`,
  `# Nebelzug — Spieldesign

## 1. Gleisregeln
| R1 | Der Spieler tippt auf eine Weiche, um sie zu stellen. |
| R2 | Ein Zug darf nicht mehr als 7 Wagen ziehen. |
| R3 | Die Fahrt dauert höchstens 90 Sekunden und das Signal ist immer sichtbar. |
Eine Weiche muss mindestens 1,5 Sekunden gesperrt sein.
Wenn der Nebel das Gleis erreicht, ist das Level verloren und die Runde vorbei.

## 2. Bildschirme
### Hauptmenü
### Ergebnisbildschirm
Der Bildschirm muss die Punkte und das Wetter zeigen.
### Übersicht der Bildschirme

## 3. Zeitplan
Das Team muss die Arbeit bis Mai beenden.

## 4. Leistung
Das Spiel soll mit 60 fps laufen und nicht länger als 3 s starten.
Wagenlänge
4 bis 6 cm`,
  `# Faro de Sal — Documento de diseño

## 1. Reglas del faro
S-01. El jugador toca una lámpara para encenderla y la luz nunca parpadea.
S-02. Una lámpara debe durar al menos 8 segundos.
S-03. Las olas no pueden superar como máximo los 3 metros por nivel.
Cuando la marea sube, la partida se pierde y el juego termina.
Los barcos siempre llegan del este, p. ej. al amanecer.

## 2. Pantallas
### Menú principal
### Mapa de pantallas
### Pantalla de resultados
La pantalla debe mostrar el total de sal.

## 3. Hoja de ruta
El equipo debe contratar a una persona en marzo.

## 4. Estilo
La paleta debe dar una sensación tranquila.`,
  `# Verger de Brume — Document de conception

## 1. Règles du verger
V-1 — Le joueur touche une branche pour la couper et elle ne repousse jamais.
V-2 — Une greffe doit prendre en 20 secondes au plus.
V-3 — Les paniers portent au moins 5 kg et une seule échelle.
Quand la brume tombe, la partie est perdue et le niveau est terminé.
Chaque récolte dure de 30 à 45 secondes.

## 2. Écrans
### Écran des résultats
### Liste des écrans
L'écran doit toujours afficher les fruits avec leur poids.

## 3. Équipe
Une personne doit suivre les risques.

## 4. Ambiance
La palette est uniquement une sensation de brume.`,
];

const SPACES = ["\u00a0", "\u2003", "\u3000", "\ufeff", "\u2028", "\u2029", "\u0085", "\u200b", "\u180e", "\u202f", "\t", "\v", "\f", "  ", "\r"];
const HALVES = ["\ud83d", "\ude00", "\ud835", "\udc00\ud800"];
const DIGITS = ["٣", "３", "𝟑", "Ⅳ", "½", "0", "00", "9.", ",5", "1234567890123456789012", "0.1234567890123456789012345678", "1e3", "007"];
const LOOKALIKES: Record<string, string> = { K: "\u212a", k: "\u212a", s: "\u017f", S: "\u017f", i: "İ", I: "ı", A: "\u0391", a: "\u0430", é: "e\u0301", ü: "u\u0308", ß: "ẞ", "-": "\u2011", "–": "−", "'": "’" };
/** Lines that lie at a reader's length, cap or character limits. */
const EDGES = [
  "x".repeat(39) + "1", "Buoy " + "y".repeat(35), "Buoy " + "y".repeat(36), "Buoy " + "y".repeat(43), "Buoy " + "y".repeat(44), "38 s " + "z".repeat(59), "38 s " + "z".repeat(60),
  "one two three four five six", "one two three four five six seven", "The ferry must wait at least " + "very ".repeat(16) + "5 seconds", "Give it 5 " + "very ".repeat(13) + "at most here",
  "levels" + " ".repeat(9) + "7 s to go", "levels" + " ".repeat(10) + "7 s to go", "levels" + " ".repeat(11) + "7 s to go", "level 😀 7 s for the crossing", "The crossing takes 1000000 to 2,000,000 px here.",
  "It must take 0.1234567890123456789012345678 s to dock.", "Rope weight\n0.00000000000000000000000001", "Rope weight\n~1,234,567", "Rope limit\n≥ 5+", "Rope cap\n10%", "Rope budget\n5 – 5 s", "Rope budget\n9–3 s",
  "D-10.2a: the keel must hold firm", "D-10.2ab: the keel must hold firm", "ABCDE-1: the keel must hold firm", "D-1234: the keel must hold firm", "D-7:", "D-7: keel", "**D-7** the keel must hold", "__D-8__: the keel must hold", "D-9 - the keel must hold",
  "D-1\nkeel\nmust hold\nD-2\nsail\nmust turn\nD-3\nrope\nmust bend", "Code\nPart\nUse\nD-1\nkeel\nD-2\nsail", "1\nD-1\nkeel\n2\nD-2\nsail", "D-1\n\nkeel\n\nD-2\n\nsail\n\nD-4\n\nmast",
  "D-1\nkeel\nD-1\nsail", "D-2\nkeel\nD-1\nsail", "D-1a\nkeel\nD-1b\nsail\nD-1.1\nmast", "D-1\nD-2\nD-3", "see D-1…D-9 and D-3 to E-9, D-4 to 12, D-1 to D-900", "D-19 is named, D-20. is not, D-21",
  "Levels last 74–95 s, never longer than 100 s, at least 60 s.", "The game must run at 60 fps or 30 fps.", "Sessions last at most 9 minutes and at least 4 minutes.", "Boot takes 3 s.\nBoot takes 3 s.",
  "```\nThe keel must hold.\n```", "~~~", "{", "\"speed\": 3,", "[\"a\"]", "|---|---|", "|:--", "- - * + • The sail must turn.", "+ must sail now or later", "*bold* text must be kept",
  "e.g. This must be one sentence. (See below) must be two! «Donc» must be three? ¿Que must be four", "The vb. Büyük must stay whole.", "The end of it.  Ünder the sea it must stay.", "must 1. 2 must 3! 4 must",
  "WHEN THE BELL RINGS, THE LEVEL IS LOST", "a => b => c is the way of it", "a → b is the way of it", "The team must rate %5, %5 and % 6.", "3 m/s, 4 /day, 5 / day, 6 crates-each/min", "5 seconds6 and 7 secondss and 8 hours",
  "## Screens", "## Menü", "### Karte", "### Pop-up (small)", "### (…)", "### Menu", "## Menu", "### Hud Map", "### Liste der Popups", "## 3. Risks and Countermeasures", "## Team", "## Team Colours", "## Release Roadmap", "#### 1.2.3.4 Deep", "§7 Tides", "7.4 Tides must turn;", "## Chiffre d ' affaires", "## D7 Retention",
  "Players return D7 retention 40% of the time, which must hold.", "KPI-1: revenue must grow", "Your loot tone must feel fine", "Swipe the net, then the player must drag it", "a player will see 4 crates; tap to load them all in one go now",
];

function words(text: string): string {
  const at = int(text.length + 1);
  const cut = (n: number) => text.slice(0, at) + n + text.slice(at);
  switch (int(13)) {
    case 0: return text.replace(/ /g, (s) => (chance(12) ? pick(SPACES) : s));
    case 1: return text.slice(0, at) + pick(HALVES) + text.slice(at);
    case 2: return text.replace(/\d+/g, (d) => (chance(6) ? pick(DIGITS) : d));
    case 3: return Array.from(text, (c) => (LOOKALIKES[c] !== undefined && chance(15) ? LOOKALIKES[c] : c)).join("");
    case 4: return text.slice(0, at) + text.slice(at + 1 + int(12));
    case 5: return text.split("\n").map((l) => (chance(6) ? l.toUpperCase() : l)).join("\n");
    case 6: return text.split("\n").map((l) => (chance(8) ? pick(EDGES) : l)).join("\n");
    case 7: return text.split("\n").flatMap((l) => (chance(8) ? [l, l] : chance(9) ? [] : [l])).join("\n");
    case 8: { const l = text.split("\n"); const a = int(l.length); const b = int(l.length); [l[a], l[b]] = [l[b]!, l[a]!]; return l.join("\n"); }
    case 9: return text.split("\n").map((l) => (chance(5) ? `${pick(["  ", "> ", "- ", "\u00a0• ", "1. ", "a) ", "| ", "\t"])}${l}${pick(["", " |", "\r", " ", ";", "😀", "\ud83d"])}` : l)).join("\n");
    case 10: return text.split("\n").map((l) => (l.startsWith("#") && chance(3) ? l.replace(/^#+/, pick(["#", "##", "####", "#######", " ##", ""])) : l)).join("\n");
    case 11: return text.replace(/\n/g, () => (chance(9) ? pick(["\r\n", "\n\n", "\n \n", "\r", "\u2028"]) : "\n"));
    default: return cut(int(100));
  }
}
function document(): string {
  let text = pick(DOCUMENTS);
  if (chance(5)) text = `${text}\n${pick(DOCUMENTS).split("\n").slice(int(12), 12 + int(20)).join("\n")}`;
  // A part of the document, so that the fixture stays small.
  const lines = text.split("\n");
  const from = int(lines.length - 8);
  text = [lines[0], ...lines.slice(from, from + 8 + int(22))].join("\n");
  for (let i = int(5); i > 0; i--) text = words(text);
  if (chance(4)) text += `\n${many(4, () => pick(EDGES)).join("\n")}`;
  return text;
}

const LIMITS = [0, -0, -1, 0.5, 1, 2.5, 3, Number.NaN, Infinity, -Infinity];
const sha = "c".repeat(64);
const revision = () => pick([1, 2, 3, 1.5, 0]);
const extractOptions = () => ({
  gddSha256: sha, gddRevision: revision(), ...(chance(4) ? { maxRows: pick(LIMITS) } : {}), ...(chance(4) ? { perSection: pick(LIMITS) } : {}),
});
for (const [i, edge] of EDGES.entries()) {
  const text = `## 1. Keel\n${edge}\n\nafter`;
  const options = { gddSha256: sha, gddRevision: 1 };
  record.case(`rows edge ${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}
for (let i = 0; i < times(150); i++) {
  const text = document();
  const options = extractOptions();
  record.case(`rows extract ${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}
/** Claims read out of one fragment, a maximum and a minimum in every order. */
for (let i = 0; i < times(50); i++) {
  const n = () => 1 + int(120);
  const part = () => pick([`at most ${n()}`, `at least ${n()}`, `no more than ${n()}`, `up to ${n()}`, `${n()}`, `over ${n()}`, `${n()}–${n() + 60}`]) + pick([" seconds", " s", " minutes", " fps", ""]);
  const line = `${pick(["A session lasts", "The game must run at", "Boot takes", "Levels last", "Level load takes", "The game ships with", "Sessions run"])} ${[part(), part(), ...many(2, part)].join(pick([" and ", ", ", " or ", "; "]))}${pick([".", " levels.", ""])}`;
  const text = `## 1. Pace\n${line}${chance(3) ? `\n${line}` : ""}\n`;
  const options = { gddSha256: sha, gddRevision: 1 };
  record.case(`rows claims ${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}
/** Three claims in one fragment: the earlier minimum goes back to the front. */
for (const [i, line] of [
  "At most 60 fps and at least 30 fps and at least 40 levels", "At most 60 fps and at least 30 fps and at most 40 levels", "At least 30 fps and at most 60 fps and at least 40 levels", "At most 60 fps and 40 levels and a session lasts at least 5 minutes",
].entries()) {
  const text = `## 1. Pace\n${line}\n`;
  const options = { gddSha256: sha, gddRevision: 1 };
  record.case(`rows three claims ${i}`, "extract", [text, options], () => plain(extractRequirementRows(text, options)));
}
for (let i = 0; i < times(12); i++) {
  const campaign = { gddText: pick([document(), "\ufeff\u3000", "\u200b", "\ud83d", "a\udc00 must be b"]), ...(chance(3) ? { gddSha256: "" } : {}), ...(chance(3) ? { gddRevision: pick([0, -0, Number.NaN]) } : {}) };
  const options = { atMs: pick([0, -0, 1.5, 1e21]) };
  record.case(`rows ledger ${i}`, "ledger", [campaign, options], () => requirementLedgerFrom(campaign, options) ?? null);
}

/** Rows as a stored ledger may hold them: no path, a tail that names another identity, another span. */
function storedRows(text: string): RequirementRow[] {
  const rows = extractRequirementRows(text, { gddSha256: sha, gddRevision: 1, maxRows: 7 }).rows as unknown as Record<string, unknown>[];
  for (const row of rows) {
    if (chance(3)) delete row.sectionPath;
    if (chance(6)) row.section = pick(["", "Dock Rules", "Ekranlar", "\ud83d Tides"]);
    if (chance(6)) row.sectionNumber = pick(["1", "1.1", "", "1..2", "2.x", "7", "01"]);
    if (chance(6)) row.encoded = pick([row.text, "", `${String(row.encoded)} `, String(row.encoded).slice(0, -3), String(rows[0]!.encoded)]);
    if (chance(6)) row.text = pick(["", "a", String(row.text).toUpperCase(), `${String(row.text)}\ud83d`, "The keel must hold."]);
    if (chance(8)) row.span = pick([{ start: 0, end: 0 }, { start: 0, end: 1e9 }, { start: 5, end: 3 }]);
    if (chance(8)) row.kind = pick(["claim", "rule", "aspiration"]);
  }
  return rows as unknown as RequirementRow[];
}
const lineOf = (text: string) => pick(text.split("\n"));
function quoteOf(text: string): string {
  const at = int(text.length);
  const line = lineOf(text);
  return pick([
    () => line, () => line, () => line.trim(), () => text.slice(at, at + 19 + int(4)), () => text.slice(at, at + 40 + int(260)), () => ` ${line.replace(/ /g, pick(SPACES))}\n`,
    () => line.toUpperCase(), () => line.normalize("NFD"), () => `${line}\ud83d`, () => pick(["", "\ufeff", "must be exactly 19..", "must be exactly 20 ..", "\ud83d".repeat(20)]),
  ])();
}
for (let i = 0; i < times(70); i++) {
  const text = document();
  const rows = storedRows(chance(6) ? document() : text);
  const quotes = many(9, () => quoteOf(text));
  const options = { gddSha256: sha, gddRevision: revision(), source: pick(["audit-added", "review-added"] as const) };
  // Half the time an existing row already carries the identity a new quote would get.
  if (chance(2) && rows.length > 0) {
    const first = rowsFromQuotes(text, quotes, rows, options).added;
    if (first.length > 0) pick(rows).rid = pick(first).rid;
  }
  record.case(`rows quotes ${i}`, "stored-quotes", [text, quotes, rows, options], () => plainSorted(rowsFromQuotes(text, quotes, rows, options)));
}

function reply(text: string): string | null {
  if (chance(12)) return null;
  const rows = Array.from({ length: pick([1, 3, 6, 14, 16]) }, () => {
    const quote = quoteOf(text);
    return { quote, ...(chance(4) ? { requirement: pick(["", "\ufeff", null, ["x"], quote.toUpperCase(), `${quote} ${quote.split(" ").map((w) => `${w}x`).join(" ")}`, "...", "the of and"]) } : {}) };
  });
  const json = JSON.stringify({ rows });
  return pick([
    json, json, json, json.replace("{\"rows\"", "{\"rows\":[],\"rows\""), `{"a":${json}}`, `${json}${JSON.stringify({ rows: rows.slice(0, 2) })}`, `${json} {"rows":{}}`, `{"rows":[[],"x",0,null,${JSON.stringify(rows[0])}]}`,
    json.slice(0, -1), `\`\`\`json\n${JSON.stringify({ rows }, null, 2)}\n\`\`\``, `{"__proto__":{"rows":[1]}}`, `[${json}]`, `{'rows':[]}`, `${json}}`, `{"rows":[{"quote":"unclosed}`,
  ]);
}
for (let i = 0; i < times(60); i++) {
  const text = document();
  const rows = storedRows(text);
  const replies = many(3, () => reply(text)).concat([reply(text)]);
  const options = {
    gddSha256: sha, gddRevision: revision(),
    ...(chance(3) ? { chunkChars: pick([...LIMITS.filter((n) => Number.isNaN(n) || n >= 1), 80, 333]) } : {}), ...(chance(4) ? { maxChunks: pick(LIMITS) } : {}),
  };
  const asks: Array<{ system: string; user: string }> = [];
  const ask: CompleteText = async (system, user) => {
    const answer = replies[asks.length % replies.length]!;
    asks.push({ system, user });
    if (answer === null) throw new Error("provider down");
    return answer;
  };
  await record.caseAsync(`rows add ${i}`, "stored-add", [text, replies, rows, options], async () => {
    const result = await proposeRowsAddOnly(text, ask, rows, options);
    return plainSorted({ result, asks: asks.map((a) => a.user) });
  });
}

/** Enough new sentences in one section for the cap of ten. */
for (const [i, count] of [10, 11, 13].entries()) {
  const parts = ["keel", "sail", "rope", "mast", "deck", "hull", "oar", "helm", "bell", "lamp", "anchor", "net", "flag"].slice(0, count);
  const text = `## 1. Refit\n${parts.map((p) => `Each ${p} gets a fresh coat of ${p} paint.`).join("\n")}\n`;
  const rows = parts.map((p) => ({ requirement: `coat the ${p} with fresh ${p} paint`, quote: `Each ${p} gets a fresh coat of ${p} paint.` }));
  // A rejected proposal takes no place under the cap.
  if (i === 1) rows.splice(4, 0, { requirement: "x", quote: "short" });
  const replies = [JSON.stringify({ rows })];
  const options = { gddSha256: sha, gddRevision: 1 };
  await record.caseAsync(`rows cap ${count}`, "stored-add", [text, replies, [], options], async () => {
    const asks: string[] = [];
    const result = await proposeRowsAddOnly(text, async (_, user) => { asks.push(user); return replies[0]!; }, [], options);
    return plainSorted({ result, asks });
  });
}

const REFERENCES = ["§1", "§1.1", "§§1–§2", "§1-1.1", "§1.1–§1", "§01", "§1 through §3", "§ 1\u00a0to § 2", "§1–2.5.1", "§999", "§1234", "§1.", "§1.1.1.1", "§2 – 3", "§ 1 HASTA § 9", "§1 TO §3"];
const IDS = ["m1", "m2", "mcov", "mfinal", "10", "9", "010", "4294967294", "4294967295", "-1", "1.5", ""];
for (let i = 0; i < times(90); i++) {
  const text = document();
  const rows = storedRows(text);
  for (const row of rows) {
    if (chance(5)) row.owner = pick(IDS);
    if (chance(6)) row.status = pick(["waived", "excluded", "check-fault", "unmeasured"]);
  }
  const headings = rows.flatMap((r) => [...(r.sectionPath ?? []), r.section]);
  const heading = () => (headings.length > 0 && !chance(4) ? pick(headings) : pick(["Dock Rules", "Screens", "", "Map", "Écrans", "a"]));
  const milestones = many(6, () => ({
    id: pick(IDS),
    ...(chance(2) ? { coveredSections: many(2, () => pick([heading, () => heading().toUpperCase(), () => `${heading()}\ud83d`, () => heading().slice(0, 4), () => `1.1 ${heading()}`])()) } : {}),
    ...(chance(4) ? {} : { prompt: `Build ${many(3, () => pick(REFERENCES)).join(pick([", ", "", " "]))}` }),
  }));
  const options = {
    atMs: pick([0, 7, 1.5]),
    ...(chance(2) ? { excluded: many(3, () => pick([() => `${heading()}: later`, () => `\u3000${heading()} \ufeff: a: b`, () => heading().slice(0, 4), () => heading().slice(0, 3), () => "::", () => `${heading()}\ud83d`])()) } : {}),
    ...(chance(4) ? { finalId: pick(IDS) } : {}),
  };
  record.case(`rows assign ${i}`, "stored-assign", [rows, milestones, options], () => {
    const result = assignOwners(rows, milestones, options);
    return plainSorted({ ...result, byMilestone: Object.entries(result.byMilestone) });
  });
}

// ==== the verdict ==================================================================================
const PATHS = [
  "Assets/StradaAcceptance/M1/A.cs", "ASSETS/STRADAACCEPTANCE/m1/a.CS", "\\\\host\\Assets\\StradaAcceptance\\M1\\A.cs", "\ufeffAssets/StradaAcceptance/M1/A.cs", " ./Assets/StradaAcceptance", "./ Assets/StradaAcceptance",
  ".\\Assets\\\\\\StradaAcceptance.meta", "Assets/StradaAcceptance/", "Assets/StradaAcceptance.META ", "/", "", "a", "/a", "//a", "A.cs", "M1/A.cs", "ΟΔΟΣ/A.cs", "οδος/a.cs", "οδοσ/a.cs", "\ud83d/A.cs", "ΑΣ\ud83d/a", "ας\ud83d/a", "\u212a.cs", "k.cs",
];
for (const [i, a] of PATHS.entries()) for (const [j, b] of PATHS.entries()) if (i <= j) record.case(`verdict path ${i} ${j}`, "path", [a, b], () => samePath(a, b));
["\u3000Org/ΟΔΟΣ ", "a//", "K\u212a", "İ/I", "\u200bx", "x\\y"].forEach((m, i) => record.case(`verdict model ${i}`, "model", [m], () => modelId(m)));
["Strada.Acceptance.\ud83d", "strada.Acceptance.a", "\u200bStrada.Acceptance.a", "Strada.Acceptance..", "Strada.Acceptance.\u3000a"].forEach((n, i) => record.case(`verdict name ${i}`, "name", [n], () => isAcceptanceTestName(n)));

const NAMES = ["10", "9", "b.T", "a.T", "\u3000a.T\ufeff", "4294967294", "4294967295", "01", "a.T\ud83d", ""];
const said = () => pick(["", " \n ", `${"m".repeat(298 + int(4))}😀`, `a\u2028b\u0085c`, "\ud83d", "one  two", "\ufeff"]);
const acceptance = () => ({
  admitted: !chance(3), ...(chance(2) ? { refusal: { kind: pick(["count-mismatch", "skipped", "lock"]), detail: said() } } : {}), ...(chance(2) ? { runId: "r" } : {}), revision: pick(["rev", "rev", "Rev"]),
  expected: [], failedNames: many(2, () => pick(NAMES)), unattributed: pick([0, 0, 0, 0, -0, 0.5, 1e21, Number.NaN, 2 ** 53]), flaky: many(1, () => pick(NAMES)),
  acceptanceCompileErrors: chance(3) ? many(2, () => ({ path: pick(PATHS), message: said(), ...(chance(2) ? { line: pick([-0, 3, Number.NaN, 1e21]) } : {}), ...(chance(2) ? { code: pick(["", " ", "CS1"]) } : {}) })) : [],
  tamper: many(2, () => pick(PATHS.filter((p) => p.isWellFormed()))), failures: many(3, () => ({ name: pick(NAMES), message: said() })),
});
for (let i = 0; i < times(150); i++) {
  const run = acceptance();
  const expected = many(6, () => ({ testName: pick(NAMES), path: pick(PATHS) }));
  const before = many(3, () => pick(NAMES));
  record.case(`verdict attribute ${i}`, "attribute", [run, expected, before], () => plain(attributeRun(run as never, expected, new Set(before))));
}
const KEYS = ["done", "error", "error", "task_stuck", "provider_quota", "interrupted", "cut_short"];
for (let i = 0; i < times(150); i++) {
  const row = (rid: string) => ({
    rid, encoded: "e", text: pick([`${"t".repeat(157 + int(4))}😀`, "keel  holds\u0085", "\ud83d", ""]), section: pick(["", "\u3000", "Dock"]), ...(chance(3) ? { sectionNumber: pick(["", "0", " "]) } : {}), ...(chance(3) ? { label: pick(["", "D-1"]) } : {}),
    line: pick([1, 0, -0, 1.5, 1e21]), span: { start: 0, end: 3 }, kind: pick(["rule", "claim", "claim", "judgement"]), source: "extracted", ownership: [], status: pick(["open", "passing", "waived"]),
    checks: many(2, () => ({ kind: "test", testName: pick(["a.T", "b.T"]), path: "p", bodySha: pick(["x", "y"]), ...(chance(3) ? { supersededAtMs: pick([0, 5]) } : {}), ...(chance(4) ? { weak: "" } : {}) })), gddSha256: "s", gddRevision: 1,
  });
  const writer = () => ({ provider: "p", model: pick(["o/K", "\u212a", "k ", "z"]), independence: chance(6) ? "same-model" : "different-model" });
  const own = many(3, () => row(pick(["2", "1", "r"])));
  const regression = many(2, () => row(pick(["1", "g"])));
  const results: Record<string, unknown> = {};
  for (const r of [...own, ...regression]) if (!chance(7)) results[r.rid] = { revision: chance(6) ? "Rev" : "rev", atMs: 1, detail: said(), outcome: pick(["pass", "pass", "pass", "pass", "fail", "flaky"]) };
  const input = {
    milestoneId: "m", mode: "on", revision: "rev", compile: { ran: !chance(7), ok: !chance(7), detail: said() }, tamper: chance(4) ? many(3, () => pick(PATHS.filter((p) => p.isWellFormed()))) : [], own, regression, results,
    run: { ...acceptance(), ...(chance(3) ? {} : { admitted: true, revision: "rev", unattributed: 0, tamper: [] }) },
    sources: many(2, () => ({ milestoneId: "m", path: "p", sha256: "f", source: "", writer: writer(), revisions: 1, tests: ["1", "2", "r", "g"].map((rid) => ({ rid, testName: pick(["a.T", "b.T"]), bodySha: pick(["x", "y"]), ...(chance(5) ? { writer: writer() } : {}) })) })),
    integrity: { terminalKeys: many(3, () => pick(KEYS)), worst: pick([...KEYS, "Done", null]), source: "spine", workerModels: many(1, () => pick(["K", "x/z", "Z"])), ...(chance(2) ? { infrastructureErrors: pick([0, -0, 1, 1e21, Infinity, 0.5]) } : {}) },
    gates: { visualEvidence: "pass", noWork: "pass", art: pick(["pass", "fail"]), prosOnly: pick(["not-armed", "fail", "pass"]) }, proseFailure: chance(6),
    ...(chance(4) ? { unbound: { 1: { missingObservable: said(), told: chance(2) } } } : {}),
  };
  record.case(`verdict judge ${i}`, "judge", [input], () => plain(judgeMilestone(input as never)));
}
const long = (n: number) => pick(["p", "😀", "\ud83d", " "]).repeat(n);
for (let i = 0; i < times(24); i++) {
  const plan = () => ({ title: long(pick([1, 100, 101, 200, 201])), prompt: long(pick([20, 39, 40, 4000, 4001].slice(0, chance(12) ? 5 : 3))), ...(chance(3) ? { coveredSections: pick([undefined, null, [long(160)], [long(161)], [""], { length: 1 }]) } : {}) });
  const value = { milestones: many(3, plan), excluded: pick([[], [long(200)], [long(201), 1], undefined]), extra: 1 };
  record.case(`verdict ladder ${i}`, "ladder", [value], () => {
    const parsed = milestoneLadderSchema.safeParse(value);
    return plain(parsed.success ? { ok: parsed.data } : { error: parsed.error.message });
  });
}
const RANDOMS = [1 - 2 ** -53, 2 ** -53, 2 ** -52, Number.MIN_VALUE, 1e-300, 2 ** -10, 1 - 1 / 36, 1 / 1296, 0.49999999999999994, 35.5 / 36];
for (let i = 0; i < times(30); i++) RANDOMS.push(rand() ** (1 + int(9)), 1 - rand() * 2 ** -int(50));
const [clock, dice] = [Date.now, Math.random];
RANDOMS.forEach((value, i) => {
  const now = pick([0, 1_800_000_000_000, 1e21]);
  Date.now = () => now;
  Math.random = () => value;
  record.case(`verdict id ${i}`, "id", [now, value], () => generateCampaignId());
});
[Date.now, Math.random] = [clock, dice];

// ==== the view: the look, the frame's verdict, the device ==========================================
const LOOK_LINES = [
  "## Art Direction", "##\u00a0Art\u00a0Direction", "## Art  Direction", "\u3000#\tVisual Style: warm\u2028amber", "1.2.3 Look and Feel", "1 . 2 Art Style", "## art styles", "## ART STYLE :\u3000 x", "###### Visual Identity:", "####### Visual Identity",
  "## Visual direction — kiln: a: b", "### Palette", "# Next", "## Next", "2. Éclairs", "2.Éclairs", "2) \u01c5abc", "2. Éc", "2. Écl", `3. A${"b".repeat(48)}`, `3. A${"b".repeat(49)}`, "４. Gameplay", "3. a lower title", "3. The Title: x",
  "Monochr", "Monochro", "1 row\n2 rows\nplain", "1 row\nplain", `1 ${"r".repeat(57)}`, `1 ${"r".repeat(58)}`, "- - -", "- -", "=== ===", "| | |", "|", "~~~\u00a0~", "\ud83d\ude00\ud83d", "\ud83d".repeat(1999) + "😀 art", "p".repeat(3999), "p".repeat(4000), "", "\ufeff", "  ",
  "ONE TWO THREE FOUR FIVE ART", "ONE TWO THREE FOUR FIVE SIX ART", "ONE ART!", "ART?no", "Line art. Line-art! lineart", "ART\u212a", "\u017ftyle and more", "a style", "É ART", "Color.Colour. pixel\nart", "smart arts-and", "the painted\u0301 sea",
];
const lookDocument = () => many(9, () => pick(LOOK_LINES)).join(pick(["\n", "\n", "\r\n", "\n\n"]));
for (let i = 0; i < times(150); i++) {
  const text = lookDocument();
  record.case(`view look ${i}`, "look", [text], () => plainSorted(extractLookDescription(text)));
  record.case(`view art ${i}`, "art", [null, text], () => plainSorted(artDirectionText(undefined, text)));
}
["MATCH: yes\ud83d", "MATCH:\u3000NO.", "MATCH:\ufeffyes", "_MATCH: yes", "éMATCH: yes", "MATCH: yeſ", "MATCH: noé", "MATCH : no", "MATCH: no_", "MATCH: maybe MATCH: no"].forEach((t, i) => record.case(`view match ${i}`, "match", [t], () => plain(parseMatchLine(t))));
["a.JPG ", "a.jpg\u2028", "a.JPE", ".jpeg", "a.jpEg"].forEach((p, i) => record.case(`view media ${i}`, "media", [p, i % 2 ? [] : null], () => frameMediaType(p, i % 2 ? new Uint8Array() : undefined)));
for (const [i, bounces] of [0, -0, Number.NaN, -1, Infinity, 0.5].entries()) {
  const r = { status: "checked", detail: "\ud83d", matches: i % 2 === 0 } as const;
  record.case(`view acceptance ${i}`, "acceptance", [r, { truncated: true }, { unresolved: true, bounces }], () => plainSorted(visualAcceptance(r, { truncated: true }, { unresolved: true, bounces })));
}

const TARGETS = ["ANDROID", "Android ", "iPhone", "iOS", "İOS", "ios-simulator", "tvOS", "\u212aindle", "StandaloneWindows64", "/b/x.APK", "/b/x.apk/", "/b/x.ipa", "/b/x.app/", "/b/ios/x", ""];
const DESIGNS = ["Ships on Android and iOS.", "iOS ve Android için bir oyun.", "Ein Spiel für Handys und Tablets.", "Un juego para móviles.", "Un jeu pour mobiles et tablettes.", "Ships on Windows; no mobile version.", "\ud83d mobile game", "ANDROID"];
for (let i = 0; i < times(80); i++) {
  const gdd = pick(DESIGNS);
  const one = () => ({ ...(chance(4) ? {} : { target: pick(TARGETS) }), artifactPath: pick(TARGETS), ...(chance(2) ? { iosSdk: pick(["simulator", "simulator ", ""]) } : {}) });
  const build = { ran: !chance(6), ok: !chance(6), ...one(), ...(chance(2) ? { artifacts: many(4, one) } : {}), ...(chance(2) ? { phoneBuild: { platform: pick(["android", "ios"]), outcome: "built" } } : {}) };
  record.case(`view artifacts ${i}`, "artifacts", [gdd, build], () => plainSorted(deviceArtifactsOf(gdd, build as never)));
  const runs = many(3, () => ({
    platform: pick(["android", "ios"] as const), artifactPath: pick(TARGETS), status: pick(["ran", "defect", "defect", "unverified", "not-tried"] as const), detail: pick(["", `${"d".repeat(130 + int(60))}😀😀😀`, "\ud83d"]),
    ...(chance(2) ? { target: pick(["", "\ud83d"]) } : {}), ...(chance(2) ? { watchedSeconds: pick([-0, 1e-7, 1e21, 0.1]) } : {}), ...(chance(3) ? { screenshot: "" } : {}), ...(chance(3) ? { note: pick(["", "n."]) } : {}),
    ...(chance(2) ? { lines: many(2, () => pick(["", "l\ud83d"])) } : {}), ...(chance(3) ? { chosenPlatform: true as const } : {}), ...(chance(2) ? { simulatorSdk: true as const } : {}),
  }));
  const asked = pick(TARGETS);
  record.case(`view report ${i}`, "report", [gdd, runs, asked], () => plainSorted({ lines: deviceReportLines(gdd, runs), proofs: deviceProofs(runs), clause: deviceDefectClause(runs), answers: deviceStageAnswers(runs, asked) }));
}
[["\u0085a\u009fb", 9], ["\u001f\u3000 a", 3], ["a\ud83d", 2], ["😀", 1], ["password=invented-value\u0000x", 40], ["a\u0000\u0001\u0000b\u007f", 300]].forEach(([t, max], i) => record.case(`view one line ${i}`, "one-line", [t, max], () => oneLine(t as string, max as number)));

/** The producer's verdict with values no producer should write, as text so that JSON's own corners reach the reader. */
const VALUES = ["true", "false", "null", "1", "-0", "1e400", "1e21", "1e-7", "\"simulator\"", "\"\"", "[]", "[[1,[null]],{}]", "{}", "{\"toString\":1}", "{\"toString\":1,\"valueOf\":2}", "{\"toString\":null}", "\"\\ud83d\"", "[{\"toString\":1,\"valueOf\":1}]", "{\"length\":2}", "\"a\\u0000b\""];
const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-check-")));
mkdirSync(join(root, "project/Recordings"), { recursive: true });
writeFileSync(join(root, "project/shot \u00fc.png"), "x");
const mask = (value: unknown) => JSON.parse(JSON.stringify(value ?? null).split(root).join("<root>")) as unknown;
for (let i = 0; i < times(150); i++) {
  const odd = (usual: string, odds = 3) => (chance(odds) ? pick(VALUES) : usual);
  const fields = [
    `"installed":${odd("true", 12)}`, `"launched":${odd("true", 12)}`, `"ok":${odd("true")}`, `"stillRunning":${odd("true")}`, `"crashLines":${odd("[]")}`, `"exceptionLines":${pick(["[]", "[]", "[\" \",\"\\u3000\",7,\"e\"]"])}`,
    `"reasons":${odd("[\"r1\",\"\\ufeff\",\" r2 \"]")}`, `"watchSeconds":${odd("30")}`, `"screenshotPath":${pick(["\"<root>/project/shot \u00fc.png\"", "\"<root>/project\"", "\"<root>/project/../project/shot \u00fc.png\"", "\"\"", "\"\\u0000\"", "[]"])}`,
    `"target":${chance(4) ? pick(VALUES) : `{"kind":${odd("\"simulator\"")},"name":${odd("\"n\"")},"id":${odd("\"i\"")}}`}`,
  ];
  if (chance(6)) fields.push("\"installed\":true", "\"launched\":true");
  const block = `\`\`\`json${pick(["\n", "\r\n", "\u3000\n", "\n\n  "])}{${fields.join(pick([",", ",\n", ",\u00a0"].slice(0, chance(9) ? 3 : 2)))}}${pick(["\n", "\r\n"])}\`\`\``;
  const content = pick(["", "", "Error: x\n", "```json\n{\"installed\":true}\n```\n", "```JSON\n{}\n```"]) + block;
  const chosen = chance(3) ? { chosenPlatform: true } : {};
  const input = {
    files: { files: [{ path: "project/shot \u00fc.png", at: 1_750_000_000_000 }] }, namesADevice: false, artifacts: [{ platform: pick(["ios", "android"]), artifactPath: "/b/\ud83d", ...chosen }], answers: [{ content, ...(chance(4) ? { note: "\ud83d" } : {}) }, { content }], source: null,
    decisions: [chance(3) ? { admitted: false, refusal: pick(["ARTIFACT_MISMATCH", "SOURCE_DIRTY"]), detail: "\ud83d" } : { admitted: true, payload: { ok: true, stillRunning: true } }, null], ticketFails: null,
  };
  const events: unknown[] = [];
  let installs = 0;
  await record.caseAsync(`view stage ${i}`, "stage", [input], async () => {
    const runs = await runDeviceStage({
      projectRoot: join(root, "project"), artifacts: input.artifacts as never,
      installer: {
        namesADevice: false,
        install: async (projectRoot: string, artifactPath: string, platform: string, runId: string) => {
          events.push(["install", projectRoot, artifactPath, platform, runId]);
          const a = input.answers[installs++]!;
          return { ...a, content: a.content.split("<root>").join(root) };
        },
      } as never,
      ticketed: async (binding, work, onDecision) => {
        events.push(["ticket", plain(binding)]);
        const got = await work("run-0");
        events.push(["ran", null]);
        const d = input.decisions[0]!;
        onDecision(("payload" in d ? { admitted: true, recordSha256: "a", record: { payload: d.payload } } : d) as never);
        return got.value;
      },
    });
    return plainSorted(mask({ runs, events }));
  });
}
rmSync(root, { recursive: true, force: true });
record.write();

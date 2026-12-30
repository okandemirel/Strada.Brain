// Records campaign-intake.ts, campaign-attached-design.ts and campaign-caption.ts on a table of
// invented messages: the fixed shapes, the messages of the original's own tests, and seeded
// recombinations. SB_SEED draws held-out inputs.
import { readFileSync } from "node:fs";
import ts from "typescript";
import {
  detectCampaignIntent, documentWords, inlineDesignIn, isNeverTheDesign, isSupportDocument,
  nameSaysDesign, proseOf, speaksOfTheGdd, turnedAway, wholeGameRequest, withoutMarkup, alsoOffered,
} from "../../../../src/campaign/campaign-intake.js";
import { captionForm } from "../../../../src/campaign/campaign-caption.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-campaign/W9-CAM1 (intake)");
const rand = random(Number(process.env.SB_SEED ?? 9101));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const chance = (p: number) => rand() < p;

const OPENERS = ["", "", "", "Hey, ", "Please ", "Can you ", "Could you please ", "I want you to ", "I'd like you to ", "Let's ", "Should ", "Don't ", "Do not ", "When I ", "If we ", "I tried to ", "I was wondering if you could ", "Is it possible to ", "What I want is to ", "Can we ", "Help me ", "My friend will ", "Why does it fail to ", "We never ", "Stop! Don't ", "Ok, now "];
const VERBS = ["build", "make", "develop", "implement", "create", "finish", "Build", "MAKE"];
const OBJECTS = ["this game", "the game", "a game", "my game", "the GDD", "the game design document", "it", "this"];
const PREPS = [" from ", " in ", " per ", " using ", " following ", " with ", ": ", " (", " based on ", " described in ", " ", " from the GDD at ", " the design in ", " according to ", " as specified in ", " — ", " "];
const PATHS = [
  "docs/Foo_GDD.md", "docs/art-style.md", "docs/README.md", "docs/BUILD.md", "docs/changelog.md", "docs/My Game GDD.md", "\"docs/My Game GDD.md\"",
  "/home/u/x.md", "C:\\g\\design.txt", "~/d/GDD.pdf", "Oyun_Tasarımı.md", "Quill Moor GDD.md", "Foo_GDD (1).md", "Foo_GDD (final copy).md",
  "http://example.com/GDD.md", "https://example.com/a/b?x=1.", "file:///tmp/Lantern_GDD.pdf", "docs/Foo_GDD", "FooGDD", "Foo_GDD.html", "Foo#GDD.md",
  "my_gdd_parser.ts", "gdd_schema.json", "design.md", "hud-design.md", "design_system.md", "Game_Design_v2.md", "game-design-notes.md",
  "[Foo_GDD.md](docs/Foo_GDD.md)", "**docs/Foo_GDD.md**", "`docs/x.md`", "“docs/Quill Moor.md”", "Rigddon.md", "GDDR6", "gdd.xlsx",
  "docs/Quill+Moor_GDD.md", "Yılbaşı_GDD.docx", "data.csv", "deck-building.md", "city-builder.md", "GDD.md", "docs/perf.md", "docs/android-signing.md",
  "docs/licence.txt", "docs/Old_GDD.md", "docs/New_GDD.md", "docs/menu.md", "Lantern_GDD.txt", "notes.txt", "gdd", "GDD", "the GDD", "GDD/TDD", "GDD-driven",
  "\"D:\\art\\My Plan.docx\"", "İskele_GDD.md", "docs/Tasarım.md", "x.MD", "docs/a.b.c.md", "docs/😀_GDD.md", "Foo_GDD[v2].md",
];
const SUFFIXES = [
  "", "", "", ".", "?", "!", ")", " faster", " further", " fails on Android", " crashes", " now please", ", it crashes on start",
  " and send me the APK", " (it has the mechanics)", " is the design I wrote", " is outdated", ", okay?", " for android", " from scratch",
  " end to end", " and docs/Other_GDD.md", ", docs/b.md and docs/c.md", " but don't build it yet", " — not docs/Old.md", ". Ignore the attached notes",
  ", the design is in docs/menu.md", " doesn't exist yet", " has not been written", " was deleted", " is missing", " in mind", " to make it better",
  " — the editor freezes", ". The build does not run.", " mı?", " #combat", "'s levels", " as a tone reference", " first", " changes in the HUD",
  " tooling first", " harder", " run faster", ", then fix it", "; it won't start",
];
const TR_PARTS = [
  "GDD'deki oyunu yap", "Oyunu {p}'ye göre yap", "{p}'deki oyunu yap", "Bu oyunu yap: {p}", "{p} dosyasındaki oyunu geliştir",
  "{p} oyununu baştan sona yap", "Oyunu {p}'den yap", "{p} ile oyunu yap", "{p}'yi kullanarak oyunu yap", "Oyunu sıfırdan yapar mısın",
  "Oyunu {p} dosyasına göre geliştir", "Şu oyunu yapar mısın: {p}", "{p} göre oyunu yap", "GDD'siz oyun yap", "GDD'yi unut, oyunu yap: {p}",
  "GDD henüz yazılmadı ama oyunu yap", "{p}'yi kullanma, GDD'deki oyunu yap", "{p} yerine {q} oyununu yap", "tasarım {p}, oyunu yap", "oyunu yapma, {p}",
  "oyunu yapalım: {p}", "oyunu yapsana", "GDD'yi hayata geçir", "GDD'yi uygula", "GDD'yi kodla ({p})", "{p}'deki oyunu yap, daha hızlı olsun",
  "Bu oyunu yap: {p} kare düşüşlerini anlatıyor, düzelt", "oyunu yapılandır", "oyun yapısı hakkında", "oyun yazılımı yaz", "Oyunu yapın",
  "oyunu yapıver", "oyunu yazar mısınız", "oyunu geliştirin", "oyunu kodlayın", "oyunu inşa edin", "oyunu yapmak istiyorum", "oyunu yapmanı istiyorum",
  "{p} dosyasına göre oyunu geliştir misin", "Oyunu {p}'ye göre yap, {q}'ye de bak", "{p} ve {q} oyununu yap", "GDD: {p}. Oyunu yap",
  "Oyun yap: {p}", "bir oyun yap: {p} olsun", "Oyunu yapar mısın?", "{p}'yi oku", "{p}'yi baştan sona oku", "README.md'yi baştan sona oku",
  "{p}'deki notlara göre oyunu geliştir", "{p} belgesinden oyunu geliştir", "{p} içindeki oyunu yap", "Oyunu {p}'ye göre yapılandır",
];
const IDEAS = [
  "a lighthouse keeper's ledger, one storm each night and one ship to guide home before dawn",
  "köyün hekimi her gece gelen hastaları iyileştiriyor ve ilaç satıyor, her mevsim yeni bir bitki açılıyor",
  "a roguelike deck-builder about time-traveling chefs, with daily runs and boss fights every ten floors",
  "uçan domuzlar, renkli bloklar ve her seviyede kurtarılacak bir sürü var",
];
const IDEA_OPEN = ["Build this game: ", "Make a game where ", "From scratch, a small game about ", "Bir oyun yap: ", "Şu oyunu yap: ", "Sıfırdan bir bahçe oyunu istiyorum: ", "Make a game like ", "I don't have a GDD, but build a game where ", "GDD: ", "Build the game. GDD: ", "Bu oyunu yap: "];
const NOISE = ["😀", "İ", "ı", "\n", "\n\n", "  ", " — ", " - ", ",", ";", ":", "(", ")", "**", "\"", "'", "’", "`", "\ud800", "\udc00", "\u00a0", "\u2028", "[", "]", "/", "?", ".", "...", "!"];

const msg = (text: string, attachments?: unknown) => ({ chatId: "c", channelType: "cli", userId: "u1", text, timestamp: new Date(0), ...(attachments ? { attachments } : {}) });
const toNode = (a: { type: string; name: string; data?: string; b64?: string }) =>
  ({ type: a.type, name: a.name, ...(a.data !== undefined ? { data: Buffer.from(a.data, "utf8") } : {}), ...(a.b64 !== undefined ? { data: Buffer.from(a.b64, "base64") } : {}) });

let n = 0;
const intent = (text: string, attachments?: Array<Parameters<typeof toNode>[0]>) =>
  record.case(`intent ${n++}`, "intent", attachments ? { text, attachments } : { text }, () => detectCampaignIntent(msg(text, attachments?.map(toNode)) as never));
const probe = (text: string) =>
  record.case(`probe ${n++}`, "probe", { text }, () => {
    const plain = withoutMarkup(text);
    const prose = proseOf(plain);
    return {
      plain, prose,
      gdd: speaksOfTheGdd(prose),
      request: wholeGameRequest(prose) ?? "none",
      inline: inlineDesignIn(text) ?? "none",
    };
  });
const form = (text: string, name: string) => record.case(`caption ${n++}`, "caption", { text, name }, () => captionForm(text, name));
const names = (path: string) =>
  record.case(`names ${n++}`, "names", { path }, () => ({ says: nameSaysDesign(path), never: isNeverTheDesign(path), support: isSupportDocument(path), words: documentWords(path) }));

// ---- the messages of the original's own tests ------------------------------------------------------
const literals = new Set<string>();
for (const file of ["campaign-intake", "campaign-intake-request", "campaign-attached-design", "campaign-attached-design-many"]) {
  const source = ts.createSourceFile(file, readFileSync(`src/campaign/${file}.test.ts`, "utf8"), ts.ScriptTarget.Latest, true);
  const walk = (node: ts.Node): void => {
    if ((ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) && !ts.isImportDeclaration(node.parent) && node.text.length >= 3 && node.text.length < 2000) literals.add(node.text);
    ts.forEachChild(node, walk);
  };
  walk(source);
}
for (const text of literals) intent(text);
const own = [...literals];

// ---- built messages --------------------------------------------------------------------------------
const fill = (template: string) => template.replace("{p}", () => pick(PATHS)).replace("{q}", () => pick(PATHS));
const english = () => `${pick(OPENERS)}${pick(VERBS)} ${pick(OBJECTS)}${pick(PREPS)}${chance(0.85) ? pick(PATHS) : ""}${pick(SUFFIXES)}`;
const turkish = () => `${chance(0.2) ? pick(["Lütfen ", "Hadi ", "Bunu sonra: ", "Sakın "]) : ""}${fill(pick(TR_PARTS))}${chance(0.4) ? pick(SUFFIXES) : ""}`;
const idea = () => `${pick(IDEA_OPEN)}${pick(IDEAS)}${chance(0.3) ? pick(SUFFIXES) : ""}${chance(0.2) ? ` ${pick(PATHS)}` : ""}`;
const several = () => `${pick(OPENERS)}build the game ${pick(["from", "in", "per"])} ${pick(PATHS)}${pick([" and ", ", ", " ve ", " & ", " + ", ". See ", " — also "])}${pick(PATHS)}${chance(0.5) ? `${pick([" and ", ", ", " or "])}${pick(PATHS)}` : ""}${pick(SUFFIXES)}`;
const around = () => `${pick([...PATHS, "notes"])}${pick([": ", " — ", " - ", " : ", ", "])}${pick(["build this game", "build the game from it", "build the game", "implement the GDD", "Build this game now please."])}${chance(0.4) ? pick(SUFFIXES) : ""}`;
const spliced = () => {
  let text = pick([english, turkish, idea, several, around])();
  const other = pick([english, turkish, () => pick(own)])();
  if (chance(0.6)) text = `${text}${pick([". ", "\n", " and ", ", ", " — ", " ", "? ", "! ", "; "])}${other}`;
  const times = int(4);
  for (let i = 0; i < times; i++) {
    const at = int(text.length + 1);
    text = chance(0.7) ? text.slice(0, at) + pick(NOISE) + text.slice(at) : text.slice(0, at) + text.slice(at + 1 + int(3));
  }
  return text;
};
for (let i = 0; i < 500; i++) intent(english());
for (let i = 0; i < 500; i++) intent(turkish());
for (let i = 0; i < 200; i++) intent(idea());
for (let i = 0; i < 250; i++) intent(several());
for (let i = 0; i < 150; i++) intent(around());
for (let i = 0; i < 500; i++) intent(spliced());
// Long messages: past the reading window.
for (let i = 0; i < 12; i++) {
  const filler = `${pick(["see ", "word ", "Quill ", "docs ", "x, "])}`.repeat(30 + int(120));
  intent(`${filler}${pick(PATHS)} ${filler}${english()} ${filler}`);
  intent(`${filler}${turkish()}`);
}
for (let i = 0; i < 250; i++) probe(chance(0.5) ? spliced() : pick([english, turkish, several, around])());
for (const path of PATHS) names(path);
for (const path of ["", ".md", "a_b-c d9.txt", "StyleGuide.md", "releaseNotes.md", "CI.md", "ci.txt", "Read_Me.md", "OyunTasarimiBelgesi.md", "oyun tasarım dokümanı v3.pdf"]) names(path);
record.case("also offered none", "also", { how: "named", others: [] }, () => alsoOffered("named", []));
record.case("also offered many", "also", { how: "attached", others: ["a", "b", "c", "d", "e", "f", "g"] }, () => alsoOffered("attached", ["a", "b", "c", "d", "e", "f", "g"]));
for (let i = 0; i < 60; i++) {
  const text = turkish() + " " + english();
  const at = int(text.length);
  const end = at + int(text.length - at + 1);
  const theGdd = chance(0.5);
  record.case(`away ${n++}`, "away", { text, at, end, theGdd }, () => turnedAway(text, { at, end }, theGdd));
}

// ---- attachments -----------------------------------------------------------------------------------
const DESIGN = "One storm each night, one ship to guide home. ".repeat(6);
const PDF_TEXT = `%PDF-1.4\n1 0 obj\nstream\nBT (${"The lamp turns once a minute. ".repeat(9)}) Tj ET\nendstream\n%%EOF\n`;
const FILES = ["Lantern_GDD.txt", "notes.txt", "art-style.md", "README.md", "BUILD.md", "design.pdf", "oyun tasarımı.docx", "meeting notes.md", "quarry.txt", "log.output.log", "spec.rtf", "data.csv", "Foo GDD (1).md", "İskele_GDD.md", "profile.txt", "gdd.odt", "the game.txt", "plan", ".md"];
const CONTENTS = [
  () => ({ data: DESIGN }), () => ({ data: DESIGN }), () => ({ data: "short" }), () => ({ data: "" }),
  () => ({ b64: Buffer.from(PDF_TEXT, "latin1").toString("base64") }), () => ({ b64: Buffer.from("%PDF-1.4\n%%EOF\n").toString("base64") }),
  () => ({ data: `{\\rtf1 ${"The lamp turns once a minute. ".repeat(9)}\\par}` }), () => ({}),
];
const file = () => ({ type: pick(["document", "document", "document", "file", "image"]), name: pick(FILES), ...pick(CONTENTS)() });
const CAPTIONS = [
  "", "(file attachment)", "(dosya eki)", "here is the GDD", "işte gdd", "Here's the design doc, thanks", "Build the game from this", "Implement this", "build this",
  "Make this into a finished game", "fix the typos", "proofread it", "summarize this please", "şunu özetle", "bunu düzeltir misin", "what is the win condition?",
  "Develop this end to end, test it and install it on my phone", "don't build it yet", "Don't build it from this yet", "ignore the attached notes",
  "notes.txt'yi dikkate alma, oyunu yap", "GDD'yi geliştir", "develop the GDD", "build this?", "can you build this?", "geliştirip test edip cihaza kur",
  "bunu geliştir", "oyunu yap", "Oyunu yapar mısın?", "I've attached the GDD, build it", "ekte GDD var, yap", "I want this built", "turn this into a playable game",
  "hataları düzelt", "test it and install it", "please build the game and fix any bugs", "kontrol eder misin", "oku", "okur musun", "Don't forget the attachment, build it",
  "do not skip anything in the notes, build the game", "ignore the quarry levels", "skip quarry.txt and build the game in the GDD", "notes is outdated, build the game",
  "The frame rate drops, see attached", "Add end-to-end tests for this", "Make the game run faster", "go ahead and build it", "build it, test it, then install it on my device",
];
const attachmentCaption = () => {
  if (chance(0.2)) return pick(own);
  if (chance(0.25)) return `${pick(CAPTIONS)}${pick([". ", ", ", " and ", "\n"])}${pick(CAPTIONS)}`;
  if (chance(0.2)) return pick([english, turkish])();
  return pick(CAPTIONS);
};
for (let i = 0; i < 700; i++) {
  const count = chance(0.65) ? 1 : 1 + int(3);
  intent(attachmentCaption(), Array.from({ length: count }, file));
}
for (const caption of CAPTIONS) for (const name of ["Lantern_GDD.txt", "notes.txt"]) intent(caption, [{ type: "document", name, data: DESIGN }]);
for (const caption of CAPTIONS) form(caption, pick(FILES));
for (let i = 0; i < 400; i++) form(attachmentCaption(), pick(FILES));
for (let i = 0; i < 200; i++) form(spliced(), pick(FILES));

record.write();

// Records the original of campaign/requirement-identity.ts at its public surface. SB_SEED draws
// held-out inputs.
import {
  contentFingerprint, contentTokens, decodeIdentities, decodeRequirement, encodeRequirement, identifyRequirements,
  IRREGULAR_STEMS, measuredContent, mintRequirementId, normalizeWording, reconcileRequirements, requirementText,
  requirementTexts, stemWord, subjectFingerprint, wordingFingerprint, type RequirementIdentity,
} from "../../../../src/campaign/requirement-identity.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC1/requirement-identity");
const rand = random(Number(process.env.SB_SEED ?? 6101));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));

const words = [
  "Save", "saving", "saves", "progress", "progresses", "levels", "level", "13", "12", "4,500", "4.500", "2.5", "1,23", "12.000,5", "-10", "+10", "~60", "≈60", "fps", "60+", "10-20", "<=", ">=", "==", "!=", "≤", "≥", "≠", "<", ">", "=", "+", "-", "×", "÷", "%", "°", "$", "€5", "£", "¥",
  "the", "The", "a", "must", "should", "is", "not", "never", "cannot", "don't", "isn't", "no", "without", "AI", "UI", "2D", "WebGL2", "HDRP", "v1", "Ch2", "SaveSystem", "camelCaseXML", "iOS", "restarts", "boxes", "houses", "classes", "buses", "ties", "es", "ed", "ing", "s", "ss", "sses", "ies", "aes", "ves", "crises", "indices", "axes", "children", "women", "constructor", "Constructor", "toString", "valueOf", "hasOwnProperty",
  "Shop:", "Boss:", "absent", "missing", "not implemented", "nothing implemented it", "no milestone implemented it", "attempt 2", "(round 3 of 5)", "try #1", "retry 4/5", "pass", "iteration 9", "—", "–", "…", ".", ",", ":", ";", "!", "?", "*", "**", "_", "`", ">", "•", "·", "~~", "1.", "3)", "-5", "- ", "“quoted”", "‘s", "″", "′", "‐", "−",
  "İstanbul", "IŞIK", "ığdır", "ΟΔΟΣ", "ẞ", "Ǆ", "ﬁle", "Ⅻ", "①", "½", "²", "ｆｕｌｌ", "１２", "٣", "😀", "𝔄𝔟", "𐐀", "\u1C89", "\uA7CB", "\u{10D50}", "\uA7CE", "\u{16EA0}", "é", "e\u0301", "\u00a0", "\u2028", "\ufeff", "\u200b", "⟦", "⟧", "rid:x", "|",
];
const sentence = (most = 10) => some(words, most).join(pick([" ", " ", " ", "", "  ", "\n", "-"]));
const fixed = [
  "", " ", "???", "—", "TBD", ":", ": absent", "a: b: c", "Shop: absent", "Shop: absent, attempt 3", "- **Save  Progress.**", "3. Save progress", "4.500 coins", "-10 gravity", "- 10 levels", "1. 2. x", "> `x`", "The constructor must run", "constructor", "Boss fight (round 2)", "x — try 3 / 4", "Score < 10", "XMLParser ReadsÉcole", "a ⟦rid:q⟧", "a ⟦rid:q⟧ b", "⟦rid:⟧", "x ⟦nope⟧",
];
const texts = [...(process.env.SB_SEED ? [] : fixed), ...Array.from({ length: 450 }, () => sentence())];

const stems = [...Object.keys(IRREGULAR_STEMS), ...words.map((w) => w.toLowerCase()), "constructor", "__proto__", "toString", "valueOf", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString", "__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__", "prototype", "😀s", "x𝔄s", "𐐨𐐨s", "😀es", "😀ies", "é😀s", "😀as"];
for (let i = 0; i < 300; i++) stems.push(pick(["", "a", "s", "h", "c", "x", "z", "e", "i", "d", "y", "ss", "😀"]) + some(["s", "e", "i", "d", "n", "g", "h", "c", "x", "y", "z", "o", "𝔄"], 3).join("") + pick(["", "ies", "sses", "ss", "ing", "ed", "es", "s", "e", "ches", "shes", "xes", "zes", "ses"]));
[...new Set(stems)].forEach((w, i) => record.case(`stem-${i}`, "stem", [w], () => String(stemWord(w))));

texts.forEach((t, i) => {
  record.case(`text-${i}`, "text", [t], () => ({
    normal: normalizeWording(t),
    tokens: contentTokens(t).map(String),
    wording: wordingFingerprint(t),
    content: contentFingerprint(t),
    subject: subjectFingerprint(t) ?? null,
    shown: requirementText(t),
  }));
});
[1, 2, 0, -1, 2.9, 999, 1000, 12345, 1e21, 1.5e22, 0.5, NaN, Infinity, -Infinity, -0].forEach((n, i) => {
  const t = sentence();
  record.case(`mint-${i}`, "mint", [t, n], () => mintRequirementId(t, n));
});

// ---- the persisted string ------------------------------------------------------------------------
const values = ["", "x", "req-001-abc", "1", "0", "4", "4.5", "1e3", "0x10", "Infinity", "NaN", "-2", " ", "a,b", ",", "a@b", "@3", "abc@", "abc@7@9", "😀", "⟧", "a:b"];
const keys = ["rid", "lin", "gdd", "sup", "carry", "tree", "reopen", "other", ""];
const tail = () => `⟦rid:${pick(values)} ${some([0], 6).map(() => `${pick(keys)}${pick([":", ":", ""])}${pick(values)}`).join(pick([" ", "  ", "\t"]))}⟧`;
for (let i = 0; i < 300; i++) {
  const encoded = `${sentence(4)}${pick([" ", "", "  "])}${tail()}${pick(["", " ", "\n", " x", " ⟦rid:z⟧"])}`;
  record.case(`decode-${i}`, "decode", [encoded], () => decodeRequirement(encoded));
}
const identity = (): RequirementIdentity => {
  const out: Record<string, unknown> = { id: pick(["req-001-a", "req-002-b", "i", ""]), text: sentence(5), lineage: pick(["req-001-a", "l", ""]) };
  const maybe = (key: string, list: readonly unknown[]) => { if (int(2)) out[key] = pick(list); };
  maybe("gddSha256", ["", "abc", "1".repeat(64)]);
  maybe("gddRevision", [0, 1, 7, 2.5, -1, 1e21, NaN]);
  maybe("supersedes", [[], ["a"], ["a", "b"]]);
  maybe("evidenceCarried", [true, false]);
  maybe("carriedAtRevision", ["", "f".repeat(40)]);
  maybe("reopened", [true, false]);
  return out as unknown as RequirementIdentity;
};
for (let i = 0; i < 200; i++) {
  const one = identity();
  record.case(`encode-${i}`, "encode", [one], () => encodeRequirement(one));
}
for (let i = 0; i < 40; i++) {
  const list = some([0], 4).map(() => (int(2) ? sentence(4) : encodeRequirement(identity())));
  record.case(`list-${i}`, "list", [list], () => ({ identities: decodeIdentities(list), texts: requirementTexts(list) }));
}

// ---- reconciliation ------------------------------------------------------------------------------
const asks = [
  "Shop: absent", "shop", "The shop", "A shop", "Shop: the UI shell exists but nothing sells", "Save progress across restarts: absent", "Saving progress across restarts", "- **Saving progress across restarts.**", "Level count: 13 levels", "Level count: 20 levels", "13 levels", "Storm boss spawns in the final wave: absent", "The storm boss must spawn during the final wave of the last level", "Storm boss wave", "Boss Alpha: absent", "Boss Beta: absent", "Enable AI", "Enable UI", "???", "—", "Score < 10", "Score > 10", "The constructor runs the constructor", "constructor must run", "",
];
const ask = () => (int(5) === 0 ? sentence(6) : pick(asks));
for (let i = 0; i < 300; i++) {
  const first = reconcileRequirements({ texts: some([0], 5).map(ask), ...(int(2) ? { gdd: { sha256: "a".repeat(64), revision: 1 } } : {}) }).identities;
  const previous = first.map((p) => (int(6) === 0 ? { ...p, id: first[0]!.id } : p));
  const input = {
    previous,
    texts: some([0], 6).map(() => (int(3) === 0 && previous.length ? encodeRequirement(pick(previous)) : ask())),
    ...pick<object>([{}, { gdd: {} }, { gdd: { sha256: "" } }, { gdd: { revision: 2 } }, { gdd: { sha256: "b".repeat(64), revision: 2 } }]),
    proven: previous.filter(() => int(2) === 0).map((p) => p.id),
    ...pick<object>([{}, { provenAtRevision: "" }, { provenAtRevision: "9".repeat(40) }]),
  };
  record.case(`reconcile-${i}`, "reconcile", [input], () => identifyRequirements({ ...input, proven: new Set(input.proven) }));
}

// ---- measured lines ------------------------------------------------------------------------------
const lines = [
  "landed:", "  Shipped Tree:", "document numbers:", "committed", "Committed 3 file(s) as `abc123`", "as", "`", "file(s)", "and 4 more", "Assets/", "Packages/", "ProjectSettings/", "Scripts/", "Scenes/", "Level Editor/", "Editor/", "My Art/", "Art/", "SaveSystem.cs", "Main.unity", ".png", ".JPEG", ".json", ".md", ".cs", ".csv", "Hero", "x.y@z-", ",", ";", ":", "\"", "\n", " ", "Assets/Scripts/Editor/", "é", "😀", "12", "Resources.prefab",
];
for (let i = 0; i < 350; i++) {
  const fact = some(lines, 12).join(pick(["", "", " "]));
  record.case(`measured-${i}`, "measured", [fact], () => measuredContent(fact));
}
record.write();

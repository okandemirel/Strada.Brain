// Records the originals of comparison-reader, level-count, gdd-platform, gdd-claims and gdd-scope at
// their public surface. Every document is invented. SB_SEED draws held-out inputs.
import { readBound } from "../../../../src/campaign/comparison-reader.js";
import {
  DURATION_LABEL_RE, assessNumericClaims, bootClauseAsksBeyondServices, claimsRefusal, describeClaims,
  documentRequiresAnOutcome, extractActionBudget, extractNumericClaims, extractSessionAllowanceSeconds,
  finishedSessionIndices, isMandatoryFloor, sessionsSharedContent,
} from "../../../../src/campaign/gdd-claims.js";
import {
  artifactIsForeign, asksForMobile, buildSatisfiesTarget, frameRateAnswersPlatform, gddPlatform, hostTarget,
  opensWithPlatformName, refusedTargets, targetOfBuild,
} from "../../../../src/campaign/gdd-platform.js";
import {
  TRIVIAL_HEADING_RE, WORK_DEMAND_RE, entryScreenInDocument, extractHeadings, headingClaimedBy, measureGddScope,
  normalizeHeading, parseHeadingLine, sectionAsksForWork, uncoveredSections,
} from "../../../../src/campaign/gdd-scope.js";
import { MINOR_UNIT_RE, countsASubset, countsWhatOneHolds, gameLevelCount } from "../../../../src/campaign/level-count.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-acceptance/W6-ACC1 (claims)");
const seed = Number(process.env.SB_SEED ?? 6101);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const soup = (words: readonly string[], most: number, join = " ") => some(words, most).join(join);
const maybe = <T>(value: T, odds = 2): T | undefined => (int(odds) === 0 ? undefined : value);
/** What JSON keeps of a result: an absent property and an undefined one read the same. */
const plain = (value: unknown) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const call = (name: string, op: string, input: unknown[], run: () => unknown) => record.case(name, op, input, () => plain(run()));

// ---- words ----------------------------------------------------------------------------------------
const odd = ["😀", "𝔸", "İ", "ı", "\u1c89", "\ua7ce", "é", "ß", "’", "—", "–", "~", "≥", "≤", "<", ">", "=", "(", ")", "%", "\t", "…"];
const num = () => pick(["0", "1", "1.5", "2", "3", "5", "9", "10", "12", "20", "23", "30", "45", "56", "59.94", "60", "90", "120", "144", "240", "300", "599", "601", "1.875", "4,500", "6,250", "100000", "00"]);
const before = ["at least", "at most", "more than", "fewer than", "less than", "under", "over", "below", "above", "exactly", "up to", "within", "minimum", "max.", "min", "not", "never", "no", "cannot", "don't", "drop", "exceed", "en az", "en fazla", "en çok", "asgari", "mindestens", "höchstens", "más de", "moins de", "jusqu'à", "tam", "asla", "a minimum duration of about", ">=", "<=", "=", "≥", "≤", "and", "or", "of", "the", "be", "must", "should", "ever", "without", "avoid", ",", ".", ";"];
const after = ["or more", "or fewer", "or less", "at least", "maximum", "max", "tops", "and above", "or longer", "ve üzeri", "ve altı", "veya daha fazla", "ya da daha az", "nicht überschreiten", "nie unterschreiten", "'ten fazla", "'den az", "dan uzun", "üstünde", "üzerine", "altında", "altına", "altına düşmemeli", "altına satılır", "geçmemeli", "aşamaz", "geçmeli", "aşaması", "olmalı", "olmamalı", "değil", "düşmeden", "kısa olmayan", "and more than 40", "or up to 4", "ise", "ve", "olur ve", "3", "of 5", "fps", "seconds", "levels", "saniye", "dakikadan", "bölüm", "sınır", ".", ",", ";", "asla"];
const platforms = ["Android", "android", "iOS", "ios", "iPhone", "iPad", "WebGL", "web browser", "Windows", "windows", "win64", "macOS", "Mac", "mac", "OSX", "Linux", "SteamOS", "Proton", "proton", "PC", "pc", "Steam", "Google Play", "Play Store", "App Store", "itch.io", "TestFlight"];
const platformWords = ["no", "not", "without", "release", "on", "for", "to", "and", "or", "ve", "için", "sürümü", "Platform:", "Target platforms:", "Targets", "build", "builds", "game", "title", "phone", "tablet", "mobile", "handheld", "devices", "only", "first", "later", "version", "compatibility layer", "emulator", "compatible with", "-compatible", "via", "the", "a", "an", "of", "puzzle", "windows", "stained-glass", "enemies", "beam", "opportunity", "search the room for", "fps", "boot", "desktop", "console", "(", ")", ",", "/", "&", "+", ".", ";", ":", "|", "\n", "\n- ", "\n## ", "\n1. ", "**", "`", "_", "*", "android telefonlar", "Android'de çalışır", "Android: portrait only", "**Platform:**"];

// ---- bounds ---------------------------------------------------------------------------------------
for (let i = 0; i < 700; i++) {
  const b = `${soup([...before, ...odd, "the frame rate", "levels", "it", "drop below"], 6)}${pick([" ", " ", "", " ~"])}`;
  const a = `${pick(["", " ", " ", "'", "’"])}${soup([...after, ...odd], 5)}`;
  call(`bound-${i}`, "bound", [b, a], () => readBound(b, a));
}

// ---- level counts ---------------------------------------------------------------------------------
const holds = ["each", "every", "per", "a", "an", "level", "stage", "match", "round", "has", "contains", "spawns", ",", "and", "but", "while", "the", "full", "game", "we", "there", ".", ";", "in", "demo", "tutorial", "prototype", "vertical slice", "plus", "besides", "5", "levels", "waves", "in each", "per level", "-up"];
for (let i = 0; i < 200; i++) {
  const b = soup(holds, 9);
  const a = ` ${soup(holds, 4)}`;
  call(`holds-${i}`, "holds", [b, a], () => [countsWhatOneHolds(b, a), countsASubset(b, a), MINOR_UNIT_RE.test(b)]);
}
for (let i = 0; i < 60; i++) {
  const counts = Array.from({ length: 1 + int(5) }, () => ({ value: int(6), at: int(20) }));
  const game = some([0, 1, 2, 3, 4, 5], 3);
  const whole = some([0, 1, 2, 3, 4, 5], 3);
  call(`count-${i}`, "count", [counts, game, whole], () => gameLevelCount(counts, new Set(game), new Set(whole)));
}

// ---- platforms ------------------------------------------------------------------------------------
const platformDoc = () => {
  const parts = Array.from({ length: 1 + int(10) }, () => (int(3) === 0 ? pick(platforms) : int(12) === 0 ? pick(odd) : pick(platformWords)));
  return parts.join(pick([" ", " ", " ", ""]));
};
const paths = ["", "Build/Game.app", "Build/Game.app/", "x.apk", "x.AAB", "x.ipa", "a/index.html", "a\\b\\Game.exe", "Game.x86_64", "/p/android-helper/Build/Game.app", "AndroidCompanion.app", "iOSGame.app", "bios.app", "StandaloneOSX", "StandaloneWindows64", "StandaloneLinux64", "Android", "iOS", "WebGL", "linux", "darwin", "win32", "İOS", "Game", "my ios build", "ipad-build"];
for (let i = 0; i < 500; i++) {
  const doc = i % 50 === 0 ? "" : platformDoc();
  call(`platform-${i}`, "platform", [doc], () => ({
    platform: gddPlatform(doc),
    refused: refusedTargets(doc),
    mobile: asksForMobile(doc),
    opens: opensWithPlatformName(doc),
  }));
  const built = maybe(pick(paths), 4);
  const artifact = maybe(pick(paths), 3);
  const wanted = maybe(pick(["android", "ios", "webgl", "windows", "macos", "linux", ""]), 4);
  call(`build-${i}`, "build", [doc, wanted ?? null, built ?? null, artifact ?? null], () => ({
    target: targetOfBuild(artifact),
    satisfies: buildSatisfiesTarget(wanted, built, artifact),
    answers: frameRateAnswersPlatform(gddPlatform(doc), built),
    foreign: artifactIsForeign(artifact, wanted as never),
  }));
}
for (const p of ["darwin", "win32", "linux", "aix", ""]) call(`host-${p}`, "host", [p], () => hostTarget(p));

// ---- claims ---------------------------------------------------------------------------------------
const sentence = () => {
  const b = pick([...before, "", ""]);
  const p = maybe(pick(platforms), 3) ?? "";
  const sep = pick([" ", " ", ""]);
  return pick([
    () => `${p} ${b} ${num()}${pick([" fps", "fps", " frames per second", " FPS"])} ${pick([...after, ""])}`,
    () => `${num()}${pick(["-", "–", " to ", " ile ", " and "])}${num()} fps ${pick(["", "between 30 and 60 fps", "cap"])}`,
    () => `between ${num()} and ${num()} fps on ${p}`,
    () => `${pick(["Stage", "iPhone", "Level", "Android", "version"])} ${num()} - ${num()} fps`,
    () => `${pick(["load", "boot", "startup", "cold start", "time to first frame", "map load", "level load"])} ${pick(["", "to the main menu", "on a mid-range phone", "on a flagship console"])} ${pick(["under", "below", "within", "less than", "at most", "max", "<", "≤", "<="])} ${num()} ${pick(["s", "ms", "seconds", "min", "milliseconds"])}`,
    () => `${pick(["under", "within"])} ${num()} ${pick(["s", "seconds", "ms"])} ${pick(["to load", "to boot", "startup", "first frame", "interactive", "to open a level"])}`,
    () => `${pick(["The game ships", "Ship", "The demo includes", "The tutorial has", "Players complete", "Each level has", "There are", ""])} ${b}${sep}${num()}${pick(["", "+", " or more", " or fewer"])} ${pick(["", "hand-made ", "second ", "boss ", "of the "])}${pick(["levels", "stages", "rounds", "puzzles", "worlds", "chapters", "waves"])} ${pick([...after, "per level", "each", ""])}`,
    () => `${num()} ${pick(["worlds", "chapters", "acts", "zones"])} ${pick(["with", "of", "each with", "holding"])} ${num()} ${pick(["levels", "stages", "waves"])} ${pick(["each", "per world", "in total", "apiece", ""])}`,
    () => `${pick(["Each", "Every", "A", "A typical", "The average", "One"])} ${pick(["level", "session", "round", "match", "run"])} ${pick(["lasts", "takes", "is", "always lasts", "has exactly 3 coins and lasts"])} ${b} ${num()}${pick(["", `-${num()}`, ` to ${num()}`])} ${pick(["s", "seconds", "minutes", "min", "ms"])} ${pick([...after, "", "unskippable timer", "with no mandatory timer"])}`,
    () => `up to ${num()} ${pick(["taps", "moves", "swipes", "drags"])} ${pick(["per", "a", "in each"])} ${pick(["level", "round", "session"])}`,
    () => `${pick(["Round length", "Typical session duration", "Median match time", "level duration"])}${pick([":", " |", "\n", "\n\n\n"])} ${num()}${pick(["", `–${num()}`])} ${pick(["min", "s"])}${pick(["", "; daily 40 min", `; up to ${num()} min with two players`, "\r\n3 s"])}`,
    () => pick(["Endless mode never ends.", "Win condition: clear the board.", "Game over when the hearts run out.", "A sandbox with no win state.", "Kazanma koşulu: tüm kutular.", "Sonsuz mod."]),
    () => `${pick(["Oyun", "Her bölüm", "Tur süresi"])} ${pick(["en az", "en fazla", ""])} ${num()} ${pick(["saniye", "fps", "bölüm", "levels"])} ${pick(after)}`,
  ])();
};
const claimDoc = () =>
  Array.from({ length: 1 + int(int(8) === 0 ? 24 : 5) }, () => sentence() + (int(15) === 0 ? ` ${pick(odd).repeat(1 + int(90))} ${num()} fps` : "")).join(
    pick([". ", "; ", "\n", ".", ";", ", ", " (e.g. desktop) ", "\n\n"]),
  );
const outcomes = ["Won", "Lost", "Ended", "None", "Refused", "", " Won ", undefined];
const playSession = () => ({
  index: pick([1, 1, 2, 3, 4, 0, -1, 1.5, 13, undefined]),
  outcome: pick(outcomes),
  actions: pick([1, 3, 0, 2.5, undefined, 8]),
  seconds: pick([0, 1, 5.25, 30, 30.049999, 31, 45.5, 59.95, 60, 90, 200, -1, undefined]),
  reachedOutcome: pick([true, undefined, false]),
  identityVerified: pick([true, true, true, false, undefined]),
  observedIndex: pick([undefined, undefined, 1, 2, 0]),
  contentFingerprint: pick([undefined, "", "scene-a|3", "scene-b|4", "scene-a|3"]),
});
const perf = () => ({
  medium: pick(["editor-playmode-batch", "player", "player", "editor"]),
  bootSeconds: maybe(pick([0.4, 1.249, 2, 2.005, 3, 8.95, 12]), 4),
  playSeconds: pick([0, 0.05, 20, 30, 45.5, 60, 90, 120]),
  playFrames: pick([0, 90, 1200, 7200]),
  avgFps: maybe(pick([9.96, 25, 30, 30.05, 56, 59.95, 60, 144.4, 1500]), 4),
  worstFrameMs: maybe(pick([4.5, 16.6, 33.5, 250]), 2),
});
const evidence = () => ({
  found: int(8) !== 0,
  ok: pick([true, true, false, undefined]),
  outcome: pick(["Won", "Lost", "None", "", undefined, "Ended"]),
  session: maybe(int(4), 3),
  sessionCount: pick([undefined, 0, 1, 2, 3, 8, 12, 13, 20, 24]),
  sessions: maybe(Array.from({ length: int(5) }, playSession), 4),
  perf: maybe(perf(), 6),
});
const claimKinds = ["fps", "boot_seconds", "level_load_seconds", "session_seconds", "level_count"] as const;
for (let i = 0; i < 700; i++) {
  const doc = claimDoc();
  call(`claims-${i}`, "claims", [doc], () => ({
    extracted: extractNumericClaims(doc),
    budget: extractActionBudget(doc),
    allowance: extractSessionAllowanceSeconds(doc),
    ends: documentRequiresAnOutcome(doc),
  }));
}
for (let i = 0; i < 900; i++) {
  // Claims read from a document, and claims made by hand where no document gives the shape.
  const fromDoc = int(3) === 0;
  const doc = fromDoc ? claimDoc() : "";
  const claims = fromDoc
    ? extractNumericClaims(doc).claims
    : Array.from({ length: 1 + int(3) }, () => ({
        kind: pick(claimKinds),
        comparator: pick(["min", "max", "eq"] as const),
        value: pick([1, 2, 3, 8, 12, 13, 24, 30, 45, 56, 60, 90]),
        text: sentence().slice(0, 140),
      }));
  const playthrough = maybe(evidence(), 8);
  const player = int(2) === 0 ? evidence() : undefined;
  const opts = maybe(
    {
      platform: maybe(gddPlatform(platformDoc()), 3),
      builtTarget: maybe(pick(["StandaloneOSX", "StandaloneWindows64", "Android", "iOS", "StandaloneLinux64", "WebGL", ""]), 3),
      outcomeRequired: pick([true, false, undefined]),
      sessionsPerRun: pick([undefined, undefined, 0, 1, 2, 12, 40]),
      verifiedSessions: maybe(some([1, 2, 3, 4, 5, 6, 0, 1.5], 8), 3),
    },
    4,
  );
  const input = [claims, playthrough ?? null, player ?? null, opts ?? null];
  call(`assess-${i}`, "assess", plain(input), () => {
    const assessments = assessNumericClaims(claims as never, playthrough as never, player as never, opts as never);
    const truncated = i % 7 === 0 ? i % 3 : 0;
    const others = i % 5 === 0 ? [23, 137, 4, 3, 2, 1, 9].slice(0, i % 8) : [];
    return {
      assessments,
      lines: describeClaims(assessments, truncated, others),
      refusal: claimsRefusal(assessments),
      shared: sessionsSharedContent(playthrough?.sessions, [1, 2, 3]),
      finished: finishedSessionIndices(playthrough as never, { outcomeRequired: opts?.outcomeRequired }),
    };
  });
}
// Sessions that share what the runner saw: all, some, two groups, none, empty and astral.
const prints = ["scene-a|3", "scene-a|3", "scene-b|4", "😀|1", "", undefined] as const;
for (let i = 0; i < 160; i++) {
  const total = pick([2, 3, 4, 6]);
  const same = pick(prints);
  const sessions = Array.from({ length: total }, (_, n) => ({
    index: int(8) === 0 ? 1 : n + 1,
    outcome: pick(["Won", "Won", "Won", "None"]),
    actions: pick([1, 5, 5, 0]),
    seconds: 20,
    identityVerified: int(8) !== 0,
    contentFingerprint: int(2) === 0 ? same : pick(prints),
  }));
  const playthrough = { found: true, ok: true, outcome: "Won", sessionCount: pick([total, total, total + 2]), sessions };
  const claims = [{ kind: "level_count" as const, comparator: pick(["eq", "min", "max"] as const), value: pick([total, total, 2]), text: "levels" }];
  const opts = maybe({ outcomeRequired: pick([true, false]), verifiedSessions: some([1, 2, 3, 4], 3) }, 3);
  call(`assess-shared-${i}`, "assess", plain([claims, playthrough, null, opts ?? null]), () => {
    const assessments = assessNumericClaims(claims, playthrough as never, undefined, opts as never);
    return {
      assessments,
      lines: describeClaims(assessments),
      refusal: claimsRefusal(assessments),
      shared: sessionsSharedContent(playthrough.sessions as never, [1, 2, 3]),
      finished: finishedSessionIndices(playthrough as never, { outcomeRequired: opts?.outcomeRequired }),
    };
  });
}
call("assess-none", "assess", [[], null, null, null], () => ({
  assessments: [], lines: describeClaims([]), refusal: claimsRefusal([]), shared: sessionsSharedContent(undefined, []), finished: finishedSessionIndices(undefined),
}));
const bootWords = ["to", "until", "into", "reaching", "before", "the", "a", "its", "main menu", "home", "title", "lobby", "first level", "gameplay", "playable", "appears", "is shown", "is ready", "comes up", "cold start", "cold boot", "from cold", "first launch", "fresh install", "mid-range", "low end", "flagship", "budget", "entry-level", "on a phone", "on the old tablet", "device", "boot", "under 2 s", ".", ";", "MENU", "İ"];
for (let i = 0; i < 200; i++) {
  const text = soup(bootWords, 9);
  const medium = pick(["player", "editor play mode, batch", ""]);
  call(`bootclause-${i}`, "bootclause", [text, medium], () => [bootClauseAsksBeyondServices(text, medium), isMandatoryFloor(text)]);
}

// ---- scope ----------------------------------------------------------------------------------------
const titles = ["Introduction", "INTRODUCTION", "Glossary & References", "Credits and Acknowledgements", "Table of Contents", "Appendix A", "Core Loop", "Çiçeklenme Takvimi", "Écrans", "Scoring", "Art", "Audio", "Saving", "Market Analysis and Comparable Titles", "Introduction Cinematic", "Harbor Light — Game Design Document", "Summary", "Sign-off", "AI", "x".repeat(95), "😀 Rewards", "İstanbul Bölümü", "Main Menu", "Performance"];
const headingLine = () => {
  const t = pick(titles);
  const n = pick(["1", "2.3", "3.2.1", "IV", "I", "10", "§", "A", ""]);
  return pick([`# ${t}`, `## ${n}. ${t}`, `### ${n} ${t} ###`, `${n}. ${t}`, `${n} ${t}`, `   ## ${t}   #`, `#### ${t}`, t, `${n}.${t}`, `##\t${n} ${t}`]);
};
const body = ["Build an interactive credits screen.", "This section describes the design of the orchard.", "The player must merge tiles.", "Each level has 4 goals.", "Play music on the main menu and HUD.", "Autosave the game progress.", "A tutorial teaches the first level.", "Settings screen with accessibility.", "60 fps on Android.", "Ships with 120 levels.", "The game boots to the main menu.", "It opens on the lobby.", "The hub is the first screen.", "Home screen is the entry point.", "Level select, pause menu, win screen, results screen.", "", "| Level 1 | Magnet |", "| Unlock | Element |\n|---|---|\n| 5 | Bomb |\n| 9 | Ice |", "v2", "1,2"];
const scopeDoc = () => Array.from({ length: int(14) }, () => (int(2) === 0 ? headingLine() : pick(body))).join(pick(["\n", "\r\n", "\n\n"]));
for (let i = 0; i < 300; i++) {
  const doc = i % 60 === 0 ? Array.from({ length: 100 }, (_, n) => `## Feature ${n}`).join("\n") : scopeDoc();
  const covered = some(titles.concat(["core", "loop", "3. Core Loop — merging", "art"]), 4);
  call(`scope-${i}`, "scope", [doc, covered], () => {
    const lines = doc.split(/\r?\n/);
    const headings = extractHeadings(doc);
    return {
      scope: measureGddScope(doc),
      entry: entryScreenInDocument(doc),
      uncovered: uncoveredSections(headings, covered),
      claimed: headings.map((h) => headingClaimedBy(h, covered)),
      asks: lines.map((_, at) => sectionAsksForWork(lines, at)),
    };
  });
}
for (let i = 0; i < 400; i++) {
  const line = int(3) === 0 ? `${headingLine()} ${pick(odd)}` : headingLine();
  call(`heading-${i}`, "heading", [line], () => ({
    parsed: parseHeadingLine(line),
    normal: normalizeHeading(line),
    trivial: TRIVIAL_HEADING_RE.test(normalizeHeading(line)),
    demand: WORK_DEMAND_RE.test(line),
    label: DURATION_LABEL_RE.test(line),
  }));
}
record.write();

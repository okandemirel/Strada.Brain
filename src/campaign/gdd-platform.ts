/**
 * The platform the GDD asks for.
 *
 * The campaign built the player with no target at all, so it used whatever
 * the project happened to have active — and a desktop build then answered a
 * frame-rate claim made for handheld devices (Codex 2026-09-11 B#11). The
 * GDD's own words decide the target; when it names none, nothing is forced and
 * the report says the target was the project's own.
 */

/** Targets unity_build_player accepts (Strada.MCP BUILD_TARGETS). */
export const BUILD_TARGETS = ["android", "ios", "webgl", "windows", "macos", "linux"] as const;
export type BuildTarget = (typeof BUILD_TARGETS)[number];

/** Targets that are a handheld device: a desktop frame rate says nothing about them. */
export const MOBILE_TARGETS: ReadonlySet<string> = new Set(["android", "ios"]);

/**
 * The OPERATING SYSTEM the document names. A storefront is not one: "Ships on
 * Steam for Linux" built Windows because Steam matched first, and "Buy the Mac
 * app on the App Store" built iOS (Codex 2026-09-11 J#19).
 */
const PLATFORM_PATTERNS: ReadonlyArray<readonly [BuildTarget, RegExp]> = [
  ["android", /\b(?:android)\b/gi],
  ["ios", /\b(?:ios|iphone|ipad|testflight)\b/gi],
  ["webgl", /\b(?:webgl|web ?browser|html5|play in the browser)\b/gi],
  ["windows", /\b(?:windows|win64)\b/gi],
  // "Release on Windows and Mac." named one platform and lost the other
  // (Codex 2026-09-11 O#7); "mac" alone is the ordinary way to write it.
  ["macos", /\b(?:macos|mac os|osx|apple silicon|mac app|mac)\b/gi],
  ["linux", /\b(?:linux|steamos|proton)\b/gi],
];

/**
 * Does this text OPEN with a platform's name?
 *
 * A clause reader needs it: "macOS at least 144 fps, Linux at most 56 fps"
 * is two requirements, and a comma between them is a clause end exactly as a
 * semicolon is (Codex 2026-09-13 AF#12). The names come from the same table
 * the platform reader uses — nothing game-specific is added here.
 */
export function opensWithPlatformName(text: string): boolean {
  const head = text.replace(/^[\s,;:—–-]+/u, "").slice(0, 24);
  return PLATFORM_PATTERNS.some(([, pattern]) => {
    const anchored = new RegExp(`^(?:${pattern.source})`, "i");
    return anchored.test(head);
  });
}

/**
 * Storefronts, used ONLY when the document names no operating system: a store
 * implies a platform ("Google Play" means Android) but a named OS beside it
 * always wins.
 */
/**
 * "PC" names a desktop without saying which. It is resolved WHERE IT STANDS:
 * "Ships on PC running Linux" is Linux (Codex 2026-09-11 K#14), but "Release
 * on PC and Android" is still a desktop requirement — suppressing every PC
 * mention as soon as any operating system appeared anywhere in the document
 * dropped the desktop build silently (Codex 2026-09-11 L#11).
 */
const GENERIC_DESKTOP_RE = /\bpc(?:\s+(?:build|release|version))?\b/gi;

/** The desktop operating systems: what a "PC" mention can already be saying. */
const DESKTOP_TARGETS: ReadonlySet<BuildTarget> = new Set(["windows", "macos", "linux"]);

const STOREFRONT_PATTERNS: ReadonlyArray<readonly [BuildTarget, RegExp]> = [
  ["android", /\b(?:google play|play store)\b/gi],
  ["ios", /\b(?:app store)\b/gi],
  ["webgl", /\bitch\.io\b/gi],
  ["windows", /\bsteam\b/gi],
];

/**
 * Names that are also ordinary words: a design has stained-glass windows,
 * android enemies and a proton beam. Such a mention asks for a build only
 * where the words around it speak of platforms; read bare, it put a player
 * nobody had asked for on the delivery gate (ledger delivery-structure-b002).
 */
const ORDINARY_WORD_RE = /^(?:windows|android|mac|proton)$/i;
const ANY_PLATFORM = String.raw`(?:windows|android|mac(?:\s?os)?|osx|ios|linux|steamos|proton|webgl|html5|iphone|ipad|pc|steam|google play|play store|app store|itch\.io|web ?browser)`;
/** "Windows and Mac", "PC / Android": one list of platforms. */
const LISTED_AFTER_RE = new RegExp(String.raw`^\s*(?:,|/|&|\+|\band\b|\bor\b|\bthen\b|\bve\b)\s*${ANY_PLATFORM}\b`, "i");
const LISTED_BEFORE_RE = new RegExp(String.raw`\b${ANY_PLATFORM}\s*(?:,|/|&|\+|\band\b|\bor\b|\bthen\b|\bve\b)\s*$`, "i");
/** A list whose other name could be nothing but a platform. */
const UNAMBIGUOUS = String.raw`(?:macos|osx|ios|linux|steamos|webgl|html5|iphone|ipad|pc|steam|google play|app store)`;
const UNAMBIGUOUS_AFTER_RE = new RegExp(String.raw`^\s*(?:,|/|&|\+|\band\b|\bor\b|\bve\b)\s*${UNAMBIGUOUS}\b`, "i");
const UNAMBIGUOUS_BEFORE_RE = new RegExp(String.raw`\b${UNAMBIGUOUS}\s*(?:,|/|&|\+|\band\b|\bor\b|\bve\b)\s*$`, "i");
/** "android için", "windows ve mac sürümü". */
const TURKISH_FOR_IT_RE = new RegExp(String.raw`^(?:['’]\p{L}+)?(?:\s*(?:,|/|\bve\b)\s*${ANY_PLATFORM})*\s+(?:için(?!de)|sürüm)`, "iu");
/** Release wording, or a platform label, in front of the name. */
const RELEASE_BEFORE_RE =
  /(?:\b(?:platforms?|targets?(?:\s+(?:os|platforms?|devices?))?)\s*(?:[:=|–—-]|\bis\b|\bare\b)|\b(?:os|primary|secondary|device|hedef)\s*[:=|]|\b(?:release[sd]?|releasing|launch(?:es|ing)?|ship(?:s|ped|ping)?|publish(?:ed|ing)?|available|port(?:s|ed|ing)?|build(?:s|ing)?|run(?:s|ning)?|deploy(?:s|ed|ing)?|distribut(?:e|es|ed|ing))\s+(?:on|to|for)|\bsupport(?:s|ed|ing)?|\b(?:game|title|app|build|release|we)\s+targets?)\s*(?:the\s+)?$/i;
/** …or behind it, in any case. */
const HARDWARE_AFTER_RE =
  /^(?:\s*(?:build|builds(?=\s+(?:are|is|will|must|should|ship))|phones?|smartphones?|tablets?|devices?|handsets?|executables?|standalone|apk|aab)\b|(?:['’]\p{L}+)?\s+(?:telefon|tablet|cihaz|sürüm)\p{L}*|['’][dt][ae]\s+(?:çalış|oyna|yayın|yayımla|sunul|açıl)\p{L}*|\s+(?:is|will\s+be)\s+(?:the|our|a)\s+(?:(?:only|main|primary|first|sole|launch)\s+)*(?:target|platform)\b)/iu;
/** "Android: portrait only", opening its line. A colon alone is also how a character speaks. */
const LABELLED_AFTER_RE = /^\s*:\s*(?:portrait|landscape|only|first|primary|phones?|tablets?|api\b|version|minimum|min\.|\d)/i;
/** "A puzzle game (Android)." */
const PRODUCT_PAREN_RE = /\b(?:game|title|app|release|version|build|port|edition)\s*\(\s*$/i;
/** Weaker signs, read only beside the name written as a name ("Android", not "android"). */
const NAME_AFTER_RE =
  /^(?:['’]\p{L}+)?\s*(?:\d{1,2}(?![\d\p{L}])|\+|(?:only|first|later|too)(?=\s*(?:$|[.,;:!?)|\n]))|(?:release|version|port|edition|app|game|title|pc|desktop|store|users|launch|support|platform|x64)\b|sürüm|oyun|için)/iu;
/** "An Android puzzle game." */
const A_GAME_FOR_IT_RE = /^\s+\p{Ll}[\p{Ll}-]*\s+(?:game|title)\b/u;
const NAME_BEFORE_RE = /\b(?:on|for)\s+$/i;
/** "a puzzle game for android." — and not "search the room for windows." */
const MADE_FOR_RE = /\b(?:game|title|app|release|version|build|port|edition|oyun|apk)\b[^.;!?\n]{0,30}\bfor\s+$/i;
/** A sentence about a frame rate or a start-up budget. */
const BUDGET_TOPIC_RE = /\b(?:fps|frame\s?rate|frames\s+per\s+second|boots?|cold\s+start)\b/i;
/** A sentence about other platforms or hardware: no evidence for a word that merely opens it. */
const PLATFORM_TOPIC_RE = /\b(?:mobile|desktop|consoles?|handheld|macos|ios|linux|webgl|steam)\b/i;
const OPENS_A_SENTENCE_RE = /(?:^|[.!?;\n])[\s#>*•|-]*$/;
const PLATFORM_HEADING_RE = /^[\s#*|\d.)-]*(?:(?:target|supported|release)\s+)?(?:platforms?\b|hedef\s+platform|platformlar)/iu;
/** A bulleted, numbered or table line holding nothing but platform names. */
const PLATFORM_ITEM_RE = new RegExp(String.raw`^\s*(?:[-*•|]|\d+[.)])\s*(?:${ANY_PLATFORM}[\s,/&+|]*(?:and\s+)?)+\s*$`, "i");

/** Does this mention of an ordinary word name a platform? */
function namesAPlatform(text: string, at: number, length: number): boolean {
  const word = text.slice(at, at + length);
  if (!ORDINARY_WORD_RE.test(word)) return true;
  const before = text.slice(Math.max(0, at - 60), at);
  const after = text.slice(at + length, at + length + 40);
  if (RELEASE_BEFORE_RE.test(before) || HARDWARE_AFTER_RE.test(after)) return true;
  if (PRODUCT_PAREN_RE.test(before) && /^\s*[),/]/.test(after)) return true;
  const lineStart = text.lastIndexOf("\n", at) + 1;
  const lineEnd = text.indexOf("\n", at);
  const line = text.slice(lineStart, lineEnd === -1 ? text.length : lineEnd);
  if (PLATFORM_ITEM_RE.test(line)) return true;
  const named = /^\p{Lu}/u.test(word);
  if (named && text.slice(lineStart, at).trim() === "" && LABELLED_AFTER_RE.test(after)) return true;
  // The name alone on its line, in a document that never uses the word as an ordinary one.
  if (named && line.trim().replace(/\.$/, "") === word && !new RegExp(`(?<![\\p{L}])${word.toLowerCase()}`, "u").test(text)) return true;
  // "windows of opportunity" is no operating system.
  if (/^\s+of\b/i.test(after)) return false;
  // Under a "Platforms" heading, as far as the next heading.
  const above = text.slice(Math.max(0, lineStart - 400), lineStart).split("\n").filter((l) => l.trim() !== "").slice(-6);
  for (const line of above.reverse()) {
    if (PLATFORM_HEADING_RE.test(line)) return true;
    if (line.startsWith("#")) break;
  }
  // In lower case too: "for android and ios", "android için bir oyun".
  if (TURKISH_FOR_IT_RE.test(after) || (MADE_FOR_RE.test(before) && /^\s*(?:$|[.,;!?)\n])/.test(after))) return true;
  if (UNAMBIGUOUS_AFTER_RE.test(after) || UNAMBIGUOUS_BEFORE_RE.test(before)) return true;
  if (!named) return false;
  if (NAME_AFTER_RE.test(after) || NAME_BEFORE_RE.test(before)) return true;
  if (/\b(?:an?|this|the)\s+$/i.test(before) && A_GAME_FOR_IT_RE.test(after)) return true;
  if (LISTED_AFTER_RE.test(after) || LISTED_BEFORE_RE.test(before)) return true;
  const sentence = (before.split(/[;!?\n]|\.\s+(?=\p{Lu})/u).pop() ?? "") + word + (after.split(/[;!?\n]|\.(?:\s|$)/u)[0] ?? "");
  return BUDGET_TOPIC_RE.test(sentence) || (!OPENS_A_SENTENCE_RE.test(before) && PLATFORM_TOPIC_RE.test(sentence));
}

/** Words that deny the platform they precede: "no iOS release", "not on Steam". */
const EXCLUDED_BEFORE = /\b(?:no|not|never|without|excluding|apart from|other than)\b[^.\n]{0,20}$/i;

function isExcluded(text: string, at: number): boolean {
  // WITHIN THE CLAUSE. "No Windows; Linux release via Steam." denied Linux
  // too, because the 40-character lookback reached across the semicolon —
  // and the document then named no platform at all (Codex 2026-09-11 O#7).
  const window = text.slice(Math.max(0, at - 40), at);
  const boundary = Math.max(window.lastIndexOf(";"), window.lastIndexOf("."), window.lastIndexOf("\n"));
  return EXCLUDED_BEFORE.test(boundary >= 0 ? window.slice(boundary + 1) : window);
}

/** The operating systems the document names only to refuse: "no iOS version". */
export function refusedTargets(gddText: string | undefined): BuildTarget[] {
  const text = withoutEmphasis(gddText ?? "");
  return PLATFORM_PATTERNS.filter(([, re]) => [...text.matchAll(re)].some((m) => isExcluded(text, m.index ?? 0))).map(([t]) => t);
}

/**
 * A "PC" that names a DISTRIBUTION, not a build target.
 *
 * A desktop that a compatibility layer, an emulator or a compatibility
 * statement qualifies — "Windows testers use a compatibility layer" — got a
 * native Windows target added for it. Nobody builds that target, so the
 * delivery gate then reported a platform the document never asked for as an
 * unbuilt one, and no run could ever close it (Codex 2026-09-12 U#F3).
 */
// A STOREFRONT IS NOT A COMPATIBILITY LAYER: "Release on the App Store for
// Mac" names a native Mac product, and listing the store here dropped the
// target entirely (Codex 2026-09-12 V, a regression in my own U#F3 fix).
const PC_VIA_STORE_RE =
  /\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b[^.\n]{0,24}$/i;
/** "save files that are PC-compatible", "compatible with PC launchers" — a compatibility statement. */
const PC_COMPATIBLE_AFTER_RE = /^\s*[-–—]?\s*compatib\w*/i;
const PC_COMPATIBLE_BEFORE_RE = /\bcompatib\w*\s+(?:with\s+)?$/i;
/** "Windows testers use a compatibility layer" — the layer named just after. */
const PC_LAYER_RE = /\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b/gi;
/** …and the same layer named in parentheses right after it: "a test PC (with an emulator installed)". */
const PC_LAYER_PAREN_RE =
  /^[^.\n)]{0,24}?\([^)\n]{0,40}?\b(?:google play\s+games|play games|bluestacks|emulator|emulation|compatibility layer)\b/i;

function pcNamesDistributionOnly(text: string, at: number, length: number): boolean {
  const before = text.slice(Math.max(0, at - 40), at);
  const after = text.slice(at + length, at + length + 28);
  if (PC_VIA_STORE_RE.test(before) || PC_COMPATIBLE_BEFORE_RE.test(before) || PC_COMPATIBLE_AFTER_RE.test(after)) {
    return true;
  }
  // A LAYER NAMED AFTER THE OS QUALIFIES IT ONLY WITHOUT A COORDINATOR
  // between them, the same rule storefronts already follow: "Windows testers
  // use a compatibility layer" is one distribution, while "Release on
  // Windows and Google Play" is two platforms (Codex 2026-09-11 K#14).
  if (PC_LAYER_PAREN_RE.test(text.slice(at + length, at + length + 72))) return true;
  const clause = clauseAfter(text.slice(at + length, at + length + 48));
  for (const m of clause.matchAll(PC_LAYER_RE)) {
    return !COORDINATOR_RE.test(clause.slice(0, m.index ?? 0));
  }
  return false;
}

/** "mobile"/"phones"/"tablets" with no store named: a handheld, target unresolved. */
const HANDHELD_RE = /\b(?:mobile|phones?|handheld|tablets?|smartphones?)\b/i;

/**
 * Words that separate two requests from one: "Windows and Google Play" names
 * two platforms, "Steam for Linux" names one. What sits between the store and
 * the operating system decides which.
 */
const COORDINATOR_RE = /\b(?:and|or|plus|also|then|later|as well as)\b|[,;&/]/i;

const OS_WORD_RE = new RegExp(PLATFORM_PATTERNS.map(([, re]) => re.source).join("|"), "gi");
const DESKTOP_OS_RE = new RegExp(
  PLATFORM_PATTERNS.filter(([t]) => DESKTOP_TARGETS.has(t)).map(([, re]) => re.source).join("|"),
  "gi",
);

/** The clause around an index: never across a sentence end or a line break. */
function clauseAfter(text: string): string {
  const end = text.search(/[.\n!?;]/);
  return end === -1 ? text : text.slice(0, end);
}
function clauseBefore(text: string): string {
  let cut = -1;
  for (const ch of [".", "\n", "!", "?", ";"]) cut = Math.max(cut, text.lastIndexOf(ch));
  return cut === -1 ? text : text.slice(cut + 1);
}

/**
 * Is this mention QUALIFIED by an operating system in the same noun phrase —
 * on either side of it, with no coordinator in between?
 */
function qualifiedByOs(text: string, at: number, length: number, os: RegExp): boolean {
  const after = clauseAfter(text.slice(at + length, at + length + 48));
  for (const m of after.matchAll(os)) {
    if (!COORDINATOR_RE.test(after.slice(0, m.index ?? 0))) return true;
    break;
  }
  const before = clauseBefore(text.slice(Math.max(0, at - 48), at));
  const prior = [...before.matchAll(os)].pop();
  if (prior && !COORDINATOR_RE.test(before.slice((prior.index ?? 0) + prior[0].length))) return true;
  return false;
}

/**
 * The platform a build's OWN words name — its target string or its artifact
 * path. A build that says nothing names nothing.
 */
export function targetOfBuild(text: string | undefined): BuildTarget | undefined {
  if (!text) return undefined;
  // THE ARTIFACT'S OWN NAME. Matching anywhere in the path called
  // /projects/android-helper/Build/Game.app an Android build — and on a Mac
  // that made a real launch failure look like a foreign host (Codex
  // 2026-09-11 O#6). A directory above the artifact names nothing about it.
  const lastSlash = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
  const t = (lastSlash >= 0 ? text.slice(lastSlash + 1) : text).toLowerCase();
  // A DEFINITIVE EXTENSION OUTRANKS A KEYWORD. "AndroidCompanion.app" is a Mac
  // bundle whatever its name says; read by keyword first it was an Android
  // build, and on a Mac a real launch failure became a foreign host (Codex
  // 2026-09-17 on dcd4ce9b #7).
  if (/\.(?:apk|aab)$/.test(t)) return "android";
  if (/\.ipa$/.test(t)) return "ios";
  if (/\.html?$/.test(t)) return "webgl";
  if (/\.exe$/.test(t)) return "windows";
  // A .app bundle is macOS unless its own name says iOS: an iOS build is a
  // .app too (Codex 2026-09-17 round 2 #7).
  if (/\.app\/?$/.test(t)) return /\bios\b|iphone|ipad/.test(t) ? "ios" : "macos";
  if (/\.x86_64$/.test(t)) return "linux";
  if (/android/.test(t)) return "android";
  if (/\bios\b|iphone|ipad/.test(t)) return "ios";
  if (/webgl/.test(t)) return "webgl";
  if (/windows|win64|win32/.test(t)) return "windows";
  if (/osx|macos|mac os|darwin/.test(t)) return "macos";
  if (/linux/.test(t)) return "linux";
  return undefined;
}

/**
 * Did this build produce the platform the document asked for?
 *
 * A valid StandaloneOSX artifact used to satisfy "Release on Windows" and the
 * campaign reached `done` with the requested platform never built (Codex
 * 2026-09-11 L#12). A build that names NO platform is silence, not a
 * contradiction, and still counts — an unsatisfiable gate is worse than a
 * named gap.
 */
export function buildSatisfiesTarget(
  requested: string | undefined,
  builtTarget?: string,
  artifactPath?: string,
): boolean {
  if (!requested) return true;
  const fromLabel = targetOfBuild(builtTarget);
  const fromArtifact = targetOfBuild(artifactPath);
  // CONTRADICTORY EVIDENCE PROVES NOTHING. A build labelled
  // StandaloneWindows64 that produced a .app satisfied a Windows request
  // because only the label was read (Codex 2026-09-11 O#6).
  if (fromLabel !== undefined && fromArtifact !== undefined && fromLabel !== fromArtifact) return false;
  const named = fromLabel ?? fromArtifact;
  return named === undefined || named === requested;
}

export interface GddPlatform {
  /** The build target to ask for: the FIRST platform the document names. */
  readonly target?: BuildTarget;
  /**
   * Every platform the document asks for, in the order it names them.
   *
   * A document that ships to two used to resolve to NO target at all, so the
   * campaign built whatever the project had active, delivered that, and never
   * said the second platform existed (Codex 2026-09-11 F#11). The first is
   * built and the rest are disclosed, because a host that can build one
   * cannot necessarily build the others and an unbuildable gate is worse than
   * a named gap.
   */
  readonly targets: readonly BuildTarget[];
  /** True when the document describes a handheld device, whatever the store. */
  readonly handheld: boolean;
  /** The sentence the decision came from. */
  readonly evidence?: string;
}

export function gddPlatform(gddText: string | undefined): GddPlatform {
  if (!gddText) return { handheld: false, targets: [] };
  const text = withoutEmphasis(gddText);
  const hits: Array<{ target: BuildTarget; at: number }> = [];
  const collect = (
    patterns: typeof PLATFORM_PATTERNS,
    accept: (at: number, length: number, target: BuildTarget) => boolean = () => true,
  ): void => {
    for (const [target, re] of patterns) {
      if (hits.some((h) => h.target === target)) continue;
      // EVERY occurrence, not the first: "No Windows release at launch. Linux
      // first; Windows later." excluded the first Windows mention and never
      // looked at the second (Codex 2026-09-11 J#19).
      for (const m of text.matchAll(re)) {
        // A platform the document EXCLUDES is not a platform it asks for:
        // "Android only; no iOS release" named two and therefore forced
        // neither (Codex 2026-09-11 D#32).
        if (isExcluded(text, m.index ?? 0)) continue;
        if (!accept(m.index ?? 0, m[0].length, target)) continue;
        hits.push({ target, at: m.index ?? 0 });
        break;
      }
    }
  };
  // A DESKTOP OS NAMED AS A COMPATIBILITY LAYER is not a build target either:
  // a desktop OS that a layer or an emulator qualifies was read as a request
  // of its own, and it put a Windows build on the delivery gate's list of
  // platforms nobody had built (Codex 2026-09-12 U#F3). Every occurrence is
  // still examined, so a native mention elsewhere in the document still
  // names the target.
  collect(
    PLATFORM_PATTERNS,
    (at, length, target) =>
      namesAPlatform(text, at, length) && (!DESKTOP_TARGETS.has(target) || !pcNamesDistributionOnly(text, at, length)),
  );
  // …and a storefront names a platform the OS patterns did NOT: "Release on
  // Windows and Google Play" asks for two, and suppressing every storefront
  // as soon as one OS appeared dropped Android silently (Codex 2026-09-11
  // K#14). `collect` already skips a target that is present.
  // A storefront QUALIFIED BY AN OS names no platform of its own: "Steam for
  // Linux" is one platform, while "Windows and Google Play" is two (Codex
  // 2026-09-11 K#14).
  // …and the qualifier can stand EITHER SIDE of the store: "the Mac app on
  // the App Store" and "Linux release via Steam" each name one platform, and
  // reading only forward invented a second one that then blocked delivery
  // forever (Codex 2026-09-11 L#11).
  collect(STOREFRONT_PATTERNS, (at, length) => !qualifiedByOs(text, at, length, OS_WORD_RE));
  // A PC mention is its own clause's question, asked every time rather than
  // only when the document named nothing at all.
  collect(
    [["windows", GENERIC_DESKTOP_RE]],
    (at, length) =>
      !qualifiedByOs(text, at, length, DESKTOP_OS_RE) && !pcNamesDistributionOnly(text, at, length),
  );
  const handheldMatch = HANDHELD_RE.exec(text);
  const handheld = handheldMatch !== null || hits.some((h) => MOBILE_TARGETS.has(h.target));
  if (hits.length === 0) {
    return { handheld, targets: [], ...(handheldMatch ? { evidence: sentenceAt(text, handheldMatch.index) } : {}) };
  }
  // THE FIRST NAMED PLATFORM IS THE TARGET, and every named platform is
  // carried. Returning no target for a two-platform document meant the build
  // took whatever the project had active and the report never named the rest.
  const ordered = [...hits].sort((a, b) => a.at - b.at);
  const first = ordered[0]!;
  return {
    target: first.target,
    targets: ordered.map((h) => h.target),
    handheld,
    evidence: sentenceAt(text, first.at),
  };
}

/** A handheld word read as a platform: release wording before it, or a platform listed beside it. */
const HANDHELD_VERSION_RE = /^\s+(?:version|release|build|port|edition)\b/i;

/**
 * Does the document ask for a phone or tablet build?
 *
 * A named Android or iOS says so. A handheld word alone says so when the
 * document names no platform at all. Beside a named desktop or web target it
 * says so only where it is asked for: "no mobile version", or a hero who
 * answers ringing phones, is not a request for a build.
 */
export function asksForMobile(gddText: string | undefined): boolean {
  const platform = gddPlatform(gddText);
  if (platform.targets.some((t) => MOBILE_TARGETS.has(t))) return true;
  if (!gddText || !platform.handheld) return false;
  const text = withoutEmphasis(gddText);
  return [...text.matchAll(new RegExp(HANDHELD_RE.source, "gi"))].some((m) => {
    const at = m.index ?? 0;
    if (isExcluded(text, at)) return false;
    if (platform.targets.length === 0) return true;
    const before = text.slice(Math.max(0, at - 60), at);
    const after = text.slice(at + m[0].length, at + m[0].length + 40);
    return (
      RELEASE_BEFORE_RE.test(before) || LISTED_BEFORE_RE.test(before) || LISTED_AFTER_RE.test(after) || HANDHELD_VERSION_RE.test(after)
    );
  });
}

/** "**Platform:** Android" says what "Platform: Android" says. */
function withoutEmphasis(gddText: string): string {
  return gddText.replace(/\*\*|__|`|(?<=\S)\*|\*(?=\S)/g, "");
}

function sentenceAt(text: string, index: number): string {
  const from = Math.max(0, text.lastIndexOf("\n", index) + 1);
  const to = text.indexOf("\n", index);
  return text.slice(from, to === -1 ? Math.min(text.length, from + 200) : to).trim().slice(0, 200);
}

/**
 * Does a frame rate measured in `builtTarget` answer a claim made for this
 * document's platform? A desktop player cannot answer a phone's budget.
 */
export function frameRateAnswersPlatform(platform: GddPlatform, builtTarget: string | undefined): boolean {
  if (!builtTarget) return !platform.handheld;
  // THE CANONICAL TARGET, through the same parser the build acceptance uses:
  // a substring search for "macos" inside Unity's own "StandaloneOSX" found
  // nothing, so a Mac player's frame rate answered a Mac document with "not
  // measured" and an explanation about handhelds (Codex 2026-09-12 AA#5).
  const canonical = targetOfBuild(builtTarget);
  const built = (canonical ?? builtTarget).toLowerCase();
  // A NAMED target must be the one that was built: Android performance does
  // not answer an iOS-only requirement (Codex 2026-09-11 D#33).
  // ANY target the document named, not only the first: a document asking for
  // Windows AND Linux has its frame rate answered by either platform's own
  // measurement, and reading `target` alone made the second target's numbers
  // unmeasurable — so a 10 fps Linux build satisfied "56 fps" by saying
  // nothing (Codex 2026-09-12 Y#J4.3).
  const named = platform.targets.length > 0 ? platform.targets : platform.target ? [platform.target] : [];
  if (named.length > 0) return named.some((t) => built.includes(t));
  if (!platform.handheld) return true;
  return MOBILE_TARGETS.has(built) || [...MOBILE_TARGETS].some((t) => built.includes(t));
}

/** The platform of the machine this process is running on. */
export function hostTarget(platform: string = process.platform): BuildTarget | undefined {
  if (platform === "darwin") return "macos";
  if (platform === "win32") return "windows";
  if (platform === "linux") return "linux";
  return undefined;
}

/**
 * Is this artifact built for a DIFFERENT machine than the one holding it?
 *
 * "exec format error" was waived as host incompatibility whatever the
 * artifact was, so a malformed executable built FOR this machine excused
 * playing the game at all (Codex 2026-09-11 L#17). Only a proven mismatch is
 * a host's limit; an artifact whose platform is unknown is not proof of one.
 */
export function artifactIsForeign(artifactPath: string | undefined, host: BuildTarget | undefined): boolean {
  const built = targetOfBuild(artifactPath);
  if (built === undefined || host === undefined) return false;
  return built !== host;
}

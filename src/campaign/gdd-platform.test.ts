import { describe, expect, it } from "vitest";
import { gddPlatform, frameRateAnswersPlatform, buildSatisfiesTarget, targetOfBuild, artifactIsForeign, hostTarget } from "./gdd-platform.js";

describe("the platform the GDD asks for (Codex 2026-09-11 B#11)", () => {
  it("names the FIRST target and carries every platform the document asks for", () => {
    expect(gddPlatform("Ships on Android first, Google Play in Q3.")).toMatchObject({ target: "android", targets: ["android"], handheld: true });
    expect(gddPlatform("A WebGL game for itch.io.")).toMatchObject({ target: "webgl", targets: ["webgl"], handheld: false });
    // Two platforms used to resolve to NO target, so the build took whatever
    // the project had active and the report never named the second one
    // (Codex 2026-09-11 F#11).
    const many = gddPlatform("Ships on Steam for Windows and later on iOS.");
    expect(many.target).toBe("windows");
    expect(many.targets).toEqual(["windows", "ios"]);
    expect(many.handheld).toBe(true);
    expect(gddPlatform("A game about harbours.")).toEqual({ handheld: false, targets: [] });
    expect(gddPlatform(undefined)).toEqual({ handheld: false, targets: [] });
  });

  it("a storefront is not an operating system, and an excluded mention does not hide a later one (Codex 2026-09-11 J#19)", () => {
    // Steam matched first and built Windows for a Linux game.
    expect(gddPlatform("Ships on Steam for Linux.")).toMatchObject({ target: "linux", targets: ["linux"] });
    // "App Store" is iOS only when no OS is named; "Mac app" is macOS.
    expect(gddPlatform("Buy the Mac app on the App Store.")).toMatchObject({ target: "macos" });
    expect(gddPlatform("Launching on the App Store this winter.")).toMatchObject({ target: "ios" });
    expect(gddPlatform("Sold on Steam.")).toMatchObject({ target: "windows" });
    // The first mention is excluded and the second is real.
    // …and the order follows the document: Linux is named first, the later
    // affirmative Windows mention is found rather than hidden by the denial.
    expect(gddPlatform("No Windows release at launch. Linux first; Windows later."))
      .toMatchObject({ target: "linux", targets: ["linux", "windows"] });
    // …and a document that only DENIES a platform still names none.
    expect(gddPlatform("No Windows release, ever.").targets).toEqual([]);
  });

  it("a store names its own platform unless an OS qualifies it, and PC is only a fallback (Codex 2026-09-11 K#14)", () => {
    // Two platforms: one named by its OS, one by its store.
    expect(gddPlatform("Release on Windows and Google Play.").targets).toEqual(["windows", "android"]);
    // …but a store QUALIFIED by an OS is that one platform, not two.
    expect(gddPlatform("Ships on Steam for Linux.").targets).toEqual(["linux"]);
    expect(gddPlatform("On the App Store for iOS.").targets).toEqual(["ios"]);
    // "PC" says desktop without saying which: only when nothing else does.
    expect(gddPlatform("Ships on PC running Linux.")).toMatchObject({ target: "linux", targets: ["linux"] });
    expect(gddPlatform("A PC game.")).toMatchObject({ target: "windows" });
    // …and a store still tells us it is a handheld.
    expect(gddPlatform("Release on Windows and Google Play.").handheld).toBe(true);
    expect(gddPlatform("Ships on Steam for Linux.").handheld).toBe(false);
  });

  it("'a budget tablet' is a handheld even when no store is named", () => {
    const p = gddPlatform("A budget tablet must hold 47 fps.");
    expect(p.handheld).toBe(true);
    expect(p.target).toBeUndefined();
    expect(p.evidence).toContain("budget tablet");
  });

  it("an EXCLUDED platform is not a request, and a named target must be the one built (Codex 2026-09-11 D#32, D#33)", () => {
    expect(gddPlatform("Target: Android only; no iOS release.")).toMatchObject({ target: "android" });
    // iOS named, Android built: that frame rate answers nothing.
    expect(frameRateAnswersPlatform(gddPlatform("iOS only."), "Android")).toBe(false);
    expect(frameRateAnswersPlatform(gddPlatform("iOS only."), "iOS")).toBe(true);
    expect(frameRateAnswersPlatform(gddPlatform("Ships on Android."), "Android")).toBe(true);
  });

  it("a desktop player does not answer a handheld frame-rate claim", () => {
    const phones = gddPlatform("A budget tablet must hold 47 fps.");
    expect(frameRateAnswersPlatform(phones, "StandaloneOSX")).toBe(false);
    expect(frameRateAnswersPlatform(phones, "Android")).toBe(true);
    expect(frameRateAnswersPlatform(phones, undefined)).toBe(false);
    // A game that names no handheld is answered by whatever it was built for.
    expect(frameRateAnswersPlatform(gddPlatform("A desktop strategy game."), "StandaloneOSX")).toBe(true);
  });
  it("an OS BEFORE the store qualifies it too, and PC is resolved where it stands (Codex 2026-09-11 L#11)", () => {
    // "the Mac app on the App Store" is ONE platform. The qualifier check only
    // looked forward, so a macOS document also demanded an iOS build — and
    // that invented platform then blocked delivery forever.
    expect(gddPlatform("Buy the Mac app on the App Store.").targets).toEqual(["macos"]);
    expect(gddPlatform("Linux release via Steam.").targets).toEqual(["linux"]);
    // …but a coordinator between them still means two platforms.
    expect(gddPlatform("Release on Windows and Google Play.").targets).toEqual(["windows", "android"]);
    expect(gddPlatform("Mac app, and the App Store later.").targets).toEqual(["macos", "ios"]);
    // PC named beside a NON-desktop platform is still a desktop requirement:
    // suppressing every PC mention as soon as any OS appeared anywhere lost it.
    expect(gddPlatform("Release on PC and Android.").targets).toEqual(["windows", "android"]);
    // …and PC qualified by its own OS adds nothing.
    expect(gddPlatform("Ships on PC running Linux.").targets).toEqual(["linux"]);
  });

  it("a build's own words name its platform, and a different platform does not satisfy the request (Codex 2026-09-11 L#12)", () => {
    expect(targetOfBuild("StandaloneWindows64")).toBe("windows");
    expect(targetOfBuild("StandaloneOSX")).toBe("macos");
    expect(targetOfBuild("StandaloneLinux64")).toBe("linux");
    expect(targetOfBuild("/tmp/Build/Game.apk")).toBe("android");
    expect(targetOfBuild("/tmp/Build/Game.exe")).toBe("windows");
    expect(targetOfBuild("/tmp/Build/Game.app")).toBe("macos");
    expect(targetOfBuild("/tmp/Build/index.html")).toBe("webgl");
    expect(targetOfBuild(undefined)).toBeUndefined();
    expect(targetOfBuild("Release")).toBeUndefined();
    // A macOS artifact used to satisfy "Release on Windows" and reach done.
    expect(buildSatisfiesTarget("windows", "StandaloneOSX")).toBe(false);
    expect(buildSatisfiesTarget("windows", "StandaloneWindows64")).toBe(true);
    // The ARTIFACT contradicts the request even when the target is silent.
    expect(buildSatisfiesTarget("windows", undefined, "/tmp/Build/Game.app")).toBe(false);
    expect(buildSatisfiesTarget("windows", undefined, "/tmp/Build/Game.exe")).toBe(true);
    // Silence is not a contradiction: an unnamed build of an unnamed shape
    // still counts, because an unsatisfiable gate is worse than a named gap.
    expect(buildSatisfiesTarget("windows", undefined, undefined)).toBe(true);
    expect(buildSatisfiesTarget(undefined, "StandaloneOSX")).toBe(true);
  });

  it("only a PROVEN mismatch is a host that cannot run the artifact (Codex 2026-09-11 L#17)", () => {
    expect(hostTarget("darwin")).toBe("macos");
    expect(hostTarget("win32")).toBe("windows");
    expect(hostTarget("linux")).toBe("linux");
    expect(hostTarget("aix")).toBeUndefined();
    // An .apk on a Mac is a machine's limit.
    expect(artifactIsForeign("/p/Game.apk", "macos")).toBe(true);
    // A macOS bundle on a Mac that refuses to start is a BROKEN ARTIFACT, and
    // waiving it delivered a player nobody could start.
    expect(artifactIsForeign("/p/Game.app", "macos")).toBe(false);
    expect(artifactIsForeign("/p/Game.exe", "windows")).toBe(false);
    // An artifact whose platform is unknown proves no mismatch either.
    expect(artifactIsForeign("/p/Game", "macos")).toBe(false);
    expect(artifactIsForeign(undefined, "macos")).toBe(false);
    expect(artifactIsForeign("/p/Game.apk", undefined)).toBe(false);
  });

  it("contradictory evidence proves nothing, and a parent directory names no platform (Codex 2026-09-11 O#6)", () => {
    // A build labelled StandaloneWindows64 that produced a .app satisfied a
    // Windows request because only the label was read.
    expect(buildSatisfiesTarget("windows", "StandaloneWindows64", "/p/Game.app")).toBe(false);
    expect(buildSatisfiesTarget("windows", "StandaloneWindows64", "/p/Game.exe")).toBe(true);
    // …and a directory ABOVE the artifact says nothing about it: this one was
    // called an Android build, which on a Mac waived its launch failure.
    expect(targetOfBuild("/projects/android-helper/Build/Game.app")).toBe("macos");
    expect(targetOfBuild("/projects/x/Builds/Game.apk")).toBe("android");
  });

  it("an ordinary Mac release is a platform, and an exclusion stays in its clause (Codex 2026-09-11 O#7)", () => {
    expect(gddPlatform("Release on Windows and Mac.").targets).toEqual(["windows", "macos"]);
    // "No Windows; Linux release via Steam." used to name NO platform at all.
    expect(gddPlatform("No Windows; Linux release via Steam.").targets).toEqual(["linux"]);
    // …and an exclusion inside its own clause still holds.
    expect(gddPlatform("No Windows release, ever.").targets).toEqual([]);
  });
});

/**
 * A compatibility layer is not a build target. Measured by Codex 2026-09-12
 * (U#F3): a desktop that a layer or an emulator qualified was read as asking
 * for a Windows build nobody would ever make, and the delivery gate then
 * reported a platform the document never asked for as an unbuilt one — a
 * proof no run could close.
 */
describe("a PC that names a distribution, not a target (Codex 2026-09-12 U#F3)", () => {
  it("reads only the native target when a layer is named for another desktop", () => {
    const platform = gddPlatform("Built for macOS. Windows testers use a compatibility layer.");
    expect(platform.targets).toEqual(["macos"]);
    expect(platform.handheld).toBe(false);
  });

  it("ignores a PC or desktop OS that a layer or a compatibility word qualifies, wherever it sits", () => {
    // The layer BEFORE the PC.
    expect(gddPlatform("Released for Linux. Testers use an emulator on a PC to check it.").targets).toEqual(["linux"]);
    // A compatibility word straight AFTER the PC.
    expect(gddPlatform("Released on Linux. Its save files are PC-compatible.").targets).toEqual(["linux"]);
    // The OS word itself, qualified by the layer in parentheses after it —
    // named past the reach of the plain after-the-word reading.
    expect(
      gddPlatform("Linux release. Windows laptops at the studio (where the testers rely on an emulator) are not a target.").targets,
    ).toEqual(["linux"]);
    expect(gddPlatform("Linux release. A test PC (with an emulator installed) runs the nightly checks.").targets).toEqual(["linux"]);
  });

  it("still reads a native desktop request", () => {
    expect(gddPlatform("A PC build on Steam, plus Linux.").targets).toEqual(["windows", "linux"]);
    expect(gddPlatform("Also playable on PC.").targets).toEqual(["windows"]);
    // "compatible" about something else entirely does not deny the target.
    expect(gddPlatform("Ships on PC, compatible with gamepads.").targets).toEqual(["windows"]);
    // …and a native mention elsewhere still names it.
    expect(
      gddPlatform("Linux comes first. Testers check it on a PC through an emulator. A native Windows port follows.").targets,
    ).toEqual(["linux", "windows"]);
  });
});

describe("a storefront is not a compatibility layer (Codex 2026-09-12 V)", () => {
  it("keeps a native target a store qualified", () => {
    // My own regression: the layer list held "app store", so "Release on the
    // App Store for Mac" named no platform at all.
    expect(gddPlatform("Release on the App Store for Mac.").targets).toEqual(["macos"]);
    expect(gddPlatform("On the App Store for iPhone and iPad.").targets).toEqual(["ios"]);
    // …and the layer itself is still not a target.
    expect(gddPlatform("Built for Linux. A compatibility layer on a spare PC renders the screenshots.").targets).toEqual(["linux"]);
  });
});


describe("targetOfBuild: a definitive extension outranks a keyword (Codex 2026-09-17 #7)", () => {
  it("AndroidCompanion.app is a Mac bundle; Game.apk is Android; a label still reads by keyword", () => {
    expect(targetOfBuild("/p/AndroidCompanion.app")).toBe("macos");
    expect(targetOfBuild("/p/Builds/Android/Game.apk")).toBe("android");
    expect(targetOfBuild("/p/WindowsPort.x86_64")).toBe("linux");
    expect(targetOfBuild("StandaloneOSX")).toBe("macos");
    expect(targetOfBuild("Android")).toBe("android");
    expect(artifactIsForeign("/p/AndroidCompanion.app", "macos")).toBe(false);
    // An iOS build is a .app too.
    expect(targetOfBuild("/p/iOS.app")).toBe("ios");
    expect(buildSatisfiesTarget("ios", "iOS", "/p/iOS.app")).toBe(true);
    expect(artifactIsForeign("/p/Game.apk", "macos")).toBe(true);
  });
});

describe("gddPlatform — a platform's name that is also an ordinary word", () => {
  it.each([
    "Break the windows to escape the tower.",
    "Each level has time windows.",
    "An android guard patrols the greenhouse.",
    "Android enemies wake at dusk.",
    "The proton beam melts ice.",
    "Mac the gardener waters the beds.",
    "## Windows\nPopup windows slide in from the left.",
    "Light falls through the windows and doors.",
  ])("asks for nothing: %s", (text) => {
    expect(gddPlatform(text)).toMatchObject({ targets: [], handheld: false });
  });

  it("keeps the platform the document does ask for beside such a word", () => {
    expect(gddPlatform("Target: macOS. Each level has time windows.").targets).toEqual(["macos"]);
  });

  it.each([
    ["Release on Windows and Mac.", ["windows", "macos"]],
    ["Platforms: Android, iOS", ["android", "ios"]],
    ["The game ships on Android.", ["android"]],
    ["It runs on windows.", ["windows"]],
    ["## Target Platforms\n\n- Android\n- Windows", ["android", "windows"]],
    ["| Platform | Windows |", ["windows"]],
    ["Android phones are the first audience.", ["android"]],
    ["Windows at least 60 fps.", ["windows"]],
    ["Oyun Android için geliştirilecek.", ["android"]],
    ["Android only.", ["android"]],
    ["An Android game, portrait only.", ["android"]],
    ["A Windows puzzle game.", ["windows"]],
  ])("asks for it: %s", (text, targets) => {
    expect(gddPlatform(text).targets).toEqual(targets);
  });
});

describe("gddPlatform — a platform written in lower case", () => {
  it.each([
    ["a puzzle game for android and ios", ["android", "ios"]],
    ["android için bir bulmaca oyunu", ["android"]],
    ["a puzzle game for android", ["android"]],
    ["Oyun windows ve mac için.", ["windows", "macos"]],
  ])("%s", (text, targets) => {
    expect(gddPlatform(text).targets).toEqual(targets);
  });

  it.each(["armour for android guards", "proton and android weapons", "windows içinde bir kedi"])("asks for nothing: %s", (text) => {
    expect(gddPlatform(text).targets).toEqual([]);
  });
});

describe("gddPlatform — ordinary ways of stating the platform", () => {
  it.each([
    ["# Lantern Ferry\n\n**Platform:** Android\n\n## Core Loop\nRow across.", "android"],
    ["*Target platform*: Windows", "windows"],
    ["The game targets Android.", "android"],
    ["Android is the target platform.", "android"],
    ["Target OS: Android", "android"],
    ["Deploy to Android.", "android"],
    ["Android: portrait only.", "android"],
    ["A puzzle game (Android).", "android"],
    ["# Lantern Ferry\n\nAndroid\n", "android"],
    ["Ship it as an Android APK.", "android"],
    ["Primary: Android. Secondary: none.", "android"],
    ["Android'de çalışacak.", "android"],
    ["Android telefonlarda oynanacak.", "android"],
    ["Windows executable distributed to testers.", "windows"],
    ["Export a Windows standalone.", "windows"],
    ["Android builds are signed.", "android"],
    ["Hedef: Android", "android"],
  ])("asks for it: %s", (text, target) => {
    expect(gddPlatform(text).targets).toEqual([target]);
  });

  it.each([
    "Players search each room for windows, doors and vents.",
    "Look for windows.",
    "Aim for windows.",
    "Windows shatter when the console explodes.",
    "On Windows of opportunity, strike.",
    "Mac first appears in level 3.",
    "Windows\nPopup windows slide in from the left.",
    "The sniper targets android scouts.",
    "The android builds a wall.",
    "Android: I have watered the beds.",
  ])("asks for nothing: %s", (text) => {
    expect(gddPlatform(text).targets).toEqual([]);
  });
});

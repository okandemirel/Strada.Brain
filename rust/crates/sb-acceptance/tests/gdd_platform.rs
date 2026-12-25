//! `campaign/gdd-platform.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::gdd_platform::*;

fn read(text: &str) -> GddPlatform {
    gdd_platform(Some(text)).unwrap()
}

fn targets(text: &str) -> Vec<&'static str> {
    read(text).targets.iter().map(|t| t.as_str()).collect()
}

fn target(text: &str) -> Option<&'static str> {
    read(text).target.map(BuildTarget::as_str)
}

fn build_target(text: &str) -> Option<&'static str> {
    target_of_build(Some(text))
        .unwrap()
        .map(BuildTarget::as_str)
}

fn satisfies(requested: Option<&str>, built: Option<&str>, artifact: Option<&str>) -> bool {
    build_satisfies_target(requested, built, artifact).unwrap()
}

fn answers(text: &str, built: Option<&str>) -> bool {
    frame_rate_answers_platform(&read(text), built).unwrap()
}

fn foreign(path: Option<&str>, host: Option<BuildTarget>) -> bool {
    artifact_is_foreign(path, host).unwrap()
}

const MAC: Option<BuildTarget> = Some(BuildTarget::Macos);

#[test]
fn names_the_first_target_and_carries_every_platform_the_document_asks_for() {
    let android = read("Ships on Android first, Google Play in Q3.");
    assert_eq!(android.target, Some(BuildTarget::Android));
    assert_eq!(android.targets, [BuildTarget::Android]);
    assert!(android.handheld);
    let web = read("A WebGL game for itch.io.");
    assert_eq!(web.target, Some(BuildTarget::Webgl));
    assert_eq!(web.targets, [BuildTarget::Webgl]);
    assert!(!web.handheld);
    let many = read("Ships on Steam for Windows and later on iOS.");
    assert_eq!(many.target, Some(BuildTarget::Windows));
    assert_eq!(many.targets, [BuildTarget::Windows, BuildTarget::Ios]);
    assert!(many.handheld);
    let nothing = GddPlatform {
        target: None,
        targets: Vec::new(),
        handheld: false,
        evidence: None,
    };
    assert_eq!(read("A game about harbours."), nothing);
    assert_eq!(gdd_platform(None::<&str>).unwrap(), nothing);
}

#[test]
fn a_storefront_is_not_an_operating_system_and_an_excluded_mention_does_not_hide_a_later_one() {
    assert_eq!(target("Ships on Steam for Linux."), Some("linux"));
    assert_eq!(targets("Ships on Steam for Linux."), ["linux"]);
    assert_eq!(target("Buy the Mac app on the App Store."), Some("macos"));
    assert_eq!(
        target("Launching on the App Store this winter."),
        Some("ios")
    );
    assert_eq!(target("Sold on Steam."), Some("windows"));
    let later = "No Windows release at launch. Linux first; Windows later.";
    assert_eq!(target(later), Some("linux"));
    assert_eq!(targets(later), ["linux", "windows"]);
    assert!(targets("No Windows release, ever.").is_empty());
}

#[test]
fn a_store_names_its_own_platform_unless_an_os_qualifies_it_and_pc_is_only_a_fallback() {
    assert_eq!(
        targets("Release on Windows and Google Play."),
        ["windows", "android"]
    );
    assert_eq!(targets("Ships on Steam for Linux."), ["linux"]);
    assert_eq!(targets("On the App Store for iOS."), ["ios"]);
    assert_eq!(target("Ships on PC running Linux."), Some("linux"));
    assert_eq!(targets("Ships on PC running Linux."), ["linux"]);
    assert_eq!(target("A PC game."), Some("windows"));
    assert!(read("Release on Windows and Google Play.").handheld);
    assert!(!read("Ships on Steam for Linux.").handheld);
}

#[test]
fn a_budget_tablet_is_a_handheld_even_when_no_store_is_named() {
    let p = read("A budget tablet must hold 47 fps.");
    assert!(p.handheld);
    assert_eq!(p.target, None);
    assert!(
        p.evidence
            .unwrap()
            .to_string_lossy()
            .contains("budget tablet")
    );
}

#[test]
fn an_excluded_platform_is_not_a_request_and_a_named_target_must_be_the_one_built() {
    assert_eq!(
        target("Target: Android only; no iOS release."),
        Some("android")
    );
    assert!(!answers("iOS only.", Some("Android")));
    assert!(answers("iOS only.", Some("iOS")));
    assert!(answers("Ships on Android.", Some("Android")));
}

#[test]
fn a_desktop_player_does_not_answer_a_handheld_frame_rate_claim() {
    let phones = "A budget tablet must hold 47 fps.";
    assert!(!answers(phones, Some("StandaloneOSX")));
    assert!(answers(phones, Some("Android")));
    assert!(!answers(phones, None));
    assert!(answers("A desktop strategy game.", Some("StandaloneOSX")));
}

#[test]
fn an_os_before_the_store_qualifies_it_too_and_pc_is_resolved_where_it_stands() {
    assert_eq!(targets("Buy the Mac app on the App Store."), ["macos"]);
    assert_eq!(targets("Linux release via Steam."), ["linux"]);
    assert_eq!(
        targets("Release on Windows and Google Play."),
        ["windows", "android"]
    );
    assert_eq!(
        targets("Mac app, and the App Store later."),
        ["macos", "ios"]
    );
    assert_eq!(
        targets("Release on PC and Android."),
        ["windows", "android"]
    );
    assert_eq!(targets("Ships on PC running Linux."), ["linux"]);
}

#[test]
fn a_builds_own_words_name_its_platform_and_a_different_platform_does_not_satisfy_the_request() {
    assert_eq!(build_target("StandaloneWindows64"), Some("windows"));
    assert_eq!(build_target("StandaloneOSX"), Some("macos"));
    assert_eq!(build_target("StandaloneLinux64"), Some("linux"));
    assert_eq!(build_target("/tmp/Build/Game.apk"), Some("android"));
    assert_eq!(build_target("/tmp/Build/Game.exe"), Some("windows"));
    assert_eq!(build_target("/tmp/Build/Game.app"), Some("macos"));
    assert_eq!(build_target("/tmp/Build/index.html"), Some("webgl"));
    assert_eq!(target_of_build(None).unwrap(), None);
    assert_eq!(build_target("Release"), None);
    assert!(!satisfies(Some("windows"), Some("StandaloneOSX"), None));
    assert!(satisfies(
        Some("windows"),
        Some("StandaloneWindows64"),
        None
    ));
    assert!(!satisfies(
        Some("windows"),
        None,
        Some("/tmp/Build/Game.app")
    ));
    assert!(satisfies(
        Some("windows"),
        None,
        Some("/tmp/Build/Game.exe")
    ));
    assert!(satisfies(Some("windows"), None, None));
    assert!(satisfies(None, Some("StandaloneOSX"), None));
}

#[test]
fn only_a_proven_mismatch_is_a_host_that_cannot_run_the_artifact() {
    assert_eq!(host_target_of("darwin"), MAC);
    assert_eq!(host_target_of("win32"), Some(BuildTarget::Windows));
    assert_eq!(host_target_of("linux"), Some(BuildTarget::Linux));
    assert_eq!(host_target_of("aix"), None);
    assert!(foreign(Some("/p/Game.apk"), MAC));
    assert!(!foreign(Some("/p/Game.app"), MAC));
    assert!(!foreign(Some("/p/Game.exe"), Some(BuildTarget::Windows)));
    assert!(!foreign(Some("/p/Game"), MAC));
    assert!(!foreign(None, MAC));
    assert!(!foreign(Some("/p/Game.apk"), None));
}

#[test]
fn contradictory_evidence_proves_nothing_and_a_parent_directory_names_no_platform() {
    let label = Some("StandaloneWindows64");
    assert!(!satisfies(Some("windows"), label, Some("/p/Game.app")));
    assert!(satisfies(Some("windows"), label, Some("/p/Game.exe")));
    assert_eq!(
        build_target("/projects/android-helper/Build/Game.app"),
        Some("macos")
    );
    assert_eq!(build_target("/projects/x/Builds/Game.apk"), Some("android"));
}

#[test]
fn an_ordinary_mac_release_is_a_platform_and_an_exclusion_stays_in_its_clause() {
    assert_eq!(targets("Release on Windows and Mac."), ["windows", "macos"]);
    assert_eq!(targets("No Windows; Linux release via Steam."), ["linux"]);
    assert!(targets("No Windows release, ever.").is_empty());
}

#[test]
fn reads_only_the_native_target_when_a_layer_is_named_for_another_desktop() {
    let p = read("Built for macOS. Windows testers use a compatibility layer.");
    assert_eq!(p.targets, [BuildTarget::Macos]);
    assert!(!p.handheld);
}

#[test]
fn ignores_a_pc_or_desktop_os_that_a_layer_or_a_compatibility_word_qualifies_wherever_it_sits() {
    for text in [
        "Released for Linux. Testers use an emulator on a PC to check it.",
        "Released on Linux. Its save files are PC-compatible.",
        "Linux release. Windows laptops at the studio (where the testers rely on an emulator) are not a target.",
        "Linux release. A test PC (with an emulator installed) runs the nightly checks.",
    ] {
        assert_eq!(targets(text), ["linux"], "{text}");
    }
}

#[test]
fn still_reads_a_native_desktop_request() {
    assert_eq!(
        targets("A PC build on Steam, plus Linux."),
        ["windows", "linux"]
    );
    assert_eq!(targets("Also playable on PC."), ["windows"]);
    assert_eq!(
        targets("Ships on PC, compatible with gamepads."),
        ["windows"]
    );
    assert_eq!(
        targets(
            "Linux comes first. Testers check it on a PC through an emulator. A native Windows port follows."
        ),
        ["linux", "windows"]
    );
}

#[test]
fn keeps_a_native_target_a_store_qualified() {
    assert_eq!(targets("Release on the App Store for Mac."), ["macos"]);
    assert_eq!(targets("On the App Store for iPhone and iPad."), ["ios"]);
    assert_eq!(
        targets("Built for Linux. A compatibility layer on a spare PC renders the screenshots."),
        ["linux"]
    );
}

#[test]
fn android_companion_app_is_a_mac_bundle_game_apk_is_android_a_label_still_reads_by_keyword() {
    assert_eq!(build_target("/p/AndroidCompanion.app"), Some("macos"));
    assert_eq!(build_target("/p/Builds/Android/Game.apk"), Some("android"));
    assert_eq!(build_target("/p/WindowsPort.x86_64"), Some("linux"));
    assert_eq!(build_target("StandaloneOSX"), Some("macos"));
    assert_eq!(build_target("Android"), Some("android"));
    assert!(!foreign(Some("/p/AndroidCompanion.app"), MAC));
    assert_eq!(build_target("/p/iOS.app"), Some("ios"));
    assert!(satisfies(Some("ios"), Some("iOS"), Some("/p/iOS.app")));
    assert!(foreign(Some("/p/Game.apk"), MAC));
}

#[test]
fn asks_for_nothing_where_the_name_is_an_ordinary_word() {
    for text in [
        "Break the windows to escape the tower.",
        "Each level has time windows.",
        "An android guard patrols the greenhouse.",
        "Android enemies wake at dusk.",
        "The proton beam melts ice.",
        "Mac the gardener waters the beds.",
        "## Windows\nPopup windows slide in from the left.",
        "Light falls through the windows and doors.",
    ] {
        assert!(targets(text).is_empty(), "{text}");
        assert!(!read(text).handheld, "{text}");
    }
}

#[test]
fn keeps_the_platform_the_document_does_ask_for_beside_such_a_word() {
    assert_eq!(
        targets("Target: macOS. Each level has time windows."),
        ["macos"]
    );
}

#[test]
fn asks_for_it_where_the_words_speak_of_platforms() {
    let cases: [(&str, &[&str]); 12] = [
        ("Release on Windows and Mac.", &["windows", "macos"]),
        ("Platforms: Android, iOS", &["android", "ios"]),
        ("The game ships on Android.", &["android"]),
        ("It runs on windows.", &["windows"]),
        (
            "## Target Platforms\n\n- Android\n- Windows",
            &["android", "windows"],
        ),
        ("| Platform | Windows |", &["windows"]),
        ("Android phones are the first audience.", &["android"]),
        ("Windows at least 60 fps.", &["windows"]),
        ("Oyun Android için geliştirilecek.", &["android"]),
        ("Android only.", &["android"]),
        ("An Android game, portrait only.", &["android"]),
        ("A Windows puzzle game.", &["windows"]),
    ];
    for (text, expected) in cases {
        assert_eq!(targets(text), expected, "{text}");
    }
}

#[test]
fn a_platform_written_in_lower_case() {
    let cases: [(&str, &[&str]); 4] = [
        ("a puzzle game for android and ios", &["android", "ios"]),
        ("android için bir bulmaca oyunu", &["android"]),
        ("a puzzle game for android", &["android"]),
        ("Oyun windows ve mac için.", &["windows", "macos"]),
    ];
    for (text, expected) in cases {
        assert_eq!(targets(text), expected, "{text}");
    }
}

#[test]
fn asks_for_nothing_in_lower_case() {
    for text in [
        "armour for android guards",
        "proton and android weapons",
        "windows içinde bir kedi",
    ] {
        assert!(targets(text).is_empty(), "{text}");
    }
}

#[test]
fn asks_for_it_in_ordinary_ways_of_stating_the_platform() {
    for (text, expected) in [
        (
            "# Lantern Ferry\n\n**Platform:** Android\n\n## Core Loop\nRow across.",
            "android",
        ),
        ("*Target platform*: Windows", "windows"),
        ("The game targets Android.", "android"),
        ("Android is the target platform.", "android"),
        ("Target OS: Android", "android"),
        ("Deploy to Android.", "android"),
        ("Android: portrait only.", "android"),
        ("A puzzle game (Android).", "android"),
        ("# Lantern Ferry\n\nAndroid\n", "android"),
        ("Ship it as an Android APK.", "android"),
        ("Primary: Android. Secondary: none.", "android"),
        ("Android'de çalışacak.", "android"),
        ("Android telefonlarda oynanacak.", "android"),
        ("Windows executable distributed to testers.", "windows"),
        ("Export a Windows standalone.", "windows"),
        ("Android builds are signed.", "android"),
        ("Hedef: Android", "android"),
    ] {
        assert_eq!(targets(text), [expected], "{text}");
    }
}

#[test]
fn asks_for_nothing_in_ordinary_prose() {
    for text in [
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
    ] {
        assert!(targets(text).is_empty(), "{text}");
    }
}

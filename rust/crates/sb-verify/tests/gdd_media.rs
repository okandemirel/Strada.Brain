//! `agents/autonomy/gdd-media.test.ts`: sound, motion and effects, the GDD's asks against the
//! shipped scenes.

#![allow(clippy::unwrap_used)]

mod built_common;

use built_common::*;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::BuiltAsSpecifiedReport;
use sb_verify::agents::autonomy::gdd_media::*;

const CAMERA: &str = "--- !u!20 &900\nCamera:\n  m_Enabled: 1\n  orthographic: 1\n";
const SPRITE: &str = "--- !u!212 &8\nSpriteRenderer:\n  m_Enabled: 1\n  m_Sprite: {fileID: 21300000, guid: 22222222222222222222222222222222, type: 3}\n";
const PARTICLES: &str =
    "--- !u!198 &302\nParticleSystem:\n  serializedVersion: 8\n  lengthInSec: 5\n";
const CLIP: &str = "33333333333333333333333333333333";
const CONTROLLER: &str = "44444444444444444444444444444444";
const MAIN: &str = "Assets/Scenes/Main.unity";
const SCENE_GUID: &str = "5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5";
const GDD: &str = "# Night Freight\n\n## Weather\nSteam particles roll off the boiler, smoke particles drift from the stack, \
and the fog in the cutting is a visual effect of its own.\n\
## Cab\nThe drive rods are animated from keyframes; the firebox door has an opening animation; the pressure needle tweens.\n\
## Audio\nA voice-over from the dispatcher opens each shift, the ambient sound of the rails runs under every stretch, \
and SFX for the whistle and the coal shovel sit above both.\n";

fn audio(clip: Option<&str>) -> String {
    let reference = clip.map_or_else(
        || "{fileID: 0}".to_owned(),
        |g| format!("{{fileID: 8300000, guid: {g}, type: 3}}"),
    );
    format!(
        "--- !u!82 &300\nAudioSource:\n  m_Enabled: 1\n  m_audioClip: {reference}\n  m_PlayOnAwake: 1\n"
    )
}

fn animator(controller: Option<&str>) -> String {
    let reference = controller.map_or_else(
        || "{fileID: 0}".to_owned(),
        |g| format!("{{fileID: 9100000, guid: {g}, type: 2}}"),
    );
    format!("--- !u!95 &301\nAnimator:\n  m_Enabled: 1\n  m_Controller: {reference}\n")
}

fn with_scene(body: &str, extra: impl FnOnce(&TempDir)) -> BuiltAsSpecifiedReport {
    let root = project();
    build_settings(&root, &[(MAIN, true)]);
    put(
        &root,
        MAIN,
        format!("{HEADER}{CAMERA}{SPRITE}{body}"),
        SCENE_GUID,
    );
    put(
        &root,
        "Assets/Art/locomotive.png",
        "pixels",
        "22222222222222222222222222222222",
    );
    extra(&root);
    assess(&root)
}

fn silent_scene(body: &str) -> BuiltAsSpecifiedReport {
    with_scene(body, |_| {})
}

fn with_clip(root: &TempDir) {
    put(root, "Assets/Audio/whistle.wav", "RIFF", CLIP);
}

fn describe(gdd: &str, report: &BuiltAsSpecifiedReport) -> MediaDisclosure {
    describe_media(Some(gdd), report).unwrap()
}

fn text(disclosure: &MediaDisclosure) -> String {
    disclosure
        .lines
        .iter()
        .map(|l| l.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

fn refused(disclosure: &MediaDisclosure) -> &str {
    disclosure.refusal.as_deref().expect("a refusal")
}

#[test]
fn counts_audio_sources_animators_animations_particle_systems_and_which_are_bound() {
    let body = format!(
        "{}{}{}{}{PARTICLES}",
        audio(Some(CLIP)),
        audio(None),
        animator(Some(CONTROLLER)),
        animator(None)
    );
    let r = with_scene(&body, |root| {
        with_clip(root);
        put(
            root,
            "Assets/Anim/DriveRods.controller",
            "controller",
            CONTROLLER,
        );
        write(root, "Assets/Anim/Pistons.anim", "clip");
    });
    assert_eq!(r.shipped_audio_sources, 2);
    assert_eq!(r.shipped_audio_sources_bound, 1);
    assert_eq!(r.shipped_animators, 2);
    assert_eq!(r.shipped_animators_bound, 1);
    assert_eq!(r.shipped_particle_systems, 1);
    assert_eq!(r.reachable_audio_clips, 1);
    assert_eq!(r.animator_controllers, 1);
    assert_eq!(r.animation_clips, 1);
    // The original names the clip the entry scene's sources bind; that list is gone. What is
    // left of it: this scene has the one bound source.
    assert_eq!(r.scenes[0].audio_sources_bound, 1);
    let disclosures = r.disclosures.join("\n");
    assert!(
        disclosures.contains("2 AudioSource(s) (1 with a project clip; 1 of the 1 clip(s) reachable from a shipped scene by any route), 2 Animator(s) (1 with a controller; project holds 1 controller(s), 1 clip(s)), 0 legacy Animation(s), 1 ParticleSystem(s)."),
        "{disclosures}"
    );
}

#[test]
fn refuses_the_strong_audio_case() {
    let d = describe(GDD, &with_scene("", with_clip));
    let signals: Vec<(&str, bool)> = d
        .signals
        .iter()
        .map(|s| (s.kind.as_str(), s.count >= 3))
        .collect();
    assert_eq!(
        signals,
        [("audio", true), ("animation", true), ("vfx", true)]
    );
    // /^the GDD specifies audio \(\d+ mentions\) and …/
    let counted = refused(&d)
        .strip_prefix("the GDD specifies audio (")
        .unwrap();
    let rest = counted.trim_start_matches(|c: char| c.is_ascii_digit());
    assert_ne!(rest, counted, "no mention count");
    assert!(
        rest.starts_with(" mentions) and the project holds 1 audio clip(s), but no shipped scene reaches a single clip by any route and none of its 0 AudioSource(s) is bound to one"),
        "{rest}"
    );
    let text = text(&d);
    for part in [
        "GDD audio (×",
        "shipped scenes carry 0 AudioSource(s), 0 bound to a clip; 0 of the project's 1 clip(s) are reachable",
        "GDD animation (×",
        "0 Animator(s) (0 with a controller)",
        "GDD effects (×",
        "0 ParticleSystem(s)",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn a_clip_reachable_through_a_config_asset_is_not_silent() {
    let report = with_scene("", |root| {
        with_clip(root);
        put(
            root,
            "Assets/Settings/Audio.asset",
            format!("MonoBehaviour:\n  clip: {{fileID: 8300000, guid: {CLIP}, type: 3}}\n"),
            "55555555555555555555555555555555",
        );
        put(
            root,
            MAIN,
            format!(
                "{HEADER}{CAMERA}{SPRITE}--- !u!114 &9\nMonoBehaviour:\n  m_EditorClassIdentifier: A::B.Startup\n  cfg: {{fileID: 11400000, guid: 55555555555555555555555555555555, type: 2}}\n"
            ),
            SCENE_GUID,
        );
    });
    let d = describe(GDD, &report);
    assert_eq!(d.refusal, None);
    assert!(text(&d).contains("1 of the project's 1 clip(s) are reachable"));
}

#[test]
fn a_gdd_that_asks_for_audio_with_no_clip_is_refused() {
    let none = describe(GDD, &silent_scene(""));
    assert!(refused(&none).contains("holds NO audio clip at all"));
    let quiet = describe("# GDD\n\nA quiet night run.", &silent_scene(""));
    assert_eq!(
        text(&quiet),
        "Sound/motion/effects: the GDD names no audio, animation or effects — nothing to compare the scenes against."
    );
    assert_eq!(quiet.lines.len(), 1);
    let unread = describe_media(None, &silent_scene("")).unwrap();
    assert!(unread.lines[0].to_string_lossy().contains("NOT checked"));
}

#[test]
fn partial_silence_still_asks_for_sound_and_an_unused_clip_does_not_revoke_an_exemption() {
    let partial = describe(
        "# GDD\n\nNo music. SFX for the whistle; audio for the brake; sound effects for the coal shovel.",
        &silent_scene(""),
    );
    assert!(refused(&partial).contains("NO audio clip at all"));
    let silent_with_clip = describe(
        "# GDD\n\nNo music, no audio, no sound effects. Silent by design.",
        &with_scene("", with_clip),
    );
    assert_eq!(silent_with_clip.refusal, None);
    let procedural_with_clip = describe(
        "# GDD\n\nMusic, audio and SFX are generated procedurally in OnAudioFilterRead.",
        &with_scene("", with_clip),
    );
    assert_eq!(procedural_with_clip.refusal, None);
}

#[test]
fn an_unbound_audio_source_does_not_make_a_silent_delivery_audible() {
    let body =
        "--- !u!82 &9\nAudioSource:\n  m_GameObject: {fileID: 7}\n  m_audioClip: {fileID: 0}\n";
    let d = describe(GDD, &with_scene(body, with_clip));
    assert!(refused(&d).contains("none of its"));
    assert!(refused(&d).contains("AudioSource(s) is bound to one"));
}

#[test]
fn procedural_audio_and_a_document_that_asks_for_silence_are_not_a_silent_delivery() {
    let procedural = describe(
        "# GDD\n\nMusic, audio and SFX are generated procedurally in OnAudioFilterRead — no imported clips at all.",
        &silent_scene(""),
    );
    assert_eq!(procedural.refusal, None);
    assert!(text(&procedural).contains("generated at runtime"));
    let silent = describe(
        "# GDD\n\nNo music. No audio. No sound effects. The game is silent by design.",
        &silent_scene(""),
    );
    assert_eq!(silent.refusal, None);
}

#[test]
fn a_passing_mention_is_not_an_ask() {
    let d = describe(
        "# GDD\n\nA little music would be nice.",
        &with_scene("", with_clip),
    );
    assert_eq!(d.signals[0].kind.as_str(), "audio");
    assert_eq!(d.signals[0].count, 1);
    assert_eq!(d.refusal, None);
}

const CUE_LIST: &str = "# GDD\n\n## Audio\nVoice-over when the dispatcher clears the line. Ambient sound on the long night stretch. \
SFX for the coal shovel. A soundtrack cue on arrival at each depot. Sound effects for the brake hiss. \
Music when the line climbs into the hills.\n";

#[test]
fn reads_the_cues_the_document_states_and_nothing_from_one_that_only_says_audio() {
    assert!(audio_cues_named(CUE_LIST).unwrap().len() >= 4);
    assert!(
        audio_cues_named("Audio matters. The audio budget is small. Audio, audio.")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn one_reachable_clip_does_not_satisfy_six_named_cues() {
    let one = describe(CUE_LIST, &with_scene(&audio(Some(CLIP)), with_clip));
    assert!(refused(&one).contains("audio cues"));
    assert!(refused(&one).contains("reach 1 clip(s)"));
}

#[test]
fn a_document_with_no_cue_list_keeps_the_old_behaviour() {
    let vague =
        "# GDD\n\n## Audio\nAudio is important. Audio everywhere. The audio team decides.\n";
    assert_eq!(
        describe(vague, &with_scene(&audio(Some(CLIP)), with_clip)).refusal,
        None
    );
}

/// A project with one scene holding `body` and, where named, one clip.
fn scene_and_clip(body: &str, clip: Option<&str>) -> BuiltAsSpecifiedReport {
    let root = project();
    build_settings(&root, &[(MAIN, true)]);
    write(&root, MAIN, format!("{HEADER}{CAMERA}{SPRITE}{body}"));
    if let Some(name) = clip {
        put(&root, &format!("Assets/Audio/{name}"), "RIFF", CLIP);
    }
    assess(&root)
}

fn silent_delivery(report: &BuiltAsSpecifiedReport, doc: &str) {
    let d = describe(doc, report);
    assert!(
        refused(&d).contains("the delivery is silent"),
        "{}",
        refused(&d)
    );
}

#[test]
fn does_not_exempt_a_game_that_promises_it_stays_playable_without_sound() {
    let report = scene_and_clip(&audio(None), Some("whistle.wav"));
    silent_delivery(
        &report,
        "A voice-over cast of three reads the dispatcher's lines. The ambient sound of the rails was taped at a real branch line. \
The soundtrack is harmonica music recorded in a disused signal box. \
Without sound a driver can still finish every run, because each whistle and bell shows a caption.",
    );
}

#[test]
fn a_document_with_an_audio_section_is_not_asking_for_silence() {
    let report = scene_and_clip(&audio(None), Some("whistle.wav"));
    silent_delivery(
        &report,
        "# Night Freight\n\nThe first release ships without music.\n\n## Audio\nHeard when | Cue id\n\
A level crossing comes into view | sfx.bell.crossing\nThe fireman feeds the firebox | sfx.coal.shovel\n\
The train dives into a tunnel | sfx.whistle.tunnel\n",
    );
}

#[test]
fn still_exempts_a_document_that_really_does_ask_for_silence() {
    let report = scene_and_clip("", None);
    let silent = describe(
        "# GDD\n\nNo music. No audio. No sound effects. Silent by design.",
        &report,
    );
    assert_eq!(silent.refusal, None);
}

#[test]
fn a_sound_accessibility_sentence_does_not_exempt_a_plain_denial_does() {
    let denies = |t: &str| denies_sound_anywhere(t).unwrap();
    assert!(!denies(
        "Deaf players can finish the heist without sound because every alarm flashes on screen."
    ));
    assert!(denies("No music. No audio. Silent by design."));

    let report = scene_and_clip(&audio(None), Some("vault-hum.wav"));
    silent_delivery(
        &report,
        "The heist soundtrack is a jazz trio. Guard radios carry recorded voice-over chatter, and the vault ambience \
was taped in a bank basement. Deaf players can finish the heist without sound because every alarm flashes on screen.",
    );
}

#[test]
fn no_sound_only_thing_denies_a_kind_of_content() {
    assert!(!denies_sound_anywhere("The rally has no music-only stages.").unwrap());
    assert!(denies_sound_anywhere("The rally has no music.").unwrap());

    let report = scene_and_clip(&audio(None), Some("engine.wav"));
    silent_delivery(
        &report,
        "The rally has no music-only stages. The soundtrack was recorded by a brass band, engine audio was taped \
at a gravel circuit, and the crowd ambience comes from the same session.",
    );
}

#[test]
fn a_shared_clip_is_not_a_missing_cue() {
    let report = scene_and_clip(&audio(Some(CLIP)), Some("bell.wav"));
    let shared = describe(
        "# GDD\n\nSFX for departure. SFX for the crossing. SFX for coupling. One bell clip serves all three.",
        &report,
    );
    assert_eq!(shared.refusal, None);
    assert!(text(&shared).contains("clips are shared between cues"));
    let distinct = describe(
        "# GDD\n\nSFX for departure. SFX for the crossing. SFX for coupling. Music for the night line.",
        &report,
    );
    assert!(refused(&distinct).contains("the cue list is not produced"));
}

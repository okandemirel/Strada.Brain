//! `src/campaign/visual-conformance.test.ts`. The three cases that also called the left-out
//! `renderVisualConformance` assert the delivery report's block of the same result instead.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use sb_acceptance::campaign::file_freshness::FILE_MTIME_TOLERANCE_MS;
use sb_acceptance::campaign::visual_conformance::*;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, StopReason,
    ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_rt::start;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "sb-vc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    fn file(&self, rest: &str, bytes: &[u8]) -> String {
        // Spelled with the system's separator, as the product's own `path.join` does.
        let mut path = self.0.clone();
        path.extend(rest.split('/'));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now_ms() -> f64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis() as f64
}

fn set_mtime(path: &str, ms: f64) {
    let at = UNIX_EPOCH + Duration::from_millis(ms as u64);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn extract(gdd: &str) -> LookDescription {
    extract_look_description(gdd).unwrap()
}

fn text_of(look: &LookDescription) -> String {
    look.text
        .as_ref()
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn art(look: Option<&LookDescription>, gdd: Option<&str>) -> Option<String> {
    let gdd = gdd.map(JsString::from);
    art_direction_text(look, gdd.as_ref())
        .unwrap()
        .map(|t| t.to_string_lossy())
}

// ── look description ──

#[test]
fn a_markdown_art_direction_section_is_prose_not_a_contents_listing_codex_2026_09_11_b23() {
    let look = extract(
        "# Game\n## 1. Overview\nSome overview text.\n\n## Art Direction\n### Light\nOne cold sun low on the left; every shadow is a flat band of grey-blue ink.\n### Lines\nNo outlines anywhere: edges come only from the facets of the low-poly cliffs and climbers.\n### Accent\nRust is the only accent colour, and only ropes and anchors carry it.",
    );
    assert!(look.found);
    assert!(text_of(&look).contains("One cold sun"));
    assert!(!text_of(&look).contains("### Light"));
}

#[test]
fn takes_the_art_direction_prose_never_the_table_of_contents() {
    let mut gdd: Vec<String> = [
        "Table of contents",
        "31. The climb",
        "32. Ropes and anchors",
        "33. Look and feel",
        "34. Weather",
        "35. Route editor",
    ]
    .map(str::to_owned)
    .to_vec();
    gdd.extend((0..40).map(|i| format!("filler line {i}")));
    gdd.extend(
        [
            "33. Look and feel",
            "Ink-wash woodblock print: matte low-poly cliffs lit by a single cold sun, ",
            "a grey-blue palette with one rust accent kept for ropes and anchors, and angular ",
            "low-poly climbers with no outlines, drawn as if cut into the same block as the rock.",
        ]
        .map(str::to_owned),
    );
    let look = extract(&gdd.join("\n"));
    assert!(look.found);
    assert!(text_of(&look).contains("matte low-poly cliffs"));
    assert!(!text_of(&look).contains("Weather"));
}

#[test]
fn says_what_is_missing_rather_than_guessing() {
    assert!(!extract("# GDD\nNo art section here.").found);
    assert!(extract("").reason.unwrap().contains("empty"));
}

// ── frame selection ──

#[test]
fn takes_the_newest_frame_from_this_sprints_own_run_under_recordings_only() {
    let dir = Dir::new();
    let body = "x".repeat(2048);
    let old = dir.file("Recordings/old.png", body.as_bytes());
    let fresh = dir.file("Recordings/fresh.png", body.as_bytes());
    let art_file = dir.file("Assets/Art/Prerendered/hero.png", body.as_bytes());
    let start_ms = now_ms() - 60_000.0;
    set_mtime(&old, start_ms - 600_000.0);
    set_mtime(&fresh, start_ms + 1_000.0);
    set_mtime(&art_file, start_ms + 2_000.0);
    let picked = select_gameplay_frame(&dir.text(), start_ms).unwrap();
    assert_eq!(picked.path.as_deref(), Some(fresh.as_str()));
    assert!(!picked.path.unwrap().contains("Prerendered"));
}

#[test]
fn a_frame_whose_mtime_reads_one_kernel_tick_before_the_sprint_start_is_this_sprints_x_7() {
    let dir = Dir::new();
    let frame = dir.file("Recordings/frame.png", "x".repeat(2048).as_bytes());
    let start_ms = now_ms();
    set_mtime(&frame, start_ms - 10.0);
    let picked = select_gameplay_frame(&dir.text(), start_ms).unwrap();
    assert_eq!(picked.path.as_deref(), Some(frame.as_str()));
    set_mtime(&frame, start_ms - FILE_MTIME_TOLERANCE_MS - 20.0);
    let reason = select_gameplay_frame(&dir.text(), start_ms).unwrap().reason;
    assert!(reason.unwrap().contains("captured during this sprint"));
}

#[test]
fn never_picks_a_device_screenshot_after_a_crash_it_shows_the_home_screen() {
    let dir = Dir::new();
    let body = "x".repeat(2048);
    let frame = dir.file("Recordings/playthrough/frame.png", body.as_bytes());
    let device = dir.file(
        "Recordings/device-install/android/screen.png",
        body.as_bytes(),
    );
    let start_ms = now_ms() - 60_000.0;
    set_mtime(&frame, start_ms + 1_000.0);
    set_mtime(&device, start_ms + 2_000.0);
    let picked = select_gameplay_frame(&dir.text(), start_ms).unwrap();
    assert_eq!(picked.path.as_deref(), Some(frame.as_str()));
}

#[test]
fn says_so_when_this_sprint_captured_nothing() {
    let dir = Dir::new();
    let stale = dir.file("Recordings/stale.png", b"x");
    set_mtime(&stale, now_ms() - 86_400_000.0);
    let reason = select_gameplay_frame(&dir.text(), now_ms() - 1000.0)
        .unwrap()
        .reason;
    assert!(reason.unwrap().contains("captured during this sprint"));
}

// ── the judgement ──

#[derive(Default)]
struct Chat {
    reply: Option<&'static str>,
    calls: Cell<usize>,
    sent: std::cell::RefCell<Vec<ConversationMessage>>,
}

#[async_trait(?Send)]
impl IAIProvider for Chat {
    fn name(&self) -> String {
        "scripted".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _: &JsString,
        messages: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        *self.sent.borrow_mut() = messages;
        match self.reply {
            Some(text) => Ok(ProviderResponse {
                text: text.into(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: None,
                served_by: None,
                meta: None,
                auxiliary_usage: None,
            }),
            None => Err(AppError::new("429 rate limited")),
        }
    }
}

fn chat(reply: &'static str) -> Rc<Chat> {
    Rc::new(Chat {
        reply: Some(reply),
        ..Chat::default()
    })
}

fn look() -> LookDescription {
    LookDescription {
        found: true,
        text: Some(
            "ink-wash cliffs in grey-blue and angular low-poly climbers on a rust rope".into(),
        ),
        ..LookDescription::default()
    }
}

fn judge(frame: Option<&str>, provider: Option<(Rc<Chat>, &str)>) -> VisualConformance {
    let frame = FrameSelection {
        path: frame.map(str::to_owned),
        ..FrameSelection::default()
    };
    let provider = provider.map(|(p, n)| (p as Rc<dyn IAIProvider>, n.to_owned()));
    let out: Rc<std::cell::RefCell<Option<VisualConformance>>> = Rc::default();
    let slot = out.clone();
    sb_rt::run(async move {
        let got = start(judge_visual_conformance(look(), frame, provider)).await;
        *slot.borrow_mut() = Some(got.unwrap());
    })
    .unwrap();
    out.take().unwrap()
}

/// The delivery report's block for one look check.
fn report(result: &VisualConformance) -> String {
    let verdict = visual_acceptance(
        result,
        &FrameSelection::default(),
        AcceptanceOptions::default(),
    );
    render_visual_acceptance(Some(&verdict)).to_string_lossy()
}

#[test]
fn asks_the_provider_and_reports_its_one_line_answer() {
    let dir = Dir::new();
    let frame = dir.file("f.png", "x".repeat(64).as_bytes());
    let provider = chat("No — the frame shows an empty sky with one debug label and no cliffs.");
    let result = judge(Some(&frame), Some((provider, "claude")));
    assert_eq!(result.status, VisualCheckStatus::Checked);
    assert!(result.detail.to_string_lossy().contains("empty sky"));
    assert_eq!(result.provider.as_deref(), Some("claude"));
}

#[test]
fn declares_a_jpeg_frame_as_image_jpeg_by_its_bytes_cmp_18() {
    let dir = Dir::new();
    let frame = dir.file("f.jpg", &[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46]);
    let provider = chat("Cliffs, as described.\nMATCH: yes");
    judge(Some(&frame), Some((provider.clone(), "claude")));
    let sent = provider.sent.borrow();
    let ConversationMessage::User(message) = &sent[0] else {
        panic!("not a user message");
    };
    let UserContent::Blocks(blocks) = &message.content else {
        panic!("not blocks");
    };
    assert!(matches!(
        &blocks[1],
        MessageContent::Image { source: ImageSource::Base64 { media_type, .. } }
            if media_type == "image/jpeg"
    ));
    let kind = |path: &str, bytes: Option<&[u8]>| frame_media_type(path, bytes).unwrap();
    assert_eq!(kind("frame.png", Some(&[0xff, 0xd8, 0xff])), "image/jpeg");
    assert_eq!(kind("frame.jpeg", None), "image/jpeg");
    assert_eq!(
        kind("frame.png", Some(&[0x89, 0x50, 0x4e, 0x47])),
        "image/png"
    );
}

#[test]
fn a_frame_over_the_providers_image_limit_is_not_sent_and_says_so_by_its_size_cmp_18() {
    let dir = Dir::new();
    let limit: usize = 5 * 1024 * 1024;
    let mut bytes = vec![0_u8; limit + 1];
    bytes[..4].copy_from_slice(&[0x89, 0x50, 0x4e, 0x47]);
    let frame = dir.file("huge.png", &bytes);
    let provider = chat("Cliffs.\nMATCH: yes");
    let result = judge(Some(&frame), Some((provider.clone(), "claude")));
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(result.status, VisualCheckStatus::NotChecked);
    assert_eq!(result.reason, Some(VisualNotMeasuredReason::FrameTooLarge));
    assert!(result.detail.to_string_lossy().contains("MB"));
    assert_eq!(MAX_VISION_FRAME_BYTES, limit as u64);
    std::fs::write(&frame, &bytes[..limit]).unwrap();
    let at_limit = judge(Some(&frame), Some((provider, "claude")));
    assert_eq!(at_limit.status, VisualCheckStatus::Checked);
}

#[test]
fn reads_the_match_line_as_the_verdict_and_renders_it_no_line_no_verdict_2026_09_10() {
    let dir = Dir::new();
    let frame = dir.file("f.png", "x".repeat(64).as_bytes());
    let no = judge(
        Some(&frame),
        Some((
            chat("The frame shows an empty sky, no climbers.\nMATCH: no"),
            "claude",
        )),
    );
    assert_eq!(no.status, VisualCheckStatus::Checked);
    assert_eq!(no.matches, Some(false));
    assert_eq!(no.detail, "The frame shows an empty sky, no climbers.");
    assert!(report(&no).contains("NO MATCH — The frame shows an empty sky"));
    let yes = judge(
        Some(&frame),
        Some((
            chat("MATCH: yes\nLow-poly climbers on a grey-blue cliff, as described."),
            "claude",
        )),
    );
    assert_eq!(yes.matches, Some(true));
    assert_eq!(
        yes.detail,
        "Low-poly climbers on a grey-blue cliff, as described."
    );
    let none = judge(Some(&frame), Some((chat("Looks about right."), "claude")));
    assert_eq!(none.matches, None);
}

#[test]
fn never_passes_silently_when_there_is_no_vision_provider() {
    let dir = Dir::new();
    let frame = dir.file("f.png", b"x");
    let result = judge(Some(&frame), None);
    assert_eq!(result.status, VisualCheckStatus::NotChecked);
    assert!(
        result
            .detail
            .to_string_lossy()
            .contains("no configured provider reports vision")
    );
    assert!(report(&result).contains("⚠️"));
}

#[test]
fn reports_a_provider_failure_as_not_checked_not_as_a_pass() {
    let dir = Dir::new();
    let frame = dir.file("f.png", b"x");
    let result = judge(Some(&frame), Some((Rc::new(Chat::default()), "openai")));
    assert_eq!(result.status, VisualCheckStatus::NotChecked);
    assert!(result.detail.to_string_lossy().contains("429"));
}

// ── the art direction a gate judges against ──

#[test]
fn extracts_a_short_explicit_brief_instead_of_falling_back_to_the_whole_document() {
    let gdd = "## Art Direction\nMinimalist flat geometric art: use solid colored squares.\n";
    let look = extract(gdd);
    assert!(look.found);
    assert!(text_of(&look).contains("solid colored squares"));
    assert_eq!(art(Some(&look), Some(gdd)), Some(text_of(&look)));
    let long = format!(
        "## Art Direction\n{}\n",
        "Hand-painted watercolour backdrops with visible brush texture, warm ochre and teal, soft edges everywhere and no hard outlines. ".repeat(3)
    );
    let found = extract(&long);
    assert!(found.found);
    assert_eq!(art(Some(&found), Some(&long)), Some(text_of(&found)));
    assert_eq!(art(None, None), None);
}

#[test]
fn stops_at_the_next_heading_keeps_a_one_word_brief_and_ignores_generic_verbs_codex_2026_09_11_i10()
{
    let art_first = extract(
        "## Art Direction\nRich hand-painted watercolor environments and detailed painted characters.\n## Gameplay\nSolve geometric puzzles.",
    );
    assert!(art_first.found);
    assert!(!text_of(&art_first).contains("geometric puzzles"));

    let empty = "## Art Direction\n## Gameplay\nSolve geometric puzzles.";
    let empty_look = extract(empty);
    assert!(!text_of(&empty_look).contains("geometric puzzles"));
    assert_eq!(art(Some(&empty_look), Some(empty)), None);

    let parent = extract(
        "## Art Direction\n### Palette\nWarm ochre everywhere.\n# Part Two\nSolve geometric puzzles.",
    );
    assert!(text_of(&parent).contains("Warm ochre"));
    assert!(!text_of(&parent).contains("geometric puzzles"));

    let mono = extract("## Art Direction\nMonochrome.\n");
    assert!(mono.found);
    assert!(text_of(&mono).contains("Monochrome"));

    let gameplay = "Players look for geometric clues. Levels are timed.";
    assert_eq!(art(Some(&extract(gameplay)), Some(gameplay)), None);
    let both = "Players look for geometric clues. Use richly painted watercolor environments.";
    let text = art(Some(&extract(both)), Some(both)).unwrap();
    assert!(text.contains("watercolor"));
    assert!(!text.contains("geometric clues"));
}

#[test]
fn a_numbered_heading_a_subheading_only_body_and_an_inline_brief_codex_2026_09_11_k11() {
    let numbered = "1. ART DIRECTION\n2. GAMEPLAY\nSolve geometric puzzles.\nReach the exit.";
    let look = extract(numbered);
    assert!(!text_of(&look).contains("geometric puzzles"));
    assert_eq!(art(Some(&look), Some(numbered)), None);
    assert!(!extract("## Art Direction\n### Palette and references\n## Gameplay").found);
    let inline = extract("## Art Direction: Richly painted watercolor environments.\n## Gameplay");
    assert!(inline.found);
    assert!(text_of(&inline).contains("watercolor"));
}

#[test]
fn never_hands_gameplay_vocabulary_to_the_style_check_codex_2026_09_11_h13() {
    let gdd = "## Gameplay\nSolve geometric puzzles.\n## Art Direction\nRich hand-painted watercolor environments and detailed painted characters.";
    let look = extract(gdd);
    assert!(look.found);
    let text = art(Some(&look), Some(gdd)).unwrap();
    assert!(text.contains("watercolor"));
    assert!(!text.contains("geometric puzzles"));

    let none = "Solve geometric puzzles. Levels are procedurally generated.";
    assert_eq!(art(Some(&extract(none)), Some(none)), None);
    let inline = "Solve geometric puzzles. The art style is flat, minimal, solid colours only.";
    let text = art(Some(&extract(inline)), Some(inline)).unwrap();
    assert!(text.contains("flat, minimal"));
    assert!(!text.contains("geometric puzzles"));
}

// ── what a brief is, and what a heading is ──

#[test]
fn a_mixed_case_numbered_heading_ends_the_section_too() {
    let look = extract("1. Art Direction\n2. Gameplay\nSolve geometric puzzles.\nReach the exit.");
    assert!(!look.found);
}

#[test]
fn a_numbered_heading_that_opens_with_a_non_ascii_capital_ends_the_section_too() {
    let look = extract(
        "1. Art Direction\nHand-painted watercolour landscapes in soft pastel tones.\n2. Écrans\nLe menu principal affiche un bouton Jouer.",
    );
    assert!(look.found);
    assert_eq!(
        text_of(&look),
        "Hand-painted watercolour landscapes in soft pastel tones."
    );
}

#[test]
fn a_horizontal_rule_is_not_substantive_prose() {
    let look = extract("## Art Direction\n### Palette and references\n---\n## Gameplay\nJump.");
    assert!(!look.found);
}

#[test]
fn an_all_caps_instruction_is_an_instruction_not_a_heading() {
    let text = art(
        None,
        Some("MINIMALIST FLAT GEOMETRIC ART: USE SOLID COLORED SQUARES."),
    )
    .unwrap();
    assert!(text.contains("SOLID COLORED SQUARES"));
    assert_eq!(art(None, Some("1. ART DIRECTION")), None);
}

#[test]
fn a_brief_written_into_the_heading_is_kept_beside_the_body() {
    let look =
        extract("## Art Direction: Monochrome.\nUse circles and squares.\n## Gameplay\nJump.");
    assert!(look.found);
    assert!(text_of(&look).contains("Monochrome"));
    assert!(text_of(&look).contains("circles and squares"));
}

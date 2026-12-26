//! `sprite-generate.test.ts`, case for case (the sprite `.meta` cases are in `sprite_meta_keep`).

#![allow(clippy::unwrap_used)]

mod sprite_common;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_unity::agents::tools::unity::sprite_generate::{
    SPRITE_SHAPES, encode_png, is_png_named, sprite_meta,
};
use sprite_common::{
    PNG_SIGNATURE, Project, drawn, execute, is_error, png_size, procedural_tool, said,
};

fn run(project: &Project, input: &str) -> (bool, String) {
    let result = execute(&procedural_tool(), input, project.context());
    (is_error(&result), said(&result))
}

fn ok(project: &Project, input: &str) -> String {
    let (failed, content) = run(project, input);
    assert!(!failed, "{input}: {content}");
    content
}

fn includes(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|w| w == part)
}

#[test]
fn produces_a_valid_png_with_the_right_dimensions() {
    let png = encode_png(8, 8, &[255; 8 * 8 * 4]).unwrap();
    assert_eq!(png[..8], PNG_SIGNATURE);
    assert_eq!(png_size(&png), (8, 8));
    assert!(includes(&png, b"IDAT"));
    assert!(includes(&png, b"IEND"));
}

/// A shaded disc of 128 pixels: Node's `deflateSync(raw, { level: 9 })` gives 803 bytes and its
/// level 1 gives 1194. The streams are not the same, but the file is no larger than such a one.
#[test]
fn compresses_a_picture_about_as_well_as_node_does() {
    let mut rgba = Vec::new();
    for y in 0_i32..128 {
        for x in 0_i32..128 {
            let inside = (x - 64).pow(2) + (y - 64).pow(2) < 3600;
            rgba.extend(if inside {
                [200, 90, y as u8, 255]
            } else {
                [0; 4]
            });
        }
    }
    // The signature, the header chunk, the end chunk and the frame of the data chunk.
    let around = 8 + 25 + 12 + 12;
    let data = encode_png(128, 128, &rgba).unwrap().len() - around;
    assert!(data < 803 * 5 / 4, "{data}");
}

#[test]
fn rejects_a_mismatched_buffer() {
    let error = encode_png(4, 4, &[0; 10]).unwrap_err();
    assert!(error.to_string().contains("mismatch"), "{error}");
}

#[test]
fn writes_a_png_and_a_sprite_meta_under_assets() {
    let project = Project::new();
    ok(
        &project,
        r##"{"name":"Signpost","shape":"arrow","color":"#ff5500"}"##,
    );

    let rel = "Assets/Art/Generated/Signpost.png";
    assert!(project.exists(rel));
    let png = project.bytes(rel);
    assert_eq!(png[..4], PNG_SIGNATURE[..4]);
    assert_eq!(png_size(&png), (64, 64));

    let meta = project.text(&format!("{rel}.meta"));
    assert!(meta.contains("textureType: 8"), "{meta}");
    assert!(meta.contains("spriteMode: 1"), "{meta}");
    let guid = sb_js::Regex::new("guid: [0-9a-f]{32}", "")
        .unwrap()
        .test(&meta)
        .unwrap();
    assert!(guid, "{meta}");
}

#[test]
fn is_deterministic_in_shape_and_colour_when_only_a_name_is_given() {
    let project = Project::new();
    let rel = "Assets/Art/Generated/DateBasket.png";
    let first = ok(&project, r#"{"name":"DateBasket"}"#);
    let png1 = project.bytes(rel);
    ok(&project, r#"{"name":"DateBasket"}"#);
    let png2 = project.bytes(rel);
    // Same name: same shape, same palette, byte-identical render.
    assert_eq!(png1, png2);
    assert!(first.contains("shape triangle"), "{first}");
}

#[test]
fn refuses_names_that_would_escape_or_collide_weirdly() {
    let project = Project::new();
    for bad in [
        "../evil",
        "",
        "1startsWithDigit",
        "sp ace",
        "Goods/../../evil",
    ] {
        let (failed, content) = run(&project, &format!(r#"{{"name":"{bad}"}}"#));
        assert!(failed, "name {bad}: {content}");
    }
}

#[test]
fn a_name_carrying_a_directory_a_whole_assets_path_or_a_png_suffix_lands_where_it_says() {
    let project = Project::new();
    ok(
        &project,
        r#"{"name":"Goods/Saddlebag","path":"Assets/Art"}"#,
    );
    assert!(project.exists("Assets/Art/Goods/Saddlebag.png"));
    ok(&project, r#"{"name":"Assets/Art/Generated/SpiceJar.png"}"#);
    assert!(project.exists("Assets/Art/Generated/SpiceJar.png"));
    ok(
        &project,
        r#"{"path":"Assets/Art/Generated","batch":[{"name":"SaltBlock.png"},{"name":"Charts/Compass"}]}"#,
    );
    assert!(project.exists("Assets/Art/Generated/SaltBlock.png"));
    assert!(project.exists("Assets/Art/Generated/Charts/Compass.png"));
}

#[test]
fn a_bare_name_that_names_an_existing_placeholder_elsewhere_overwrites_that_placeholder() {
    let project = Project::new();
    let flat = encode_png(16, 16, &[200; 16 * 16 * 4]).unwrap();
    let placeholder = "Assets/Art/Props/Waystone.png";
    project.mkdir("Assets/Art/Props");
    project.put(placeholder, &flat);
    let generated = "Assets/Art/Generated/Waystone.png";

    let content = ok(&project, r#"{"name":"Waystone","acceptPlaceholder":true}"#);
    assert!(
        content.contains("Redirected to Assets/Art/Props/Waystone.png"),
        "{content}"
    );
    assert!(!project.exists(generated));
    assert_ne!(project.bytes(placeholder), flat);

    // Two placeholders with the stem: refused with both paths, nothing written.
    let second = "Assets/Art/Other/Waystone.png";
    project.mkdir("Assets/Art/Other");
    project.put(second, &flat);
    let (failed, content) = run(&project, r#"{"name":"Waystone","acceptPlaceholder":true}"#);
    assert!(failed, "{content}");
    assert!(
        content.contains("Assets/Art/Other/Waystone.png"),
        "{content}"
    );
    assert!(!project.exists(generated));

    // Batch items are redirected the same way.
    std::fs::remove_file(project.path(second)).unwrap();
    ok(
        &project,
        r#"{"batch":[{"name":"Waystone"},{"name":"Fresh"}],"acceptPlaceholder":true}"#,
    );
    assert!(!project.exists(generated));
    assert!(project.exists("Assets/Art/Generated/Fresh.png"));
}

#[test]
fn finds_the_same_stem_placeholder_in_a_native_windows_path_too() {
    assert!(is_png_named(
        r"C:\Game\Assets\Art\Props\Waystone.png",
        "Waystone"
    ));
    assert!(is_png_named(
        "/game/Assets/Art/Props/Waystone.png",
        "Waystone"
    ));
    assert!(!is_png_named(
        r"C:\Game\Assets\Art\OldWaystone.png",
        "Waystone"
    ));
    assert!(!is_png_named(
        r"C:\Game\Assets\Waystone.png\Other.png",
        "Waystone"
    ));
}

#[test]
fn a_batch_item_may_name_its_target_as_path_or_file_and_one_malformed_item_is_skipped() {
    let project = Project::new();
    let content = ok(
        &project,
        r#"{"batch":[{"path":"Assets/Art/Generated/SaltBlock.png"},{"name":""},{"file":"Charts/Compass"}],"acceptPlaceholder":true}"#,
    );
    assert!(project.exists("Assets/Art/Generated/SaltBlock.png"));
    assert!(project.exists("Assets/Art/Generated/Charts/Compass.png"));
    assert!(content.contains("1 item(s) skipped"), "{content}");
    let (failed, content) = run(&project, r#"{"batch":[{"name":""},{"name":"1bad"}]}"#);
    assert!(failed, "{content}");
    assert!(content.contains("no usable batch item"), "{content}");
}

#[test]
fn refuses_output_outside_assets() {
    let project = Project::new();
    let (failed, content) = run(&project, r#"{"name":"Signpost","path":"SomewhereElse"}"#);
    assert!(failed, "{content}");
    assert!(content.contains("Assets"), "{content}");
}

#[test]
fn honours_read_only_mode() {
    let project = Project::new();
    let context = ToolContext {
        read_only: true,
        ..project.context()
    };
    let result = execute(&procedural_tool(), r#"{"name":"Signpost"}"#, context);
    assert!(is_error(&result), "{}", said(&result));
}

#[test]
fn clamps_size_and_rejects_bad_colours() {
    let project = Project::new();
    ok(&project, r#"{"name":"Big","size":4096}"#);
    let png = project.bytes("Assets/Art/Generated/Big.png");
    assert_eq!(png_size(&png).0, 256);

    let (failed, content) = run(&project, r#"{"name":"Bad","color":"red"}"#);
    assert!(failed, "{content}");
}

#[test]
fn every_shape_renders_some_non_transparent_pixels() {
    let project = Project::new();
    for shape in SPRITE_SHAPES {
        let name = format!("Shape_{shape}");
        ok(
            &project,
            &format!(r#"{{"name":"{name}","shape":"{shape}","size":32}}"#),
        );
        let png = project.bytes(&format!("Assets/Art/Generated/{name}.png"));
        // A degenerate (all-transparent) render would deflate to a tiny file.
        assert!(png.len() > 120, "{shape}");
    }
}

#[test]
fn accepts_a_custom_output_dir_under_assets() {
    let project = Project::new();
    let sprites = "Assets/Modules/CampModule/Sprites";
    project.mkdir(sprites);
    project.put(&format!("{sprites}/keep.txt"), "x");
    ok(
        &project,
        &format!(r#"{{"name":"TentFlap","path":"{sprites}"}}"#),
    );
    assert!(project.exists(&format!("{sprites}/TentFlap.png")));
}

// ---- the procedural path never draws over art that is not a stand-in --------------------------------
const GATE: &str = "Assets/Art/Generated/Gate.png";

fn gate_project() -> Project {
    let project = Project::new();
    project.mkdir("Assets/Art/Generated");
    project
}

#[test]
fn keeps_the_drawn_sprite_and_its_meta_however_it_is_asked() {
    let rows = [
        ("no provider", r#"{"name":"Gate"}"#),
        (
            "provider procedural",
            r#"{"name":"Gate","provider":"procedural","acceptPlaceholder":true}"#,
        ),
        ("a batch item", r#"{"batch":[{"name":"Gate"}]}"#),
    ];
    for (label, input) in rows {
        let project = gate_project();
        let art = drawn(32);
        project.put(GATE, &art);
        let meta = sprite_meta("0123456789abcdef0123456789abcdef");
        let meta_path = format!("{GATE}.meta");
        project.put(&meta_path, &meta);

        let (_, content) = run(&project, input);

        assert_eq!(project.bytes(GATE), art, "{label}");
        assert_eq!(project.text(&meta_path), meta, "{label}");
        assert!(content.contains("KEPT"), "{label}: {content}");
    }
}

#[test]
fn keeps_a_file_it_cannot_read_as_a_png() {
    let project = gate_project();
    project.put(GATE, "not a png");
    let (failed, content) = run(&project, r#"{"name":"Gate"}"#);
    assert!(failed, "{content}");
    assert_eq!(project.text(GATE), "not a png");
}

#[test]
fn still_redraws_its_own_small_shape_and_keeps_it_once_painted_over() {
    let project = gate_project();
    let own = r#"{"name":"Gate","size":16,"shape":"star"}"#;
    ok(&project, own);
    ok(
        &project,
        r##"{"name":"Gate","size":16,"shape":"star","color":"#112233"}"##,
    );

    let painted = drawn(16);
    project.put(GATE, &painted);
    let (failed, content) = run(&project, own);
    assert!(failed, "{content}");
    assert_eq!(project.bytes(GATE), painted);
}

//! `agents/tools/unity/meta-file-utils.test.ts`.

#![allow(clippy::unwrap_used)]

use std::fs;

use sb_codeintel::agents::tools::unity::meta_file_utils::*;
use sb_replay::TempDir;

const GUID: &str = "0123456789abcdef0123456789abcdef";

/// A project reachable by two names: its real directory and a symlink to it.
fn linked_project() -> (TempDir, String, String) {
    let base = TempDir::new().unwrap();
    let real = format!("{}/project", base.path());
    let link = format!("{}/link", base.path());
    fs::create_dir_all(format!("{real}/Assets")).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    (base, real, link)
}

#[test]
fn accepts_a_real_file_path_when_the_project_is_given_by_its_symlink() {
    let (_base, real, link) = linked_project();
    let file = format!("{real}/Assets/Levels/Quarry.unity");
    assert!(should_generate_meta(&file, &link));
}

#[test]
fn accepts_a_symlinked_file_path_when_the_project_is_given_by_its_real_path() {
    let (_base, real, link) = linked_project();
    assert!(should_generate_meta(
        &format!("{link}/Assets/Art/Anvil.png"),
        &real
    ));
}

#[test]
fn still_refuses_what_is_outside_assets_in_either_form() {
    let (_base, real, link) = linked_project();
    for file in [
        "ProjectSettings/x.asset",
        "Assets/Library/x.png",
        "Assets/x.png.meta",
        "../elsewhere/Assets/x.png",
    ] {
        let file = sb_js::path::join(&[&real, file]);
        assert!(!should_generate_meta(&file, &link), "{file}");
    }
}

#[test]
fn does_not_need_the_project_to_exist() {
    assert!(should_generate_meta(
        "/nowhere/proj/Assets/a.cs",
        "/nowhere/proj"
    ));
    assert!(!should_generate_meta(
        "/nowhere/other/Assets/a.cs",
        "/nowhere/proj"
    ));
}

fn template(importer: AssetImporter) -> impl Fn(&str) -> String {
    move |guid| {
        format!(
            "fileFormatVersion: 2\nguid: {guid}\n{}:\n  externalObjects: {{}}\n  textureType: 8\n  spritePixelsToUnits: 100\n",
            importer.name()
        )
    }
}

fn authored_sprite() -> String {
    let guid = format!("guid: {GUID}");
    [
        "fileFormatVersion: 2",
        &guid,
        "TextureImporter:",
        "  externalObjects: {}",
        "  spriteMode: 2",
        "  alignment: 9",
        "  spritePivot: {x: 0.25, y: 0}",
        "  spritePixelsToUnits: 16",
        "  textureType: 8",
        "  spriteSheet:",
        "    sprites:",
        "    - name: Hero_0",
        "      rect: {x: 0, y: 0, width: 32, height: 32}",
        "    - name: Hero_1",
        "      rect: {x: 32, y: 0, width: 32, height: 32}",
        "",
    ]
    .join("\n")
}

fn meta_file(content: Option<&str>) -> (TempDir, String) {
    let base = TempDir::new().unwrap();
    let path = format!("{}/Hero.png.meta", base.path());
    if let Some(content) = content {
        fs::write(&path, content).unwrap();
    }
    (base, path)
}

fn write(path: &str, importer: AssetImporter, image: Option<(f64, f64)>) -> ImporterMetaResult {
    let options = ImporterMetaOptions {
        image: image.map(|(width, height)| ImageSize { width, height }),
    };
    write_importer_meta(path, importer, &template(importer), options).unwrap()
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap()
}

fn kept() -> ImporterMetaResult {
    ImporterMetaResult {
        guid: GUID.to_owned(),
        kept: true,
        reason: None,
    }
}

const SECOND_RECT: &str = "rect: {x: 32, y: 0, width: 32, height: 32}";
const WIDE_RECT: &str = "rect: {x: 512, y: 0, width: 512, height: 512}";
const TEXTURE: AssetImporter = AssetImporter::TextureImporter;

#[test]
fn a_texture_importer_meta_with_ppu_16_survives_byte_for_byte() {
    let (_base, path) = meta_file(Some(&authored_sprite()));
    assert_eq!(write(&path, TEXTURE, None), kept());
    assert_eq!(read(&path), authored_sprite());
}

#[test]
fn only_texture_type_is_enforced_on_a_texture_importer() {
    let plain = authored_sprite().replace("  textureType: 8", "  textureType: 0");
    let (_base, path) = meta_file(Some(&plain));
    assert!(write(&path, TEXTURE, None).kept);
    assert_eq!(read(&path), authored_sprite());
}

#[test]
fn model_and_audio_importer_metas_are_kept_untouched() {
    for importer in [AssetImporter::ModelImporter, AssetImporter::AudioImporter] {
        let authored = format!(
            "fileFormatVersion: 2\nguid: {GUID}\n{}:\n  externalObjects: {{}}\n  globalScale: 0.01\n  loadType: 1\n",
            importer.name()
        );
        let (_base, path) = meta_file(Some(&authored));
        assert_eq!(write(&path, importer, None), kept());
        assert_eq!(read(&path), authored);
    }
}

#[test]
fn guard_a_meta_of_the_wrong_importer_type_is_replaced_with_its_guid() {
    let other =
        format!("fileFormatVersion: 2\nguid: {GUID}\nDefaultImporter:\n  externalObjects: {{}}\n");
    let replaced = ImporterMetaResult {
        kept: false,
        ..kept()
    };
    let (_base, path) = meta_file(Some(&other));
    assert_eq!(write(&path, TEXTURE, None), replaced);
    assert_eq!(read(&path), template(TEXTURE)(GUID));
    let model = AssetImporter::ModelImporter;
    let (_base2, path2) = meta_file(Some(&authored_sprite()));
    assert_eq!(write(&path2, model, None), replaced);
    assert_eq!(read(&path2), template(model)(GUID));
}

#[test]
fn sprite_mode_0_becomes_1_and_with_slices_2() {
    let (head, _) = authored_sprite()
        .split_once("    sprites:\n")
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    let no_slices =
        format!("{head}    sprites: []\n").replace("  spriteMode: 2", "  spriteMode: 0");
    assert!(no_slices.contains("spriteMode: 0"));
    assert!(!no_slices.contains("rect:"));
    let (_base, path) = meta_file(Some(&no_slices));
    assert_eq!(write(&path, TEXTURE, None), kept());
    assert_eq!(
        read(&path),
        no_slices.replace("  spriteMode: 0", "  spriteMode: 1")
    );

    let zero = authored_sprite().replace("  spriteMode: 2", "  spriteMode: 0");
    let (_base2, with_slices) = meta_file(Some(&zero));
    assert!(write(&with_slices, TEXTURE, None).kept);
    assert_eq!(read(&with_slices), authored_sprite());
}

#[test]
fn a_1024_wide_sheet_regenerated_at_512_falls_back_to_the_template() {
    let wide = authored_sprite().replace(SECOND_RECT, WIDE_RECT);
    let (_base, path) = meta_file(Some(&wide));
    let r = write(&path, TEXTURE, Some((512.0, 512.0)));
    assert_eq!(r.guid, GUID);
    assert!(!r.kept);
    assert!(
        r.reason
            .unwrap()
            .contains("1 of 2 sprite-sheet slices no longer fit the regenerated 512×512 image")
    );
    assert_eq!(read(&path), template(TEXTURE)(GUID));
}

#[test]
fn guard_a_sheet_whose_slices_still_fit_is_kept() {
    let (_base, path) = meta_file(Some(&authored_sprite()));
    assert_eq!(write(&path, TEXTURE, Some((64.0, 32.0))), kept());
    assert_eq!(read(&path), authored_sprite());
    let wide = authored_sprite().replace(SECOND_RECT, WIDE_RECT);
    let (_base2, path2) = meta_file(Some(&wide));
    assert!(write(&path2, TEXTURE, None).kept);
}

#[test]
fn guard_no_meta_or_no_guid_gets_the_template_with_a_fresh_guid() {
    let (_base, path) = meta_file(None);
    let r = write(&path, TEXTURE, None);
    assert!(!r.kept);
    assert_eq!(r.guid.chars().count(), 32);
    assert!(
        r.guid
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert_eq!(read(&path), template(TEXTURE)(&r.guid));
    let (_base2, no_guid) = meta_file(Some(
        "fileFormatVersion: 2\nTextureImporter:\n  textureType: 8\n",
    ));
    assert!(!write(&no_guid, TEXTURE, None).kept);
}

//! `tests/vault/path-policy.binary.test.ts`.

#![allow(clippy::unwrap_used, clippy::panic)]

mod w4;

use std::fs;

use sb_retrieval::vault::path_policy::{
    IndexableFileInfo, get_indexable_file_info, has_symlink_ancestor, is_likely_binary_file,
};
use sb_rt::run;
use w4::vaults::Folder;

/// `symlinkSync`, on either system.
fn symlink(
    target: impl AsRef<std::path::Path>,
    link: impl AsRef<std::path::Path>,
) -> std::io::Result<()> {
    sb_log::node_fs::symlink(
        target.as_ref().to_str().unwrap(),
        link.as_ref().to_str().unwrap(),
    )
}

fn is_binary(name: &'static str, bytes: &[u8]) -> bool {
    let folder = Folder::new();
    fs::write(folder.path(name), bytes).unwrap();
    let found = std::rc::Rc::new(std::cell::Cell::new(None));
    let out = found.clone();
    run(async move {
        out.set(Some(
            is_likely_binary_file(&folder.path(name)).await.unwrap(),
        ));
    })
    .unwrap();
    found.get().unwrap()
}

#[test]
fn flags_a_nul_byte_as_binary() {
    let mut bytes = b"{\"a\":1}".to_vec();
    bytes.push(0);
    bytes.extend([0x41; 64]);
    assert!(is_binary("blob.json", &bytes));
}

#[test]
fn flags_non_utf8_noise_as_binary() {
    let bytes: Vec<u8> = (0..256).map(|i| if i < 32 { 0x41 } else { 0x80 }).collect();
    assert!(is_binary("noise.bin", &bytes));
}

#[test]
fn does_not_flag_ascii_text() {
    let text = "# Hello\n\nthis is a normal markdown file with text.\n";
    assert!(!is_binary("plain.md", text.as_bytes()));
}

#[test]
fn does_not_flag_turkish_markdown() {
    let text = "# Başlık\n\nÖğrenci işleri için günlük güncellemeler.\n\
                Şu anda çalışmakta olan özelliklerin hepsini gözden geçiriyoruz.\n\
                Açıklama: bu dosya tamamen geçerli UTF-8 Türkçe markdown olmalıdır.\n";
    assert!(!is_binary("tr.md", text.as_bytes()));
}

#[test]
fn does_not_flag_japanese_markdown() {
    let text = "# プロジェクト\n\nこれは日本語のマークダウンファイルです。\n\
                内容は通常のテキストですが、ほとんどのバイトが高位バイト範囲にあります。\n";
    assert!(!is_binary("jp.md", text.as_bytes()));
}

#[test]
fn does_not_flag_chinese_markdown() {
    let text = "# 项目说明\n\n这是一个用中文写的 markdown 文件，全部都是合法的 UTF-8 文本。\n";
    assert!(!is_binary("cn.md", text.as_bytes()));
}

#[test]
fn does_not_flag_a_few_high_bytes() {
    let text = "# Title\n\nA quick note about café and résumé.\n";
    assert!(!is_binary("mixed.md", text.as_bytes()));
}

/// The reason `get_indexable_file_info` refuses `rel` for.
fn refused(folder: Folder, rel: &'static str) {
    let expected = if rel.ends_with(".json") {
        "binary-content"
    } else {
        "symlink-ancestor"
    };
    run(async move {
        match get_indexable_file_info(&folder.root, rel).await.unwrap() {
            IndexableFileInfo::Refused { reason, .. } => assert_eq!(reason, expected),
            IndexableFileInfo::Ok { .. } => panic!("{rel} was let through"),
        }
    })
    .unwrap();
}

#[test]
fn indexable_info_says_binary_content_for_a_binary_file() {
    let folder = Folder::new();
    let mut bytes = vec![0; 32];
    bytes.extend(b"{\"a\":1}");
    fs::write(folder.path("blob.json"), bytes).unwrap();
    refused(folder, "blob.json");
}

/// A vault with `linked` pointing at a folder outside it, which holds `leak.md`.
fn linked() -> (Folder, Folder) {
    let (vault, elsewhere) = (Folder::new(), Folder::new());
    symlink(&elsewhere.root, vault.path("linked")).unwrap();
    elsewhere.write("leak.md", "# leak");
    (vault, elsewhere)
}

fn has_link(folder: &Folder, rel: &str) -> bool {
    let (root, at) = (folder.root.clone(), folder.path(rel));
    let found = std::rc::Rc::new(std::cell::Cell::new(None));
    let out = found.clone();
    run(async move { out.set(Some(has_symlink_ancestor(&root, &at).await)) }).unwrap();
    found.get().unwrap()
}

#[test]
fn detects_a_symlinked_intermediate_directory() {
    let (vault, _elsewhere) = linked();
    assert!(has_link(&vault, "linked/leak.md"));
}

#[test]
fn a_normal_nested_path_has_no_symlink_ancestor() {
    let vault = Folder::new();
    vault.write("a/b/note.md", "# note");
    assert!(!has_link(&vault, "a/b/note.md"));
}

#[test]
fn indexable_info_refuses_files_under_a_symlinked_directory() {
    let (vault, _elsewhere) = linked();
    refused(vault, "linked/leak.md");
}

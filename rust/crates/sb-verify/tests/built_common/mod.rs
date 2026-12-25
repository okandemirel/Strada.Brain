//! Fixtures the delivery-measurement tests share: invented projects in the file shapes Unity
//! reads, and the PNG and WAV bytes the TypeScript tests build.

#![allow(dead_code, clippy::unwrap_used)]

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use flate2::{Compression, write::ZlibEncoder};
use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedReport, assess_built_as_specified,
};

pub const HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";

/// A fresh folder, without `Assets/`.
pub fn bare() -> TempDir {
    TempDir::new().unwrap()
}

pub fn project() -> TempDir {
    let root = bare();
    fs::create_dir_all(root.join("Assets")).unwrap();
    root
}

pub fn write(root: &TempDir, rel: &str, body: impl AsRef<[u8]>) {
    let path = PathBuf::from(root.join(rel));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// A file plus, for assets, the .meta sidecar carrying its guid.
pub fn put(root: &TempDir, rel: &str, body: impl AsRef<[u8]>, guid: &str) {
    write(root, rel, body);
    write(
        root,
        &format!("{rel}.meta"),
        format!("fileFormatVersion: 2\nguid: {guid}\n"),
    );
}

/// `(path, enabled)` in build order.
pub fn build_settings(root: &TempDir, scenes: &[(&str, bool)]) {
    let body: String = scenes
        .iter()
        .enumerate()
        .map(|(i, (path, enabled))| {
            format!(
                "  - enabled: {}\n    path: {path}\n    guid: {i:a>32}\n",
                u8::from(*enabled)
            )
        })
        .collect();
    write(
        root,
        "ProjectSettings/EditorBuildSettings.asset",
        format!("EditorBuildSettings:\n  m_Scenes:\n{body}"),
    );
}

pub fn assess_with(root: &TempDir, opts: &AssessOptions) -> BuiltAsSpecifiedReport {
    assess_built_as_specified(&root.path(), None, opts).unwrap()
}

pub fn assess(root: &TempDir) -> BuiltAsSpecifiedReport {
    assess_with(root, &AssessOptions::default())
}

pub fn directed(art_direction: &str) -> AssessOptions {
    AssessOptions {
        art_direction: Some(art_direction.to_owned()),
        ..AssessOptions::default()
    }
}

pub fn budget(walk_budget: usize) -> AssessOptions {
    AssessOptions {
        walk_budget: Some(walk_budget),
        ..AssessOptions::default()
    }
}

pub fn refusal(report: &BuiltAsSpecifiedReport) -> &str {
    report.refusal.as_deref().expect("a refusal")
}

pub fn deflate(data: &[u8], level: Compression) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = u32::MAX;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    c ^ u32::MAX
}

fn be(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap().to_be_bytes()
}

/// A standalone PNG chunk: length, type, data, crc.
pub fn png_chunk(kind: &str, data: &[u8]) -> Vec<u8> {
    let body = [kind.as_bytes(), data].concat();
    [&be(data.len())[..], &body, &crc32(&body).to_be_bytes()].concat()
}

pub fn png_ihdr(width: usize, height: usize, interlace: u8) -> Vec<u8> {
    [&be(width)[..], &be(height), &[8, 6, 0, 0, interlace]].concat()
}

pub fn png_file(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    for chunk in chunks {
        out.extend_from_slice(chunk);
    }
    out
}

/// A valid RGBA PNG: flat colour compresses to a few hundred bytes, noise does not.
pub fn png(width: usize, height: usize, kind: &str) -> Vec<u8> {
    let stride = width * 4 + 1;
    let mut raw = vec![0_u8; stride * height];
    let mut seed: u64 = 7;
    for y in 0..height {
        for x in 0..width * 4 {
            // The original multiplies in doubles, which round above 2^53.
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            {
                seed = ((seed as f64 * 1_103_515_245.0 + 12345.0) as u64) & 0x7fff_ffff;
            }
            raw[y * stride + 1 + x] = if kind == "flat" {
                0x80
            } else {
                seed.to_le_bytes()[0]
            };
        }
    }
    png_file(&[
        png_chunk("IHDR", &png_ihdr(width, height, 0)),
        png_chunk("IDAT", &deflate(&raw, Compression::default())),
        png_chunk("IEND", &[]),
    ])
}

/// A 16-bit mono WAV around `data`.
pub fn wav_of(rate: u32, data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(data.len()).unwrap();
    [
        &b"RIFF"[..],
        &(36 + size).to_le_bytes(),
        b"WAVEfmt ",
        &16_u32.to_le_bytes(),
        &1_u16.to_le_bytes(),
        &1_u16.to_le_bytes(),
        &rate.to_le_bytes(),
        &(rate * 2).to_le_bytes(),
        &2_u16.to_le_bytes(),
        &16_u16.to_le_bytes(),
        b"data",
        &size.to_le_bytes(),
        data,
    ]
    .concat()
}

/// A valid 16-bit mono 8 kHz WAV of `seconds` length, filled with `fill`.
pub fn wav(seconds: f64, fill: u8) -> Vec<u8> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let samples = (seconds * 8000.0).round() as usize;
    wav_of(8000, &vec![fill; samples * 2])
}

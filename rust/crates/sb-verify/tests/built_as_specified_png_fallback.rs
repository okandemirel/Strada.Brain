//! `agents/autonomy/built-as-specified-png-fallback.test.ts`: the compressed-size fallback
//! decides a PNG whose pixels this reader cannot decode (here: Adam7-interlaced). Every image
//! is encoded twice, interlaced and plain, and the two readings must agree.

#![allow(clippy::unwrap_used)]

mod built_common;

use built_common::*;
use flate2::Compression;
use sb_verify::agents::autonomy::built_as_specified::*;

const FLAT: [&str; 2] = ["square", "disc"];
const DRAWN: [&str; 3] = ["noise", "gradient", "shadedBall"];
const SIZES: [usize; 3] = [32, 64, 256];
/// Fastest and smallest deflate: a flat shape must stay flat at either effort.
const LEVELS: [u32; 2] = [1, 9];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// `Math.round` of a value in 0..=255.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn byte(v: f64) -> u8 {
    (v + 0.5).floor() as u8
}

#[allow(clippy::cast_precision_loss, clippy::many_single_char_names)]
fn pixel_at(
    kind: &str,
    x: usize,
    y: usize,
    size: usize,
    noise: &mut impl FnMut() -> u8,
) -> [u8; 4] {
    let s = size as f64;
    let (fx, fy) = (x as f64, y as f64);
    let centre = (s - 1.0) / 2.0;
    let radius = s * 0.4;
    let distance = (fx - centre).hypot(fy - centre);
    match kind {
        "square" => {
            // A filled square with a one-pixel outline on a transparent ground.
            let margin = size * 15 / 100;
            let last = size - margin - 1;
            if x < margin || x > last || y < margin || y > last {
                CLEAR
            } else if x == margin || x == last || y == margin || y == last {
                [20, 20, 20, 255]
            } else {
                [40, 140, 200, 255]
            }
        }
        "disc" => {
            if distance > radius {
                CLEAR
            } else if distance > radius - (s / 32.0).max(1.0) {
                [20, 20, 20, 255]
            } else {
                [220, 90, 40, 255]
            }
        }
        "noise" => {
            let r = noise();
            let g = noise();
            let b = noise();
            [r, g, b, 255]
        }
        "gradient" => [
            byte(255.0 * fx / (s - 1.0)),
            byte(255.0 * fy / (s - 1.0)),
            byte(255.0 * (fx + fy) / (2.0 * (s - 1.0))),
            255,
        ],
        _ => {
            // A ball lit from the upper left.
            if distance > radius {
                return CLEAR;
            }
            let light = (1.0
                - (fx - centre + radius / 2.0).hypot(fy - centre + radius / 2.0) / (1.6 * radius))
                .max(0.0);
            [
                byte(60.0 + 180.0 * light),
                byte(40.0 + 120.0 * light),
                byte(30.0 + 60.0 * light),
                255,
            ]
        }
    }
}

/// Adam7 passes as [`xStart`, `yStart`, `xStep`, `yStep`].
const ADAM7: [[usize; 4]; 7] = [
    [0, 0, 8, 8],
    [4, 0, 8, 8],
    [0, 4, 4, 8],
    [2, 0, 4, 4],
    [0, 2, 2, 4],
    [1, 0, 2, 2],
    [0, 1, 1, 2],
];

/// An 8-bit RGBA PNG of `kind`, scanlines unfiltered, optionally Adam7-interlaced.
fn picture(kind: &str, size: usize, interlaced: bool, level: u32) -> Vec<u8> {
    let mut seed: u32 = 0x5eed;
    let mut noise = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        seed.to_be_bytes()[0]
    };
    let pixels: Vec<Vec<[u8; 4]>> = (0..size)
        .map(|y| {
            (0..size)
                .map(|x| pixel_at(kind, x, y, size, &mut noise))
                .collect()
        })
        .collect();
    let passes: &[[usize; 4]] = if interlaced { &ADAM7 } else { &[[0, 0, 1, 1]] };
    let mut scanlines = Vec::new();
    for &[x0, y0, dx, dy] in passes {
        if x0 >= size || y0 >= size {
            continue;
        }
        for y in (y0..size).step_by(dy) {
            scanlines.push(0); // filter type 0
            for x in (x0..size).step_by(dx) {
                scanlines.extend_from_slice(&pixels[y][x]);
            }
        }
    }
    png_file(&[
        png_chunk("IHDR", &png_ihdr(size, size, u8::from(interlaced))),
        png_chunk("IDAT", &deflate(&scanlines, Compression::new(level))),
        png_chunk("IEND", &[]),
    ])
}

fn grade(bytes: &[u8]) -> &'static str {
    classify_png_bytes(bytes).as_str()
}

#[test]
fn really_is_the_fallback_that_decides_an_interlaced_png() {
    let bytes = picture("disc", 64, true, 9);
    assert!(png_chunks_fit(&bytes));
    assert!(decode_png_rgba(&bytes).is_none());
    assert!(measure_png_content(&bytes).is_none());
    assert!(decode_png_rgba(&picture("disc", 64, false, 9)).is_some());
}

#[test]
fn calls_a_flat_square_and_a_flat_disc_placeholder_grade() {
    for size in SIZES {
        for level in LEVELS {
            for kind in FLAT {
                assert_eq!(
                    grade(&picture(kind, size, true, level)),
                    "placeholder",
                    "{kind} at {size} px, level {level}"
                );
            }
        }
    }
}

#[test]
fn calls_noise_a_gradient_and_a_shaded_ball_art() {
    for size in SIZES {
        for level in LEVELS {
            for kind in DRAWN {
                assert_eq!(
                    grade(&picture(kind, size, true, level)),
                    "art",
                    "{kind} at {size} px, level {level}"
                );
            }
        }
    }
}

#[test]
fn agrees_with_the_pixel_reader_on_the_same_pictures_without_interlacing() {
    for size in SIZES {
        for kind in FLAT.into_iter().chain(DRAWN) {
            let by_pixels = grade(&picture(kind, size, false, 9));
            let by_size = grade(&picture(kind, size, true, 9));
            assert_eq!(by_size, by_pixels, "{kind} at {size} px");
        }
    }
}

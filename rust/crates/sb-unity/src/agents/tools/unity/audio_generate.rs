//! `audio-generate.ts`: procedural sound effects and music loops written into `Assets/` as WAV
//! with an audio-importer `.meta`. Deterministic: the same seed writes the same bytes.
//!
//! Samples are held as `f32` and computed in `f64`, as a `Float32Array` does.

use std::f64::consts::PI;

use async_trait::async_trait;
use sb_codeintel::agents::tools::unity::meta_file_utils::{
    AssetImporter, ImporterMetaOptions, write_importer_meta,
};
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, round, to_fixed};
use sb_js::{JsString, path};
use sb_verify::agents::autonomy::asset_provenance::{SynthesisKind, mark_synthesized_wav};

use super::js_math;
use super::sprite_generate::is_sprite_name;
use super::tool_input::{
    failed, fs_thrown, joined, js, number_or, said, target_path, text_of, text_or,
};
use crate::fsx;

pub const SAMPLE_RATE: u32 = 44_100;

const RATE: f64 = SAMPLE_RATE as f64;

/// Cues named by the sound, not by a game's own vocabulary.
pub const SFX_PRESETS: [&str; 12] = [
    "blip",
    "chirp",
    "drop",
    "two-tone-up",
    "noise-hit",
    "thump",
    "noise-sweep",
    "sweep-up",
    "arpeggio-up",
    "arpeggio-down",
    "double-beep",
    "noise-burst",
];

/// `SfxPreset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SfxPreset {
    Blip,
    Chirp,
    Drop,
    TwoToneUp,
    NoiseHit,
    Thump,
    NoiseSweep,
    SweepUp,
    ArpeggioUp,
    ArpeggioDown,
    DoubleBeep,
    NoiseBurst,
}

impl SfxPreset {
    pub const ALL: [SfxPreset; 12] = [
        SfxPreset::Blip,
        SfxPreset::Chirp,
        SfxPreset::Drop,
        SfxPreset::TwoToneUp,
        SfxPreset::NoiseHit,
        SfxPreset::Thump,
        SfxPreset::NoiseSweep,
        SfxPreset::SweepUp,
        SfxPreset::ArpeggioUp,
        SfxPreset::ArpeggioDown,
        SfxPreset::DoubleBeep,
        SfxPreset::NoiseBurst,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        Self::ALL
            .iter()
            .zip(SFX_PRESETS)
            .find(|(preset, _)| **preset == self)
            .map_or("", |(_, name)| name)
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<SfxPreset> {
        Self::ALL.into_iter().find(|p| p.as_str() == name)
    }
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const MAJOR: [f64; 7] = [0.0, 2.0, 4.0, 5.0, 7.0, 9.0, 11.0];
const MINOR: [f64; 7] = [0.0, 2.0, 3.0, 5.0, 7.0, 8.0, 10.0];

/// `seed >>> 0`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // below 2^32
fn to_uint32(value: f64) -> u32 {
    if value.is_finite() {
        value.trunc().rem_euclid(4_294_967_296.0) as u32
    } else {
        0
    }
}

/// Deterministic numbers in [0, 1).
pub fn mulberry32(seed: f64) -> impl FnMut() -> f64 {
    let mut a = to_uint32(seed);
    move || {
        a = a.wrapping_add(0x6d2b_79f5);
        let mut t = a;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

fn midi_to_hz(midi: f64) -> f64 {
    440.0 * 2.0_f64.powf((midi - 69.0) / 12.0)
}

#[derive(Clone, Copy)]
enum Osc {
    Sine,
    Square,
    Triangle,
    Saw,
    Noise,
}

#[derive(Clone, Copy)]
struct Voice {
    osc: Osc,
    start_hz: f64,
    end_hz: f64,
    seconds: f64,
    a: f64,
    d: f64,
    s: f64,
    r: f64,
    gain: f64,
    start_at: f64,
}

#[allow(clippy::too_many_arguments)] // one table row
fn voice(
    osc: Osc,
    start_hz: f64,
    end_hz: f64,
    seconds: f64,
    [a, d, s, r]: [f64; 4],
    gain: f64,
    start_at: f64,
) -> Voice {
    Voice {
        osc,
        start_hz,
        end_hz,
        seconds,
        a,
        d,
        s,
        r,
        gain,
        start_at,
    }
}

/// Attack/decay/sustain/release envelope value at time `t` (seconds).
fn adsr(t: f64, v: &Voice) -> f64 {
    let Voice {
        seconds: total,
        a,
        d,
        s,
        r,
        ..
    } = *v;
    if t < 0.0 || t > total {
        return 0.0;
    }
    if t < a {
        return t / a;
    }
    if t < a + d {
        return 1.0 - (1.0 - s) * ((t - a) / d);
    }
    if t > total - r {
        return s * ((total - t) / r).max(0.0);
    }
    s
}

fn osc(kind: Osc, phase: f64, rnd: &mut dyn FnMut() -> f64) -> f64 {
    let p = phase - phase.floor();
    match kind {
        Osc::Sine => js_math::sin(2.0 * PI * p),
        Osc::Square => {
            if p < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        Osc::Triangle => 1.0 - 4.0 * (p - 0.5).abs(),
        Osc::Saw => 2.0 * p - 1.0,
        Osc::Noise => rnd() * 2.0 - 1.0,
    }
}

/// A sample count: non-negative and far below 2^32.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn samples_in(seconds: f64) -> usize {
    round(seconds * RATE) as usize
}

/// Voices added into a buffer of `seconds`.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn render(voices: &[Voice], seconds: f64, rnd: &mut dyn FnMut() -> f64) -> Vec<f32> {
    let n = samples_in(seconds).max(1);
    let mut out = vec![0.0_f32; n];
    for v in voices {
        let start = samples_in(v.start_at);
        let len = samples_in(v.seconds);
        let mut phase = 0.0_f64;
        for (i, slot) in out.iter_mut().skip(start).take(len).enumerate() {
            let t = i as f64 / RATE;
            let k = i as f64 / len.max(1) as f64;
            let hz = v.start_hz * (v.end_hz / v.start_hz).powf(k);
            phase += hz / RATE;
            let value = osc(v.osc, phase, rnd) * adsr(t, v) * v.gain;
            *slot = (f64::from(*slot) + value) as f32;
        }
    }
    out
}

/// One-pole low-pass, in place.
#[allow(clippy::cast_possible_truncation)] // the store of a `Float32Array`
fn lowpass(buf: &mut [f32], cutoff_hz: f64) {
    let rc = 1.0 / (2.0 * PI * cutoff_hz);
    let dt = 1.0 / RATE;
    let alpha = dt / (rc + dt);
    let mut y = 0.0_f64;
    for sample in buf {
        y += alpha * (f64::from(*sample) - y);
        *sample = y as f32;
    }
}

#[allow(clippy::cast_possible_truncation)] // the store of a `Float32Array`
fn normalize(buf: &mut [f32], peak: f64) {
    let max = buf
        .iter()
        .fold(0.0_f64, |max, v| max.max(f64::from(*v).abs()));
    if max == 0.0 {
        return;
    }
    let g = peak / max;
    for sample in buf {
        *sample = (f64::from(*sample) * g) as f32;
    }
}

/// 16-bit PCM mono WAV.
#[must_use]
#[allow(clippy::cast_possible_truncation)] // the clamped sample
pub fn encode_wav(samples: &[f32]) -> Vec<u8> {
    // At most the two minutes a loop may last.
    let size = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&size.wrapping_add(36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    for sample in samples {
        let s = f64::from(*sample).clamp(-1.0, 1.0);
        out.extend_from_slice(&(round(s * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// What [`synthesize_sfx`] made.
pub struct Sfx {
    pub samples: Vec<f32>,
    pub seconds: f64,
}

/// A short cue: sweeps and envelopes per preset, with a seeded touch of variation.
#[must_use]
pub fn synthesize_sfx(preset: SfxPreset, seed: f64) -> Sfx {
    let mut rnd = mulberry32(seed);
    let mut jitter = |base: f64, pct: f64| base * (1.0 + (rnd() * 2.0 - 1.0) * pct);
    let mut cutoff = 8000.0;
    let (voices, seconds) = match preset {
        SfxPreset::Blip => {
            let hz = jitter(1800.0, 0.1);
            (
                vec![voice(
                    Osc::Square,
                    hz,
                    900.0,
                    0.06,
                    [0.001, 0.03, 0.2, 0.02],
                    0.8,
                    0.0,
                )],
                0.06,
            )
        }
        SfxPreset::Chirp => {
            let hz = jitter(880.0, 0.05);
            (
                vec![voice(
                    Osc::Triangle,
                    hz,
                    1320.0,
                    0.12,
                    [0.005, 0.05, 0.4, 0.05],
                    0.8,
                    0.0,
                )],
                0.12,
            )
        }
        SfxPreset::Drop => {
            let hz = jitter(600.0, 0.1);
            (
                vec![voice(
                    Osc::Sine,
                    hz,
                    150.0,
                    0.15,
                    [0.002, 0.08, 0.1, 0.05],
                    1.0,
                    0.0,
                )],
                0.15,
            )
        }
        SfxPreset::TwoToneUp => {
            cutoff = 6000.0;
            (
                vec![
                    voice(
                        Osc::Square,
                        988.0,
                        988.0,
                        0.09,
                        [0.002, 0.05, 0.6, 0.03],
                        0.5,
                        0.0,
                    ),
                    voice(
                        Osc::Square,
                        1319.0,
                        1319.0,
                        0.26,
                        [0.002, 0.1, 0.5, 0.12],
                        0.5,
                        0.09,
                    ),
                ],
                0.35,
            )
        }
        SfxPreset::NoiseHit => {
            cutoff = 3000.0;
            let hz = jitter(220.0, 0.1);
            (
                vec![
                    voice(
                        Osc::Noise,
                        1.0,
                        1.0,
                        0.12,
                        [0.001, 0.08, 0.1, 0.03],
                        0.7,
                        0.0,
                    ),
                    voice(Osc::Sine, hz, 60.0, 0.2, [0.001, 0.12, 0.1, 0.06], 0.9, 0.0),
                ],
                0.2,
            )
        }
        SfxPreset::Thump => {
            cutoff = 1500.0;
            let hz = jitter(120.0, 0.1);
            (
                vec![voice(
                    Osc::Sine,
                    hz,
                    40.0,
                    0.3,
                    [0.002, 0.2, 0.1, 0.08],
                    1.0,
                    0.0,
                )],
                0.3,
            )
        }
        SfxPreset::NoiseSweep => {
            cutoff = 2500.0;
            (
                vec![voice(
                    Osc::Noise,
                    1.0,
                    1.0,
                    0.45,
                    [0.12, 0.1, 0.6, 0.2],
                    0.8,
                    0.0,
                )],
                0.45,
            )
        }
        SfxPreset::SweepUp => {
            cutoff = 5000.0;
            let hz = jitter(300.0, 0.1);
            (
                vec![voice(
                    Osc::Square,
                    hz,
                    900.0,
                    0.25,
                    [0.005, 0.1, 0.5, 0.1],
                    0.7,
                    0.0,
                )],
                0.25,
            )
        }
        SfxPreset::ArpeggioUp => {
            cutoff = 6000.0;
            let notes = [523.0, 659.0, 784.0, 1047.0];
            let voices = (0_u32..)
                .zip(notes)
                .map(|(i, hz)| {
                    let seconds = if i == 3 { 0.45 } else { 0.16 };
                    let start = f64::from(i) * 0.15;
                    voice(
                        Osc::Square,
                        hz,
                        hz,
                        seconds,
                        [0.005, 0.06, 0.6, 0.08],
                        0.45,
                        start,
                    )
                })
                .collect();
            (voices, 0.9)
        }
        SfxPreset::ArpeggioDown => {
            cutoff = 2500.0;
            let notes = [392.0, 349.0, 311.0];
            let voices = (0_u32..)
                .zip(notes)
                .map(|(i, hz)| {
                    let seconds = if i == 2 { 0.35 } else { 0.2 };
                    let start = f64::from(i) * 0.18;
                    voice(
                        Osc::Saw,
                        hz,
                        hz * 0.97,
                        seconds,
                        [0.01, 0.08, 0.6, 0.1],
                        0.5,
                        start,
                    )
                })
                .collect();
            (voices, 0.7)
        }
        SfxPreset::DoubleBeep => (
            vec![
                voice(
                    Osc::Triangle,
                    660.0,
                    660.0,
                    0.18,
                    [0.005, 0.05, 0.7, 0.05],
                    0.7,
                    0.0,
                ),
                voice(
                    Osc::Triangle,
                    660.0,
                    660.0,
                    0.18,
                    [0.005, 0.05, 0.7, 0.05],
                    0.7,
                    0.28,
                ),
            ],
            0.5,
        ),
        SfxPreset::NoiseBurst => {
            cutoff = 1200.0;
            (
                vec![
                    voice(Osc::Noise, 1.0, 1.0, 0.8, [0.005, 0.3, 0.3, 0.4], 0.9, 0.0),
                    voice(
                        Osc::Sine,
                        90.0,
                        30.0,
                        0.5,
                        [0.002, 0.3, 0.2, 0.15],
                        0.8,
                        0.0,
                    ),
                ],
                0.8,
            )
        }
    };
    let mut samples = render(&voices, seconds, &mut rnd);
    lowpass(&mut samples, cutoff);
    normalize(&mut samples, 0.85);
    Sfx { samples, seconds }
}

/// `MusicSpec`.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicSpec {
    pub bpm: f64,
    pub key: String,
    /// `"major"` or `"minor"`.
    pub mode: String,
    pub seconds: f64,
    pub seed: f64,
}

/// What [`synthesize_music`] made.
pub struct Music {
    pub samples: Vec<f32>,
    pub seconds: f64,
    pub progression: [u32; 4],
}

/// A seamless chiptune loop in whole bars: a seeded four-chord progression, bass, arpeggio,
/// kick and hat.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // counts
pub fn synthesize_music(spec: &MusicSpec) -> Music {
    const PROGRESSIONS: [[u32; 4]; 5] = [
        [0, 4, 5, 3],
        [0, 5, 3, 4],
        [5, 3, 0, 4],
        [0, 3, 4, 4],
        [0, 4, 3, 4],
    ];
    let mut rnd = mulberry32(spec.seed);
    let scale = if spec.mode == "minor" { MINOR } else { MAJOR };
    let key = sb_js::to_upper_case(&spec.key);
    let note_index = (0_u32..)
        .zip(NOTE_NAMES)
        .find(|(_, name)| *name == key)
        .map_or(0, |(i, _)| i);
    let root = 48.0 + f64::from(note_index); // C3-based
    let beat = 60.0 / spec.bpm;
    let bar = beat * 4.0;
    let bars = round(spec.seconds / bar).max(2.0);
    let seconds = bars * bar;
    let at_random = (rnd() * 5.0).floor() as usize;
    let progression = PROGRESSIONS.get(at_random).copied().unwrap_or([0, 4, 5, 3]);
    let mut voices = Vec::new();
    for (b, &degree) in (0..bars as u32).zip(progression.iter().cycle()) {
        let chord = [0_u32, 2, 4].map(|step| {
            let at = degree + step;
            let semitones = scale.get(at as usize % 7).copied().unwrap_or(0.0);
            root + semitones + 12.0 * f64::from(at / 7)
        });
        let at = f64::from(b) * bar;
        // Bass: the root on beats 1 and 3.
        for off in [0.0, 2.0] {
            let hz = midi_to_hz(chord[0] - 12.0);
            voices.push(voice(
                Osc::Triangle,
                hz,
                hz,
                beat * 0.9,
                [0.01, 0.1, 0.7, 0.1],
                0.5,
                at + off * beat,
            ));
        }
        // Arpeggio: eighth notes over the chord, an octave up, in a seeded order.
        let order: [usize; 4] = if rnd() < 0.5 {
            [0, 1, 2, 1]
        } else {
            [0, 2, 1, 2]
        };
        for (e, &which) in (0_u32..8).zip(order.iter().cycle()) {
            let hz = midi_to_hz(chord.get(which).copied().unwrap_or(0.0) + 12.0);
            voices.push(voice(
                Osc::Square,
                hz,
                hz,
                beat * 0.45,
                [0.005, 0.08, 0.4, 0.05],
                0.22,
                at + f64::from(e) * beat * 0.5,
            ));
        }
        // Drums.
        for k in [0.0, 1.0, 2.0, 3.0] {
            voices.push(voice(
                Osc::Sine,
                150.0,
                45.0,
                0.18,
                [0.001, 0.12, 0.1, 0.05],
                0.7,
                at + k * beat,
            ));
            voices.push(voice(
                Osc::Noise,
                1.0,
                1.0,
                0.05,
                [0.001, 0.03, 0.2, 0.02],
                0.18,
                at + k * beat + beat / 2.0,
            ));
        }
    }
    let mut samples = render(&voices, seconds, &mut rnd);
    lowpass(&mut samples, 6500.0);
    normalize(&mut samples, 0.8);
    Music {
        samples,
        seconds,
        progression,
    }
}

const AUDIO_META: &str = include_str!("texts/audio.meta.txt");
const DESCRIPTION: &str = include_str!("texts/audio.description.txt");
const SCHEMA: &str = include_str!("texts/audio.schema.json");

/// The `AudioImporter` sidecar.
#[must_use]
pub fn audio_meta(guid: &str) -> String {
    AUDIO_META.replace("{guid}", guid)
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { lo }
}

/// FNV-1a over a valid (ASCII) name.
fn hash_name(name: &str) -> f64 {
    let hash = name.bytes().fold(2_166_136_261_u32, |h, byte| {
        (h ^ u32::from(byte)).wrapping_mul(16_777_619)
    });
    f64::from(hash)
}

#[derive(Clone, Copy, Default)]
pub struct AudioGenerateTool;

impl AudioGenerateTool {
    async fn answer(
        input: &Object,
        context: &ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed(
                "Error: audio generation is disabled in read-only mode",
            ));
        }
        let name =
            JsString::from_units(sb_js::trim_units(text_or(input, "name", "")?.units()).to_vec());
        // `/^[A-Za-z][\w-]{0,60}$/`: the sprite's rule, twenty letters longer.
        let tail_ok = name.units().iter().skip(1).all(|&u| {
            u8::try_from(u).is_ok_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        });
        let head_ok = is_sprite_name(&name.slice(0, Some(1)));
        if !(head_ok && tail_ok && name.units().len() <= 61) {
            return Ok(failed(
                "Error: name must start with a letter and contain only letters, digits, _ or - \
                 (e.g. 'door_creak')",
            ));
        }
        let raw_name = name.to_string_lossy();
        let kind = text_or(input, "kind", "sfx")?;
        let music = kind == js("music");
        if !music && kind != js("sfx") {
            return Ok(failed("Error: kind must be 'sfx' or 'music'"));
        }
        let mut units = text_or(input, "path", "Assets/Audio/Generated")?
            .units()
            .to_vec();
        for unit in &mut units {
            if *unit == u16::from(b'\\') {
                *unit = u16::from(b'/');
            }
        }
        let dir_rel = JsString::from_units(units.clone());
        if !super::sprite_generate::starts_under_assets(&units, false) {
            return Ok(failed("Error: path must be under Assets/"));
        }
        while units.last() == Some(&u16::from(b'/')) {
            units.pop();
        }
        let rel_file = joined(&[
            &JsString::from_units(units),
            &js(&format!("/{raw_name}.wav")),
        ]);
        let full_path = match target_path(context, &rel_file, &dir_rel).await? {
            Ok(full_path) => full_path,
            Err(refusal) => return Ok(refusal),
        };
        let seed = match input.get("seed") {
            Some(Value::Number(n)) if n.is_finite() => n.floor(),
            _ => hash_name(&raw_name),
        };

        let (samples, seconds, what) = if music {
            let bpm = clamp(number_or(input, "bpm", 110.0)?, 60.0, 200.0);
            let key = match input.get("key") {
                None | Some(Value::Null | Value::Undefined) => "C".to_owned(),
                Some(key) => sb_js::to_upper_case(&text_of(key)?.to_string_lossy()),
            };
            if !NOTE_NAMES.contains(&key.as_str()) {
                return Ok(failed(
                    format!("Error: key must be one of {}", NOTE_NAMES.join(", ")).as_str(),
                ));
            }
            let mode = match input.get("mode") {
                Some(Value::String(mode)) if *mode == js("minor") => "minor",
                _ => "major",
            };
            let target = clamp(number_or(input, "seconds", 30.0)?, 4.0, 120.0);
            let made = synthesize_music(&MusicSpec {
                bpm,
                key: key.clone(),
                mode: mode.to_owned(),
                seconds: target,
                seed,
            });
            let chords: Vec<String> = made
                .progression
                .iter()
                .map(|d| (d + 1).to_string())
                .collect();
            let what = js(&format!(
                "music loop {key} {mode} {} bpm, chords {}",
                number_to_string(bpm),
                chords.join("-")
            ));
            (made.samples, made.seconds, what)
        } else {
            let preset = text_or(input, "preset", "blip")?;
            let Some(found) = SfxPreset::parse(&preset.to_string_lossy()) else {
                return Ok(failed(joined(&[
                    &js(&format!(
                        "Error: preset must be one of {} (got \"",
                        SFX_PRESETS.join(", ")
                    )),
                    &preset,
                    &js("\")"),
                ])));
            };
            let made = synthesize_sfx(found, seed);
            let what = js(&format!("sfx preset '{}'", found.as_str()));
            (made.samples, made.seconds, what)
        };

        let written = || -> Result<String, String> {
            // The guid is reused and an authored AudioImporter meta is kept whole.
            fsx::mkdirs(&path::dirname(&full_path)).map_err(|e| fs_thrown(e).message)?;
            let meta = write_importer_meta(
                &format!("{full_path}.meta"),
                AssetImporter::AudioImporter,
                &audio_meta,
                ImporterMetaOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            let kind = if music {
                SynthesisKind::Music
            } else {
                SynthesisKind::Sfx
            };
            let wav = mark_synthesized_wav(&encode_wav(&samples), kind);
            fsx::write(&full_path, &wav).map_err(|e| fs_thrown(e).message)?;
            Ok(meta.guid)
        };
        let guid = match written() {
            Ok(guid) => guid,
            Err(message) => {
                return Ok(failed(
                    format!("Error: audio write failed: {message}").as_str(),
                ));
            }
        };
        let note = if music {
            "PROCEDURAL: a synthesized chiptune loop, not composed music — it fills the slot and \
             loops cleanly; the delivery report will call it procedural. "
        } else {
            "Synthesized cue. "
        };
        Ok(said(joined(&[
            &js("Audio written: "),
            &rel_file,
            &js(&format!(
                " (+ .meta, guid {}…, ",
                guid.chars().take(8).collect::<String>()
            )),
            &what,
            &js(&format!(
                ", {}s, seed {}). {note}Bind it to an AudioSource (loop=true for music) — an \
                 unreferenced clip is never heard.",
                // A clip's length is within `toFixed`'s range.
                to_fixed(seconds, 2).unwrap_or_default(),
                number_to_string(seed)
            )),
        ])))
    }
}

#[async_trait(?Send)]
impl IToolBase for AudioGenerateTool {
    fn name(&self) -> String {
        "unity_generate_audio".to_owned()
    }

    fn description(&self) -> String {
        DESCRIPTION.to_owned()
    }

    fn input_schema(&self) -> Object {
        match json::parse(SCHEMA) {
            Ok(Value::Object(ref schema)) => schema.clone(),
            _ => Object::new(),
        }
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Self::answer(&input, &context).await
    }
}

impl ITool for AudioGenerateTool {}

//! `agents/autonomy/gdd-media.ts`: sound, motion and effects, what the GDD asks for against what
//! ships. Animation and effects are disclosure only; audio refuses on the strong case alone.

use sb_js::{JsError, JsString, last_index_of_units, slice16, to_lower_case, trim};

use super::built_as_specified::BuiltAsSpecifiedReport;
use super::gdd_dimensionality::{excerpt, line, matches_of};
use crate::re::{Pattern, group};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Audio,
    Animation,
    Vfx,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Animation => "animation",
            Self::Vfx => "vfx",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSignal {
    pub kind: MediaKind,
    pub count: usize,
    pub excerpts: Vec<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaDisclosure {
    pub signals: Vec<MediaSignal>,
    /// Report lines: every kind the GDD names gets one.
    pub lines: Vec<JsString>,
    /// Set only for the strong audio case.
    pub refusal: Option<String>,
}

/// Does the document ASK FOR SILENCE, as against asking that the game be PLAYABLE in silence?
pub fn denies_sound_anywhere(document_text: &str) -> Result<bool, JsError> {
    let denies = re!(
        r"\b(?:no (?:music|audio|sound|sfx)\b|silent by design|without (?:any )?(?:music|audio|sound))\b",
        "gi"
    );
    // The clause words that make such a sentence an accessibility promise.
    let accessibility = re!(
        r"\b(?:accessib\w*|equivalent|optional(?:ly)?|assist|reduced motion|subtitle|caption|colou?r ?blind|haptics?|toggle|mute[ds]?|deaf|hard of hearing)\b",
        "i"
    );
    let units: Vec<u16> = document_text.encode_utf16().collect();
    let text = JsString::from_units(units.clone());
    let cut = |from: usize, to: usize| {
        String::from_utf16_lossy(units.get(from..to.min(units.len())).unwrap_or_default())
    };
    let found = denies.0.with_borrow_mut(|r| {
        r.set_last_index(0);
        let mut found = Vec::new();
        while let Some(m) = r.engine().try_exec(&units)? {
            found.push((m.index, m.end));
        }
        Ok::<_, JsError>(found)
    })?;
    for (at, end) in found {
        // "no music-ONLY cutscenes" denies a KIND of content, not the sound itself.
        let after = text.slice(
            i64::try_from(end).unwrap_or(i64::MAX),
            Some(i64::try_from(end + 6).unwrap_or(i64::MAX)),
        );
        if re!(r"^-?only\b", "i").test(&after.to_string_lossy())? {
            continue;
        }
        let newline = last_index_of_units(&units, &[u16::from(b'\n')], Some(at)).unwrap_or(0);
        let stop = last_index_of_units(&units, &[u16::from(b'.')], Some(at)).map_or(0, |i| i + 1);
        let to = units
            .iter()
            .skip(at)
            .position(|&c| c == u16::from(b'\n'))
            .map_or(units.len(), |i| at + i);
        if accessibility.test(&cut(newline.max(stop), to))? {
            continue;
        }
        return Ok(true);
    }
    Ok(false)
}

/// Does the document ask for sound anywhere?
pub fn asks_for_sound_anywhere(document_text: &str) -> Result<bool, JsError> {
    Ok(re!(
        r"\b(?:sfx|sound effects?|voice ?over|music)\s+(?:for|on|when|plays?|cue)",
        "i"
    )
    .test(document_text)?
        // A colon, or a dash with a space: in "sfx-heavy scenes" the hyphen joins a compound.
        || re!(
            r"\b(?:sfx|sound effects?|audio|music|soundtrack|jingle|voice ?over)\b\s*(?::\s*\S|[—–-]\s+\S)",
            "i"
        )
        .test(document_text)?
        // A heading or table column of its own.
        || re!(
            r"^[\s#>•*\-\t]*(?:audio|sound(?:track)?|music|sfx)\b[^\n]{0,40}$",
            "im"
        )
        .test(document_text)?)
}

/// How many mentions make a category a stated requirement rather than a passing word.
pub const MEDIA_ASK_THRESHOLD: usize = 3;

/// Distinct audio cues the document states, as "<sound> → <event>" keys.
pub fn audio_cues_named(document_text: &str) -> Result<Vec<String>, JsError> {
    let cue = re!(
        r"\b(sfx|sound\s+effects?|sound|music|soundtrack|jingle|voice[- ]?over|ambien(?:ce|t\s+sound))\b[^.\n]{0,40}?\b(?:for|on|when|plays?\s+(?:on|when)|cue(?:s|d)?\s+(?:on|when))\b([^.\n]{3,60})",
        "giu"
    );
    let spaces = re!(r"\s+", "gu");
    let other = re!(r"[^a-z0-9 ]+", "gu");
    let mut cues: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    cue.0.with_borrow_mut(|r| {
        r.set_last_index(0);
        while let Some(m) = r.exec(document_text)? {
            let sound = spaces.replace(&to_lower_case(&group(&m, 1).unwrap_or_default()), " ")?;
            let event = other.replace(&to_lower_case(&group(&m, 2).unwrap_or_default()), " ")?;
            let event = spaces.replace(&event, " ")?;
            let event = slice16(trim(&event), 0, Some(40)).into_owned();
            if sb_js::len16(&event) < 3 {
                continue;
            }
            let key = format!("{sound} → {event}");
            if seen.insert(key.clone()) {
                cues.push(key);
            }
            if cues.len() >= 64 {
                break;
            }
        }
        Ok::<_, JsError>(())
    })?;
    Ok(cues)
}

/// Below this, a cue list is too small to measure a shortfall against.
pub const MIN_CUES_TO_MEASURE: usize = 3;

fn media_terms() -> [(MediaKind, Pattern); 3] {
    [
        (
            MediaKind::Audio,
            re!(
                r"\b(?:music|soundtrack|sfx|sound\s+effects?|audio|jingle|ambien(?:ce|t\s+sound)|voice[- ]?over)\b",
                "giu"
            ),
        ),
        (
            MediaKind::Animation,
            re!(
                r"\b(?:animat(?:ion|ions|ed|e|es|ing)|squash[- ]and[- ]stretch|tween(?:s|ing)?|keyframes?)\b",
                "giu"
            ),
        ),
        (
            MediaKind::Vfx,
            re!(
                r"\b(?:particles?|vfx|visual\s+effects?|confetti|sparkles?|explosions?|screen\s+shake|trail\s+effects?)\b",
                "giu"
            ),
        ),
    ]
}

/// `lead${signal.excerpts[0] ?? ""}tail`.
fn quoting(lead: &str, signal: &MediaSignal, tail: &str) -> JsString {
    let mut out = line(lead);
    if let Some(first) = signal.excerpts.first() {
        out.push(first);
    }
    out.push_str(tail);
    out
}

pub fn describe_media(
    gdd_text: Option<&str>,
    report: &BuiltAsSpecifiedReport,
) -> Result<MediaDisclosure, JsError> {
    let gdd_text = gdd_text.filter(|t| !t.is_empty());
    let mut signals = Vec::new();
    if let Some(gdd) = gdd_text {
        let units: Vec<u16> = gdd.encode_utf16().collect();
        for (kind, pattern) in media_terms() {
            let found = matches_of(pattern, &units)?;
            let excerpts = found
                .iter()
                .take(2)
                .map(|&(index, length)| excerpt(&units, index, length, 60))
                .collect::<Result<Vec<_>, _>>()?;
            if !found.is_empty() {
                signals.push(MediaSignal {
                    kind,
                    count: found.len(),
                    excerpts,
                });
            }
        }
    }
    let done = |signals, lines, refusal| {
        Ok(MediaDisclosure {
            signals,
            lines,
            refusal,
        })
    };
    let mut lines = Vec::new();
    let Some(document_text) = gdd_text else {
        lines.push(line(
            "Sound/motion/effects: the GDD text was not readable, so what it asks for was NOT checked against the scenes.",
        ));
        return done(signals, lines, None);
    };
    if signals.is_empty() {
        lines.push(line(
            "Sound/motion/effects: the GDD names no audio, animation or effects — nothing to compare the scenes against.",
        ));
        return done(signals, lines, None);
    }
    if !report.measured {
        let named: Vec<String> = signals
            .iter()
            .map(|s| format!("{} ×{}", s.kind.as_str(), s.count))
            .collect();
        lines.push(line(&format!(
            "Sound/motion/effects the GDD names: {}; the shipped scenes could not be measured, so the comparison was NOT made.",
            named.join(", ")
        )));
        return done(signals, lines, None);
    }
    let asks = |kind| {
        signals
            .iter()
            .any(|s: &MediaSignal| s.kind == kind && s.count >= MEDIA_ASK_THRESHOLD)
    };
    let mut refusal = None;

    if let Some(audio) = signals.iter().find(|s| s.kind == MediaKind::Audio) {
        let count = audio.count;
        let clips = report.art_inventory.audio;
        let sources = report.shipped_audio_sources;
        let bound = report.shipped_audio_sources_bound;
        let reachable = report.reachable_audio_clips;
        lines.push(quoting(
            &format!("GDD audio (×{count}; e.g. "),
            audio,
            &format!(
                "): shipped scenes carry {sources} AudioSource(s), \
{bound} bound to a clip; {reachable} of the project's {clips} clip(s) are reachable from a shipped scene by any route."
            ),
        ));
        // A game may generate its sound in code, and a document may ASK for silence; neither is
        // a missing cue list.
        let procedural = re!(
            r"\b(?:onaudiofilterread|procedural(?:ly)?[- ]generated (?:audio|music|sound)|synthesi[sz]ed at runtime|audio synthesis)\b",
            "i"
        )
        .test(document_text)?;
        // Silence must be the WHOLE document's answer.
        let denies = denies_sound_anywhere(document_text)?;
        let asks_for_sound = asks_for_sound_anywhere(document_text)?;
        let silence = denies && !asks_for_sound;
        let asked = asks(MediaKind::Audio);
        if asked && clips == 0 && !procedural && !silence {
            refusal = Some(format!(
                "the GDD specifies audio ({count} mentions) and the project holds NO audio clip at all — the cue list was never produced, so the delivery is silent"
            ));
        } else if asked && clips == 0 {
            lines.push(line(if procedural {
                "GDD audio: no imported clips, and the document says the sound is generated at runtime — not measurable from files (disclosed)."
            } else {
                "GDD audio: the document asks for silence, and the project holds no clips — consistent (disclosed)."
            }));
        } else if asked && clips > 0 && reachable == 0 && bound == 0 && !procedural && !silence {
            refusal = Some(format!(
                "the GDD specifies audio ({count} mentions) and the project holds {clips} audio clip(s), but no shipped scene reaches a single clip by any route and none of its {sources} AudioSource(s) is bound to one — the delivery is silent"
            ));
        } else if asked && !procedural && !silence {
            // A CUE LIST IS A LIST.
            let cues = audio_cues_named(document_text)?;
            // A CUE IS NOT A CLIP: when the document says the clips are shared, the counts are
            // disclosed instead.
            let shares = re!(
                r"\b(?:same|shared|one|single|reuse[ds]?|reusing)\b[^.\n]{0,40}\bclip\b|\bclip\b[^.\n]{0,30}\b(?:for all|shared|reused)\b",
                "i"
            )
            .test(document_text)?;
            if cues.len() >= MIN_CUES_TO_MEASURE && reachable < cues.len() && !shares {
                let shown = cues.iter().take(4).cloned().collect::<Vec<_>>().join("; ");
                let more = if cues.len() > 4 { "; …" } else { "" };
                refusal = Some(format!(
                    "the GDD names {} audio cues ({shown}{more}) and the shipped scenes reach {reachable} clip(s) — the cue list is not produced",
                    cues.len()
                ));
            } else if cues.len() >= MIN_CUES_TO_MEASURE {
                let note = if shares {
                    " — the document says clips are shared between cues, so the counts are not compared"
                } else {
                    ""
                };
                lines.push(line(&format!(
                    "GDD audio: {} cue(s) named, {reachable} clip(s) reachable from a shipped scene{note} (disclosed).",
                    cues.len()
                )));
            }
        }
    }
    if let Some(anim) = signals.iter().find(|s| s.kind == MediaKind::Animation) {
        lines.push(quoting(
            &format!("GDD animation (×{}; e.g. ", anim.count),
            anim,
            &format!(
                "): shipped scenes carry {} Animator(s) ({} with a controller) and {} legacy Animation(s); the project holds \
{} controller(s) and {} clip(s). A tween in code or a sprite flipbook is animation a file scan cannot see — counts, not a verdict.",
                report.shipped_animators,
                report.shipped_animators_bound,
                report.shipped_animations,
                report.animator_controllers,
                report.animation_clips
            ),
        ));
    }
    if let Some(vfx) = signals.iter().find(|s| s.kind == MediaKind::Vfx) {
        lines.push(quoting(
            &format!("GDD effects (×{}; e.g. ", vfx.count),
            vfx,
            &format!(
                "): shipped scenes carry {} ParticleSystem(s). Sprite-based effects are not counted here — counts, not a verdict.",
                report.shipped_particle_systems
            ),
        ));
    }
    done(signals, lines, refusal)
}

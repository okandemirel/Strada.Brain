//! `gate-liveness.ts`: at boot, proof that each measurement gate fires on a fixture it must
//! fire on, in this process.

use std::io::Write as _;

use sb_js::JsString;
use sb_js::path;
use sb_log::runtime_paths::Env;
use sb_unity::agents::tools::unity::scene_binding::{
    BindOptions, PlaceOptions, bind_sprite, place_prefab, prefab_root,
};
use sb_unity::agents::tools::unity::sprite_generate::real_local_availability;
use sb_unity::assets_local::local_model_runner::{LocalModelRunner, hf_weights_dir};
use sb_unity::assets_local::model_catalog::{
    DeviceCapability, LOCAL_MODEL_CATALOG, LocalModelKind, default_model_for, probe_device,
};
use sb_verify::agents::autonomy::asset_provenance::measure_audio_clip;
use sb_verify::agents::autonomy::built_as_specified::{
    AssessOptions, BuiltAsSpecifiedReport, assess_built_as_specified, is_placeholder_grade_png,
};
use sb_verify::agents::autonomy::spec_scope::{assess_spec_scope, find_design_doc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateProbe {
    pub gate: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateSummary {
    pub summary: String,
    pub dead: Vec<String>,
}

/// What a probe or its fixtures threw: the message.
type Thrown = String;

fn put(root: &str, rel: &str, body: &[u8], guid: Option<&str>) -> Result<(), Thrown> {
    let abs = path::join(&[root, rel]);
    let write = |file: &str, body: &[u8]| {
        std::fs::write(file, body)
            .map_err(|error| format!("{}, open '{file}'", sb_log::node_fs::reason(&error)))
    };
    let dir = path::dirname(&abs);
    sb_log::node_fs::make_dirs(std::path::Path::new(&dir))
        .map_err(|error| format!("{}, mkdir '{dir}'", sb_log::node_fs::reason(&error)))?;
    write(&abs, body)?;
    if let Some(guid) = guid {
        let meta = format!("fileFormatVersion: 2\nguid: {guid}\n");
        write(&format!("{abs}.meta"), meta.as_bytes())?;
    }
    Ok(())
}

/// The generator both fixtures draw from, as JavaScript computes it: the product is rounded to
/// a double before the mask.
fn next(seed: u32) -> u32 {
    ((f64::from(seed) * 1_103_515_245.0 + 12_345.0) as i64 as u32) & 0x7fff_ffff
}

/// A valid RGBA PNG; flat compresses to a few hundred bytes, noise does not.
fn png(width: usize, height: usize, noise: bool) -> Result<Vec<u8>, Thrown> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        let mut crc = flate2::Crc::new();
        crc.update(&body);
        out.extend(body);
        out.extend(crc.sum().to_be_bytes());
    }
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&(width as u32).to_be_bytes());
    ihdr[4..8].copy_from_slice(&(height as u32).to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    let mut raw = vec![0u8; (width * 4 + 1) * height];
    let mut seed = 7;
    for y in 0..height {
        for x in 0..width * 4 {
            seed = next(seed);
            raw[y * (width * 4 + 1) + 1 + x] = if noise { (seed & 0xff) as u8 } else { 0x80 };
        }
    }
    let mut deflate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let failed = |error: std::io::Error| error.to_string();
    deflate.write_all(&raw).map_err(failed)?;
    let compressed = deflate.finish().map_err(failed)?;
    let mut out = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &compressed);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// A 16-bit mono PCM WAV of the given length; the same seed gives the same bytes.
fn wav(seconds: f64, seed: u32) -> Vec<u8> {
    let rate: u32 = 8000;
    let frames = sb_js::number::round(seconds * f64::from(rate)) as usize;
    let mut data = Vec::with_capacity(frames * 2);
    let mut s = seed;
    for _ in 0..frames {
        s = next(s);
        let sample = (((s >> 8) & 0xffff) as i32 - 0x8000) as i16;
        data.extend(sample.to_le_bytes());
    }
    let mut out = Vec::with_capacity(44 + data.len());
    out.extend(b"RIFF");
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

const HEADER: &str = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n";
const PREFAB: &str = "--- !u!1 &100\nGameObject:\n  m_Component:\n  - component: {fileID: 400}\n  m_Name: Lantern\n--- !u!4 &400\nTransform:\n  m_GameObject: {fileID: 100}\n  m_Father: {fileID: 0}\n";
const SCENE: &str = "--- !u!1 &500\nGameObject:\n  m_Component:\n  - component: {fileID: 501}\n  m_Name: Main Camera\n--- !u!20 &502\nCamera:\n  m_GameObject: {fileID: 500}\n  orthographic: 0\n--- !u!4 &501\nTransform:\n  m_GameObject: {fileID: 500}\n  m_Father: {fileID: 0}\n--- !u!1660057539 &9223372036854775807\nSceneRoots:\n  m_ObjectHideFlags: 0\n  m_Roots:\n  - {fileID: 501}\n";

fn probe(gate: &str, run: impl FnOnce() -> Result<String, Thrown>) -> GateProbe {
    let (ok, detail) = match run() {
        Ok(detail) => (true, detail),
        Err(detail) => (false, detail),
    };
    GateProbe {
        gate: gate.to_owned(),
        ok,
        detail,
    }
}

fn must(condition: bool, message: impl FnOnce() -> String) -> Result<(), Thrown> {
    if condition { Ok(()) } else { Err(message()) }
}

fn assess(root: &str) -> Result<BuiltAsSpecifiedReport, Thrown> {
    assess_built_as_specified(root, None, &AssessOptions::default()).map_err(|e| e.message)
}

fn number_or_no(value: Option<f64>) -> String {
    value.map_or_else(|| "no".to_owned(), sb_js::number::number_to_string)
}

/// The `mkdtempSync` of the fixtures' root, under the environment's temporary folder.
fn make_root(env: &Env) -> Result<String, Thrown> {
    let tmp = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env.get(*name).filter(|value| !value.is_empty()))
        .map_or("/tmp", String::as_str);
    let prefix = path::join(&[tmp, "strada-gate-liveness-"]);
    loop {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let root = format!(
            "{prefix}{}",
            sb_js::uuid_v4(bytes).chars().take(6).collect::<String>()
        );
        match std::fs::create_dir(&root) {
            Ok(()) => return Ok(root),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "{}, mkdtemp '{prefix}XXXXXX'",
                    sb_log::node_fs::reason(&error)
                ));
            }
        }
    }
}

fn write_fixtures(root: &str) -> Result<(), Thrown> {
    put(
        root,
        "ProjectSettings/EditorBuildSettings.asset",
        b"EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Orchard.unity\n    guid: 00000000000000000000000000000001\n",
        None,
    )?;
    let scene = format!("{HEADER}{SCENE}");
    put(
        root,
        "Assets/Scenes/Orchard.unity",
        scene.as_bytes(),
        Some("5ce5e5e5e5e5e5e5e5e5e5e5e5e5e5e5"),
    )?;
    let prefab = format!("{HEADER}{PREFAB}");
    put(
        root,
        "Assets/Prefabs/Lantern.prefab",
        prefab.as_bytes(),
        Some("11111111111111111111111111111111"),
    )?;
    put(
        root,
        "Assets/Art/flat.png",
        &png(64, 64, false)?,
        Some("22222222222222222222222222222222"),
    )?;
    put(
        root,
        "Assets/Art/real.png",
        &png(64, 64, true)?,
        Some("33333333333333333333333333333333"),
    )?;
    put(
        root,
        "Assets/Scripts/Builder.cs",
        b"public class Builder { void B() { GameObject.CreatePrimitive(PrimitiveType.Cube); } }",
        Some("44444444444444444444444444444444"),
    )?;
    // A pipe table whose rows open with an arrival id: the schedule the parser recognises.
    put(
        root,
        "docs/Game_GDD.md",
        b"# GDD\n\n| Arrives | Feature |\n|---|---|\n| Dock 3 | Lantern |\n| Dock 5 | Windmill |\n",
        None,
    )?;
    put(
        root,
        "Assets/Audio/long.wav",
        &wav(2.0, 1),
        Some("55555555555555555555555555555555"),
    )?;
    put(
        root,
        "Assets/Audio/blip.wav",
        &wav(0.15, 2),
        Some("66666666666666666666666666666666"),
    )?;
    put(
        root,
        "Assets/Audio/blip-copy.wav",
        &wav(0.15, 2),
        Some("77777777777777777777777777777777"),
    )
}

fn placeholder_sprites(root: &str) -> Result<String, Thrown> {
    must(
        is_placeholder_grade_png(&path::join(&[root, "Assets/Art/flat.png"])),
        || "a flat 64×64 PNG was not classified placeholder-grade".to_owned(),
    )?;
    must(
        !is_placeholder_grade_png(&path::join(&[root, "Assets/Art/real.png"])),
        || "a noisy 64×64 PNG was classified placeholder-grade".to_owned(),
    )?;
    Ok("flat → placeholder, noise → real".to_owned())
}

fn structural_refusal(root: &str) -> Result<String, Thrown> {
    let report = assess(root)?;
    must(report.measured, || "the scan did not run".to_owned())?;
    must(
        report
            .refusal
            .as_deref()
            .is_some_and(|refusal| refusal.contains("render NOTHING")),
        || {
            format!(
                "no refusal on a scene with 0 renderers and a CreatePrimitive script (got: {})",
                report.refusal.as_deref().unwrap_or("none")
            )
        },
    )?;
    let placeholders = report.art_inventory.placeholder_sprites;
    must(placeholders == 1, || {
        format!("placeholder count {placeholders}, expected 1")
    })?;
    Ok("refuses a renderer-less scene; counts 1 placeholder".to_owned())
}

fn audio_inventory(root: &str) -> Result<String, Thrown> {
    let clip = |name: &str| measure_audio_clip(&path::join(&[root, name]));
    let long = clip("Assets/Audio/long.wav");
    let blip = clip("Assets/Audio/blip.wav");
    let copy = clip("Assets/Audio/blip-copy.wav");
    must(long.seconds.is_some_and(|s| (s - 2.0).abs() < 0.01), || {
        format!("a 2 s WAV measured {} seconds", number_or_no(long.seconds))
    })?;
    must(
        blip.seconds.is_some_and(|s| (s - 0.15).abs() < 0.01),
        || {
            format!(
                "a 0.15 s WAV measured {} seconds",
                number_or_no(blip.seconds)
            )
        },
    )?;
    must(blip.hash.is_some() && blip.hash == copy.hash, || {
        "byte-identical clips did not hash the same".to_owned()
    })?;
    must(long.hash != blip.hash, || {
        "different clips hashed the same".to_owned()
    })?;
    let inventory = assess(root)?.art_inventory;
    must(inventory.audio == 3, || {
        format!("audio count {}, expected 3", inventory.audio)
    })?;
    must(inventory.duplicate_audio == 1, || {
        format!("duplicate count {}, expected 1", inventory.duplicate_audio)
    })?;
    must(inventory.short_audio == 2, || {
        format!("short-clip count {}, expected 2", inventory.short_audio)
    })?;
    Ok("3 clips: durations measured, 1 duplicate, 2 blips".to_owned())
}

fn scheduled_elements(root: &str) -> Result<String, Thrown> {
    let doc = find_design_doc(root).map_err(|e| e.message)?;
    let expected = path::join(&[root, "docs", "Game_GDD.md"]);
    must(doc.as_deref() == Some(expected.as_str()), || {
        format!(
            "findDesignDoc returned {}",
            doc.as_deref().unwrap_or("null")
        )
    })?;
    let scope = assess_spec_scope(root, None, None, None).map_err(|e| e.message)?;
    must(scope.scheduled == 2, || {
        format!("parsed {} scheduled elements, expected 2", scope.scheduled)
    })?;
    let missing: Vec<JsString> = scope
        .missing
        .iter()
        .map(|m| m.name.clone().into())
        .collect();
    must(missing.iter().any(|name| *name == "Windmill"), || {
        let names: Vec<String> = missing.iter().map(JsString::to_string_lossy).collect();
        let listed = names.join(", ");
        format!(
            "an unimplemented element was not reported missing (missing: {})",
            if listed.is_empty() { "none" } else { &listed }
        )
    })?;
    Ok(format!(
        "finds the GDD, schedules 2, reports {} unimplemented",
        missing.len()
    ))
}

fn local_model_availability(root: &str, device: DeviceCapability) -> Result<String, Thrown> {
    // The catalog is device-gated: on a machine it supports nothing for, only the runner's
    // marker path can be proven, and the detail says so.
    let spec = default_model_for(LocalModelKind::TextToImage, device);
    let Some(any) = spec.or_else(|| {
        LOCAL_MODEL_CATALOG
            .iter()
            .find(|s| s.kind == LocalModelKind::TextToImage)
    }) else {
        return Err("no text-to-image model in the catalog at all".to_owned());
    };
    let available = || real_local_availability(Some(device))(LocalModelKind::TextToImage);
    let installed = |id: &str| LocalModelRunner::default().is_model_installed(id);
    let fake = path::join(&[root, "assets-local"]);
    sb_unity::assets_local::with_var("STRADA_ASSETS_LOCAL_ROOT", &fake, || {
        must(!available(), || {
            "availability said true for an empty model root".to_owned()
        })?;
        must(!installed(&any.id), || {
            "the runner saw a marker in an empty root".to_owned()
        })?;
        put(&fake, "venv/bin/python3", b"", None)?;
        put(&fake, &format!(".installed-{}", any.id), b"probe\n", None)?;
        // A marker is not an installation: the weights have to be on disk.
        must(!installed(&any.id), || {
            "the runner called a model with no weights installed".to_owned()
        })?;
        let snapshot = path::join(&[&hf_weights_dir(&any.weights_ref), "snapshots", "probe"]);
        let cached = path::relative(&fake, &snapshot, || fake.clone());
        let fallback = vec!["unet/diffusion_pytorch_model.safetensors".to_owned()];
        for name in any.weight_files.as_ref().unwrap_or(&fallback) {
            put(&fake, &path::join(&[&cached, name]), b"weights\n", None)?;
        }
        must(installed(&any.id), || {
            "the runner did not see the installed model".to_owned()
        })?;
        if let Some(spec) = spec {
            must(available(), || {
                format!(
                    "availability said false with venv and .installed-{} present",
                    spec.id
                )
            })?;
        }
        Ok::<(), Thrown>(())
    })?;
    let Some(spec) = spec else {
        return Ok(format!(
            "catalog offers no text-to-image model on this device (availability is false by design); runner marker+weights path proven with {}",
            any.id
        ));
    };
    let here = if installed(&spec.id) {
        "installed"
    } else {
        "not installed"
    };
    Ok(format!(
        "turns true with a marker AND cached weights, false without either; this machine: {here} ({})",
        spec.id
    ))
}

fn scene_binding(root: &str) -> Result<String, Thrown> {
    bind_sprite(
        &path::join(&[root, "Assets/Prefabs/Lantern.prefab"]),
        "33333333333333333333333333333333",
        &BindOptions::default(),
    )
    .map_err(|said| said.0.to_string_lossy())?;
    let text: Vec<u16> = format!("{HEADER}{PREFAB}").encode_utf16().collect();
    let prefab = prefab_root(&text).map_err(|e| e.message)?;
    place_prefab(
        &path::join(&[root, "Assets/Scenes/Orchard.unity"]),
        "11111111111111111111111111111111",
        &prefab,
        &PlaceOptions::default(),
    )
    .map_err(|e| e.message)?;
    let renderers = assess(root)?.shipped_renderers;
    must(renderers == 1, || {
        format!("placed prefab renderer not counted (shippedRenderers={renderers})")
    })?;
    Ok("a bound, placed prefab is counted as shipped".to_owned())
}

/// Every probe on throwaway fixtures: no Unity, no network. `Err` is what setting them up
/// threw.
pub fn probe_gate_liveness(env: &Env) -> Result<Vec<GateProbe>, String> {
    probe_gate_liveness_on(env, probe_device())
}

/// [`probe_gate_liveness`] for a given device: the model catalog is gated on it.
pub fn probe_gate_liveness_on(
    env: &Env,
    device: DeviceCapability,
) -> Result<Vec<GateProbe>, String> {
    let root = make_root(env)?;
    let probes = write_fixtures(&root).map(|()| {
        vec![
            probe("placeholder-sprite classifier", || {
                placeholder_sprites(&root)
            }),
            probe("structural delivery refusal", || structural_refusal(&root)),
            probe("audio inventory", || audio_inventory(&root)),
            probe("GDD scheduled elements (spec-scope)", || {
                scheduled_elements(&root)
            }),
            probe("local model availability", || {
                local_model_availability(&root, device)
            }),
            probe("scene binding (bind + place)", || scene_binding(&root)),
        ]
    });
    // `rmSync(root, { recursive: true, force: true })`.
    let _ = std::fs::remove_dir_all(&root);
    probes
}

/// One line for the boot report, plus a notice per dead gate.
pub fn summarize_gate_liveness(probes: &[GateProbe]) -> GateSummary {
    let dead: Vec<String> = probes
        .iter()
        .filter(|p| !p.ok)
        .map(|p| format!("GATE DEAD: {} — {}", p.gate, p.detail))
        .collect();
    GateSummary {
        summary: format!(
            "Gate liveness: {}/{} gates fire on their fixtures",
            probes.len() - dead.len(),
            probes.len()
        ),
        dead,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::put;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_meta_file_that_cannot_be_written_is_the_one_named() {
        let dir = sb_replay::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(format!("{root}/a.png.meta")).unwrap();
        assert_eq!(
            put(&root, "a.png", b"x", Some("11")).unwrap_err(),
            format!("EISDIR: illegal operation on a directory, open '{root}/a.png.meta'")
        );
    }
}

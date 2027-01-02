//! `prerender-frames.test.ts`. The Unity CLI is a `#!/bin/sh` stand-in; `pkill` is never run.

#![allow(clippy::unwrap_used)]

mod sprite_common;
mod uni3_common;

// Unix only: the mode bit of the stand-in.
use std::cell::RefCell;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::{IToolBase as _, ToolExecutionResult};
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_proc::host::{SystemHost, exec_file};
// Unix only: only the stand-in needs a folder.
#[cfg(unix)]
use sb_replay::TempDir;
use sb_unity::agents::tools::unity::prerender_frames::{
    PrerenderFramesTool, PrerenderStyle, StyleDefaults, StyleInput, build_render_script,
    material_for_shading, resolve_prerender_style,
};
// Unix only: only the stand-in cases read it back.
#[cfg(unix)]
use sb_unity::agents::tools::unity::sprite_generate::sprite_meta;
use sb_unity::agents::tools::unity::unity_cli_path::resolve_unity_cli_path_in;
use sb_unity::assets_local::test_hooks::set_env;
use sprite_common::{Project, is_error, said};
use uni3_common::execute;

fn style(width: [f64; 3], head: f64, outline: f64, shading: &str) -> PrerenderStyle {
    PrerenderStyle {
        body_color: "#5b6770".into(),
        shading: shading.into(),
        width_scale: width,
        head_scale: head,
        outline_width: outline,
        outline_color: "#000000".into(),
    }
}

fn script(style: &PrerenderStyle) -> String {
    build_render_script(style).unwrap()
}

fn plain() -> PrerenderStyle {
    style([1.0, 1.0, 1.0], 1.0, 1.0, "flat")
}

fn all_matches(text: &str, pattern: &str) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut re = RegExp::from_str(pattern, "g").unwrap();
    let mut out = Vec::new();
    while let Some(m) = re.exec(&units) {
        out.push(String::from_utf16_lossy(&units[m.index..m.end]));
    }
    out
}

// it: no profile means no styling: no squash, no body tint, matte material (Codex 2026-09-11 B#21)
#[test]
fn no_profile_means_no_styling() {
    let mut none = style([1.0, 1.0, 1.0], 1.0, 0.0, "flat");
    none.body_color = "#9aa0a6".into();
    let neutral = script(&none);
    assert!(neutral.contains(r#"bodyMat.SetFloat("_Glossiness", 0.1f)"#));
    assert!(!neutral.contains(r#"bodyMat.SetFloat("_Glossiness", 0.82f)"#));
    let glossy = script(&style([0.8, 1.5, 0.8], 0.85, 1.0, "glossy"));
    assert!(glossy.contains(r#"bodyMat.SetFloat("_Glossiness", 0.82f)"#));
    let material = |shading: Option<&str>| {
        let m = material_for_shading(shading.map(JsString::from).as_ref());
        (m.glossiness, m.metallic)
    };
    assert_eq!(material(Some("glossy")), (0.82, 0.0));
    assert_eq!(material(Some("pbr-realistic")), (0.5, 0.1));
    assert_eq!(material(None), (0.1, 0.0));
}

// it: embeds the lighting, the stylize stage, and the synchronous RT capture
#[test]
fn the_script_embeds_lighting_stylize_and_capture() {
    let script = script(&style([1.14, 0.88, 1.14], 1.09, 1.0, "flat"));
    for part in [
        "KeyLight",
        "RenderTexture(768, 768, 24",
        "ReadPixels",
        "Strada/Outline",
        "Cull Front",
    ] {
        assert!(script.contains(part), "{part}");
    }
    assert!(!script.contains("CaptureScreenshot"));
}

// it: lights the scene neutrally: white lights and a grey ambient, so the render shows the model's own colours
#[test]
fn the_scene_is_lit_neutrally() {
    let script = script(&plain());
    for light in ["key", "fill", "rim"] {
        assert!(
            script.contains(&format!("{light}.color = Color.white;")),
            "{light}"
        );
    }
    let ambients = all_matches(
        &script,
        r"RenderSettings\.ambient\w+Color = new Color\(([^)]*)\)",
    );
    assert_eq!(ambients.len(), 3);
    for found in ambients {
        let args = found
            .split_once("new Color(")
            .unwrap()
            .1
            .trim_end_matches(')');
        let channels: Vec<&str> = args.split(',').map(str::trim).collect();
        assert_eq!(channels[0], channels[2], "{args}");
        assert_eq!(channels[1], channels[2], "{args}");
    }
}

// it: outlines in the colour the profile asked for, and in black when it asked for none
#[test]
fn outlines_in_the_profiles_colour_or_black() {
    let mut coloured = plain();
    coloured.outline_color = "#2d3a4f".into();
    assert!(script(&coloured).contains("Color) = (0.176,0.227,0.31,1)"));
    assert!(script(&plain()).contains("Color) = (0,0,0,1)"));
    let resolved = |explicit: Option<&str>, profile: Option<&str>| {
        let input = StyleInput {
            outline_color: explicit.map(sb_js::json::Value::from),
            ..StyleInput::default()
        };
        let defaults = StyleDefaults {
            outline_color: profile.map(JsString::from),
            ..StyleDefaults::default()
        };
        resolve_prerender_style(&input, &defaults)
            .unwrap()
            .outline_color
            .to_string_lossy()
    };
    assert_eq!(resolved(None, Some("#2d3a4f")), "#2d3a4f");
    assert_eq!(resolved(Some("#ffffff"), Some("#2d3a4f")), "#ffffff");
    assert_eq!(resolved(None, None), "#000000");
}

// it: gives every skinned renderer the profile's own material — no renderer gets a second, built-in one
#[test]
fn every_skinned_renderer_gets_the_profiles_material() {
    let glossy = script(&style([1.0, 1.0, 1.0], 1.0, 0.0, "glossy"));
    assert!(glossy.contains("smr.sharedMaterial = bodyMat;"));
    let (_, stylize) = glossy.split_once("static void StylizeForGame").unwrap();
    assert_eq!(stylize.matches("new Material(").count(), 2);
    assert!(!glossy.contains("smr.name.ToLowerInvariant()"));
}

// it: can disable the outline shell
#[test]
fn the_outline_shell_can_be_disabled() {
    assert!(script(&style([1.14, 0.88, 1.14], 1.09, 0.0, "flat")).contains("if (false)"));
}

// it: keeps an explicit no-outline, and asks for none when nothing does
#[test]
fn an_explicit_no_outline_is_kept() {
    let width = |explicit: f64, profile: Option<f64>| {
        let input = StyleInput {
            outline_width: explicit,
            ..StyleInput::default()
        };
        let defaults = StyleDefaults {
            outline_width: profile,
            ..StyleDefaults::default()
        };
        resolve_prerender_style(&input, &defaults)
            .unwrap()
            .outline_width
    };
    assert_eq!(width(f64::NAN, Some(0.0)), 0.0);
    assert_eq!(width(f64::NAN, None), 0.0);
    assert_eq!(width(2.0, Some(0.0)), 2.0);
    assert_eq!(width(f64::NAN, Some(1.5)), 1.5);
    let nothing =
        resolve_prerender_style(&StyleInput::default(), &StyleDefaults::default()).unwrap();
    assert_eq!(nothing.body_color, JsString::from("#9aa0a6"));
    assert_eq!(nothing.width_scale, [1.0, 1.0, 1.0]);
    assert_eq!(nothing.head_scale, 1.0);
    assert_eq!(nothing.shading, JsString::from("flat"));
}

/// The tool with the program's own `execFile`, except that `pkill` is never run.
fn tool() -> PrerenderFramesTool {
    PrerenderFramesTool::with_exec(Rc::new(|file, args, options, done| {
        if file == "pkill" {
            return Ok(());
        }
        exec_file(
            &SystemHost::default(),
            file,
            args,
            options,
            move |error, _, _| done(error),
        )
    }))
}

fn render(project: &Project, cli: &str, input: &str) -> ToolExecutionResult {
    set_env(Some(vec![
        ("HOME".to_owned(), project.path("home")),
        ("STRADA_UNITY_CLI".to_owned(), cli.to_owned()),
    ]));
    execute(tool(), input, project.context())
}

fn with_prefab(rel: &str) -> Project {
    let project = Project::new();
    project.put(rel, "yaml");
    project
}

// it: honours read-only mode
#[test]
fn prerender_honours_read_only_mode() {
    let project = Project::new();
    let mut context = project.context();
    context.read_only = true;
    let r = execute(tool(), r#"{"prefab":"Assets/X.prefab"}"#, context);
    assert!(is_error(&r));
}

// it: rejects non-prefab inputs and missing prefabs
#[test]
fn rejects_non_prefabs_and_missing_prefabs() {
    let project = Project::new();
    for input in [
        r#"{"prefab":"Assets/X.fbx"}"#,
        r#"{"prefab":"Assets/Missing.prefab"}"#,
    ] {
        assert!(is_error(&render(&project, "/none", input)), "{input}");
    }
}

/// The path as it was given, half of a surrogate pair included.
#[test]
fn a_missing_prefab_is_quoted_unit_for_unit() {
    let r = render(
        &Project::new(),
        "/none",
        r#"{"prefab":"Assets/\ud800.prefab"}"#,
    );
    let mut expected: Vec<u16> = "Error: prefab not found: Assets/".encode_utf16().collect();
    expected.push(0xd800);
    expected.extend(".prefab".encode_utf16());
    assert_eq!(r.content.units(), expected);
}

// it: looks for the Unity CLI under the current user's home, not a hardcoded one
#[test]
fn the_cli_is_looked_for_under_the_users_home() {
    assert_eq!(
        resolve_unity_cli_path_in(&[], "/home/ci"),
        // `join(home, ".unity", "bin", "unity")`, the system's separator.
        sb_js::path::join(&["/home/ci", ".unity", "bin", "unity"])
    );
    let env = [(
        "STRADA_UNITY_CLI".to_owned(),
        "/opt/unity/bin/unity".to_owned(),
    )];
    assert_eq!(
        resolve_unity_cli_path_in(&env, "/home/ci"),
        "/opt/unity/bin/unity"
    );
    assert!(!resolve_unity_cli_path_in(&[], "/home/ci").contains("okan"));
}

// it: names the path it checked and the override when the CLI is missing
#[test]
fn a_missing_cli_names_the_path_and_the_override() {
    let project = with_prefab("Assets/X.prefab");
    let missing = project.path("no-such-unity");
    let r = render(&project, &missing, r#"{"prefab":"Assets/X.prefab"}"#);
    assert!(is_error(&r));
    let text = said(&r);
    assert!(text.contains(&missing), "{text}");
    assert!(text.contains("STRADA_UNITY_CLI"), "{text}");
    assert!(!text.contains("/Users/okan"), "{text}");
}

// it: rejects output outside Assets/
#[test]
fn rejects_output_outside_assets() {
    let project = with_prefab("Assets/X.prefab");
    let r = render(
        &project,
        "/none",
        r#"{"prefab":"Assets/X.prefab","outDir":"Elsewhere"}"#,
    );
    assert!(is_error(&r));
    assert!(said(&r).contains("Assets"));
}

/// A stand-in for `unity open`: a detached "editor" lands two frames later.
// Unix only: writes a `#!/bin/sh` stand-in for the Unity CLI and sets its mode bit.
#[cfg(unix)]
fn fake_cli(dir: &TempDir, wait: u32, frames: [&str; 2], exit: u32) -> String {
    let path = dir.join("unity");
    let [first, second] = frames;
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             ARGS=\"$4\"\n\
             OUT=$(printf '%s' \"$ARGS\" | sed -n 's/.*-outDir \"\\([^\"]*\\)\".*/\\1/p')\n\
             LOG=$(printf '%s' \"$ARGS\" | sed -n 's/.*-logFile \"\\([^\"]*\\)\".*/\\1/p')\n\
             ( sleep {wait}; mkdir -p \"$OUT\"; : > \"$OUT/{first}\"; : > \"$OUT/{second}\"; echo STRADA-RENDER-OK > \"$LOG\" ) >/dev/null 2>&1 &\n\
             exit {exit}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

// it: keeps waiting for frames when the CLI wrapper exits nonzero after handing off
// Unix only: runs the `#!/bin/sh` stand-in for the Unity CLI.
#[cfg(unix)]
#[test]
fn a_nonzero_wrapper_exit_keeps_waiting_for_frames() {
    let project = with_prefab("Assets/Cactus.prefab");
    let dir = TempDir::new().unwrap();
    let cli = fake_cli(&dir, 3, ["frame_000.png", "frame_001.png"], 3);
    let r = render(&project, &cli, r#"{"prefab":"Assets/Cactus.prefab"}"#);
    assert_eq!(r.is_error, None, "{}", said(&r));
    assert!(said(&r).contains("2 frames rendered"));
}

/// The folder is named after the prefab as it was given, half of a surrogate pair included.
// Unix only: runs the `#!/bin/sh` stand-in for the Unity CLI.
#[cfg(unix)]
#[test]
fn the_default_folder_keeps_the_prefabs_units() {
    // On the disk a lone surrogate is U+FFFD.
    let project = with_prefab("Assets/x\u{fffd}.prefab");
    let dir = TempDir::new().unwrap();
    let cli = fake_cli(&dir, 0, ["frame_000.png", "frame_045.png"], 0);
    let r = render(&project, &cli, r#"{"prefab":"Assets/x\ud800.prefab"}"#);
    let mut folder: Vec<u16> = "Assets/Art/Prerendered/x".encode_utf16().collect();
    folder.push(0xd800);
    assert!(
        r.content
            .units()
            .windows(folder.len())
            .any(|at| at == folder),
        "{}",
        said(&r)
    );
}

// it: a frame meta with PPU 16, a custom pivot and two slices survives a re-render; a wrong-importer one is replaced
// Unix only: runs the `#!/bin/sh` stand-in for the Unity CLI.
#[cfg(unix)]
#[test]
fn an_authored_frame_meta_survives_a_re_render() {
    let project = with_prefab("Assets/Cactus.prefab");
    let dir = TempDir::new().unwrap();
    let cli = fake_cli(&dir, 1, ["frame_000.png", "frame_045.png"], 0);
    let out = "Assets/Art/Prerendered/Cactus";
    project.mkdir(out);
    let authored = sprite_meta("0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a")
        .replacen("spritePixelsToUnits: 100", "spritePixelsToUnits: 16", 1)
        .replacen("spritePivot: {x: 0.5, y: 0.5}", "spritePivot: {x: 0.25, y: 0}", 1)
        .replacen(
            "    sprites: []",
            "    sprites:\n    - name: Cactus_0\n      rect: {x: 0, y: 0, width: 32, height: 32}\n    - name: Cactus_1\n      rect: {x: 32, y: 0, width: 32, height: 32}",
            1,
        );
    project.put(&format!("{out}/frame_000.png.meta"), &authored);
    let wrong = "1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b";
    project.put(
        &format!("{out}/frame_045.png.meta"),
        format!("fileFormatVersion: 2\nguid: {wrong}\nDefaultImporter:\n  externalObjects: {{}}\n"),
    );
    let r = render(&project, &cli, r#"{"prefab":"Assets/Cactus.prefab"}"#);
    assert_eq!(r.is_error, None, "{}", said(&r));
    assert!(said(&r).contains("2 frames rendered"));
    assert_eq!(project.text(&format!("{out}/frame_000.png.meta")), authored);
    assert_eq!(
        project.text(&format!("{out}/frame_045.png.meta")),
        sprite_meta(wrong)
    );
}

// `prerender-frames.ts`: an editor that writes no frame is given thirty minutes, then reaped
#[test]
fn a_render_with_no_frames_is_given_up_after_thirty_minutes_and_reaped() {
    let project = with_prefab("Assets/X.prefab");
    project.put("cli", "never run");
    set_env(Some(vec![
        ("HOME".to_owned(), project.path("home")),
        ("STRADA_UNITY_CLI".to_owned(), project.path("cli")),
    ]));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let asked = Rc::clone(&calls);
    let tool = PrerenderFramesTool::with_exec(Rc::new(move |file, args, _, _| {
        let what = if file == "pkill" {
            format!("pkill {}", args.join(" "))
        } else {
            args.first().cloned().unwrap_or_default()
        };
        asked.borrow_mut().push(what);
        Ok(())
    }));
    let input = sb_js::json::parse(r#"{"prefab":"Assets/X.prefab"}"#).unwrap();
    let input = input.as_object().unwrap().clone();
    let context = project.context();
    let (said_then, waited) = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let from = sb_rt::date_now();
        let out = tool.execute(input, context).await.unwrap();
        let text = out.content.to_string_lossy();
        ((text, out.is_error), sb_rt::date_now() - from)
    })
    .unwrap();

    assert_eq!(
        said_then,
        (
            "Error: render produced no frames (timed out waiting — see prerender.log)".to_owned(),
            Some(true)
        )
    );
    // Virtual time: the wait is the thirty minutes to the millisecond.
    assert_eq!(waited, 30.0 * 60_000.0);
    assert_eq!(*calls.borrow(), ["open", "pkill -f StradaPrerenderRun"]);
}

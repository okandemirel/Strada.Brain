//! `campaign/build-status.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::Cell;
use std::fs;
use std::rc::Rc;

use sb_acceptance::campaign::build_status::*;
use sb_acceptance::campaign::delivery_package::DeliveryPackageView;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::built_as_specified::{
    ArtInventory, BuiltAsSpecifiedReport, SceneStructure,
};

fn report() -> BuiltAsSpecifiedReport {
    BuiltAsSpecifiedReport {
        measured: true,
        shipped_scenes: vec![SceneStructure {
            scene: "Assets/Scenes/Atrium.unity".to_owned(),
            ..SceneStructure::default()
        }],
        shipped_renderers: 15,
        shipped_world_renderers: 11,
        shipped_project_refs: 9,
        shipped_built_in_refs: 2,
        shipped_mesh_renderers: 3,
        shipped_sprite_renderers: 12,
        art_inventory: ArtInventory {
            prefabs: 8,
            models: 3,
            sprites: 48,
            placeholder_sprites: 17,
            audio: 6,
            duplicate_audio: 1,
            short_audio: 2,
            ..ArtInventory::default()
        },
        unbound_prefabs: vec!["a".to_owned()],
        unbound_sprites: vec!["s".to_owned(), "t".to_owned()],
        bound_placeholder_sprites: 5,
        incomplete: vec!["Assets/Big.unity skipped: over size cap".to_owned()],
        ..BuiltAsSpecifiedReport::default()
    }
}

/// A measurer that answers at once, and how often it was called.
fn measurer(calls: &Rc<Cell<u32>>) -> Measurer {
    let calls = Rc::clone(calls);
    Rc::new(move |_| {
        calls.set(calls.get() + 1);
        Ok(sb_rt::start(async { Ok(report()) }))
    })
}

fn build(input: BuildStatusInput) -> BuildStatus {
    sb_rt::run(build_build_status(input)).unwrap().unwrap()
}

fn measuring(root: Option<&str>) -> BuildStatusInput {
    BuildStatusInput {
        project_root: root.map(str::to_owned),
        measure: true,
        measurer: Some(measurer(&Rc::new(Cell::new(0)))),
        ..BuildStatusInput::default()
    }
}

#[test]
fn does_not_measure_unless_asked() {
    let calls = Rc::new(Cell::new(0));
    let status = build(BuildStatusInput {
        project_root: Some("/p".to_owned()),
        measurer: Some(measurer(&calls)),
        ..BuildStatusInput::default()
    });
    assert_eq!(calls.get(), 0);
    assert!(status.measurement.is_none());
    assert!(status.campaign.is_none());
    assert!(status.guardian.is_none());
}

#[test]
fn summarizes_the_delivery_gate_report_when_asked() {
    let status = build(BuildStatusInput {
        now: Some(1_800_000_000_000.0),
        ..measuring(Some("/p"))
    });
    let m = status.measurement.unwrap();
    assert!(m.measured);
    assert_eq!(m.refusal, None);
    assert_eq!(m.shipped_scenes, ["Assets/Scenes/Atrium.unity"]);
    assert_eq!(m.shipped_renderers, 15);
    assert_eq!(m.art_inventory.placeholder_sprites, 17);
    assert_eq!(m.bound_placeholder_sprites, 5);
    assert_eq!(
        m.unbound,
        UnboundCounts {
            prefabs: 1,
            models: 0,
            sprites: 2
        }
    );
    assert_eq!(m.incomplete, ["Assets/Big.unity skipped: over size cap"]);
    let measured_at = summarize_measurement(&report(), None).unwrap().measured_at;
    assert_eq!(measured_at.as_bytes()[4], b'-');
    assert!(measured_at.bytes().take(4).all(|b| b.is_ascii_digit()));
}

#[test]
fn reports_a_measurement_failure_instead_of_hiding_it() {
    let failing = build(BuildStatusInput {
        measurer: Some(Rc::new(|_| Err("EACCES Assets/".to_owned()))),
        ..measuring(Some("/p"))
    });
    assert!(failing.measurement.is_none());
    assert_eq!(failing.measurement_error.as_deref(), Some("EACCES Assets/"));

    let no_root = build(measuring(None));
    assert!(no_root.measurement.is_none());
    assert!(
        no_root
            .measurement_error
            .unwrap()
            .contains("No project path")
    );
}

#[test]
fn carries_the_stored_delivery_package_and_null_without_a_campaign_layer() {
    let view = DeliveryPackageView {
        latest: None,
        latest_revision: None,
        latest_stored_at: None,
        index: Vec::new(),
        note: Some("no delivery has been packaged on this machine yet".to_owned()),
    };
    let served = build(BuildStatusInput {
        delivery_packages: Some(view.clone()),
        ..BuildStatusInput::default()
    });
    assert_eq!(served.delivery_packages, Some(view));
    let none = build(BuildStatusInput::default());
    assert!(none.delivery_packages.is_none());
}

#[test]
fn measures_a_real_project_without_holding_the_event_loop() {
    let dir = TempDir::new().unwrap();
    for d in 0..20 {
        let pack = dir.join(&format!("Assets/Pack/D{d}"));
        fs::create_dir_all(&pack).unwrap();
        for f in 0..15 {
            let guid = d * 100 + f;
            fs::write(
                format!("{pack}/m{f}.mat.meta"),
                format!("guid: {guid:032}\n"),
            )
            .unwrap();
        }
    }
    let root = dir.path();
    let (status, ticks) = sb_rt::run(async move {
        let real = || BuildStatusInput {
            project_root: Some(root.clone()),
            measure: true,
            ..BuildStatusInput::default()
        };
        build_build_status(real()).await.unwrap();
        let running = Rc::new(Cell::new(true));
        let ticks = Rc::new(Cell::new(0));
        let beat = {
            let (running, ticks) = (Rc::clone(&running), Rc::clone(&ticks));
            sb_rt::start(async move {
                while running.get() {
                    sb_rt::set_immediate().await;
                    ticks.set(ticks.get() + 1);
                }
            })
        };
        let status = build_build_status(real()).await.unwrap();
        running.set(false);
        let seen = ticks.get();
        beat.await;
        (status, seen)
    })
    .unwrap();
    assert_eq!(status.measurement_error, None);
    assert!(status.measurement.is_some());
    assert!(ticks > 20, "{ticks}");
}

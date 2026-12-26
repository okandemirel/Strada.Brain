//! `campaign/acceptance-constructs.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::acceptance_constructs::{DI_PREFIX, constructs_named_by};
use sb_acceptance::campaign::scope_types::AcceptanceCheckBody;

fn named(parts: &AcceptanceCheckBody) -> Vec<String> {
    constructs_named_by(parts).unwrap()
}

fn body(text: &str) -> AcceptanceCheckBody {
    AcceptanceCheckBody {
        body: Some(text.into()),
        ..Default::default()
    }
}

#[test]
fn names_a_framework_type_the_body_spells_from_the_root() {
    let found = named(&body(
        "var view = Find<global::Strada.Core.Sync.EntityView>(\"Ship\");\nAssert.That(view, Is.Not.Null);",
    ));
    assert_eq!(found, ["Strada.Core.Sync.EntityView"]);
}

#[test]
fn names_a_modules_construct_by_the_path_the_body_wrote_member_access_included() {
    let found = named(&body(
        "var screens = global::Strada.Modules.ScreenModule.ScreenStack.Current;",
    ));
    assert_eq!(found, ["Strada.Modules.ScreenModule.ScreenStack.Current"]);
}

#[test]
fn records_a_type_resolved_through_the_frameworks_registration_as_the_registration() {
    let found = named(&AcceptanceCheckBody {
        setup: Some("yield return Boot();".into()),
        ..body(
            "var beam = Service<global::Game.Modules.Harbor.IBeamService>();\nAssert.That(beam.Lit, Is.True);",
        )
    });
    assert_eq!(
        found,
        [format!("{DI_PREFIX}Game.Modules.Harbor.IBeamService")]
    );
}

#[test]
fn reads_every_part_the_writer_returned_and_repeats_nothing() {
    let found = named(&AcceptanceCheckBody {
        setup: Some("var a = Service<global::Game.Modules.Harbor.IBeamService>();".into()),
        act: Some("yield return TapViewport(0.5f, 0.5f);".into()),
        observe: Some("global::Strada.Core.Sync.EntityView".into()),
        ..body("var b = Service<global::Game.Modules.Harbor.IBeamService>();")
    });
    assert_eq!(
        found,
        [
            format!("{DI_PREFIX}Game.Modules.Harbor.IBeamService"),
            "Strada.Core.Sync.EntityView".to_owned()
        ]
    );
}

#[test]
fn names_nothing_for_a_check_that_only_reads_the_games_own_surface() {
    let none: [&str; 0] = [];
    let found = named(&body(
        "var ships = Find(\"Ship\");\nAssert.That(ships.Length, Is.EqualTo(3));",
    ));
    assert_eq!(found, none);
    assert_eq!(named(&AcceptanceCheckBody::default()), none);
    assert_eq!(named(&body("")), none);
}

#[test]
fn does_not_take_a_game_type_for_a_framework_one_nor_a_strada_looking_name_that_is_not_the_framework()
 {
    let found = named(&body(
        "var x = global::Game.Modules.Harbor.BeamView.Current;\nvar y = global::StradaLike.Core.Thing.Value;",
    ));
    assert!(found.is_empty());
}

#[test]
fn reads_the_registered_type_up_to_its_first_generic_argument() {
    let found = named(&body(
        "var r = Service<global::Game.Modules.Harbor.IRepo<global::Game.Modules.Harbor.Ship>>();",
    ));
    assert_eq!(found, [format!("{DI_PREFIX}Game.Modules.Harbor.IRepo")]);
}

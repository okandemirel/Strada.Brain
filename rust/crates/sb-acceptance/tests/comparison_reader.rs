//! `campaign/comparison-reader.test.ts`: ordinary ways of writing a bound, English and Turkish, in
//! both directions. The figure is always 30; `_` marks where it stands.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::comparison_reader::read_bound;

fn read(phrase: &str) -> Option<(&'static str, bool)> {
    // The LAST 30 is the figure: an earlier one is part of the sentence.
    let marked = if phrase.contains('_') {
        phrase.to_owned()
    } else {
        format!("{phrase} _")
    };
    let (before, after) = marked.rsplit_once('_').unwrap();
    let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    read_bound(&units(before), &units(after))
        .unwrap()
        .map(|b| (b.side.as_str(), b.strict))
}

type Row = (&'static str, &'static str, bool);

const ENGLISH: [Row; 83] = [
    ("at least _", "min", false),
    ("a minimum of _", "min", false),
    ("_ or more", "min", false),
    ("_ seconds or more", "min", false),
    ("more than _", "min", true),
    ("over _", "min", true),
    ("longer than _ seconds", "min", true),
    ("at most _", "max", false),
    ("up to _", "max", false),
    ("_ or fewer", "max", false),
    ("_ seconds maximum", "max", false),
    ("less than _", "max", true),
    ("fewer than _", "max", true),
    ("under _", "max", true),
    ("below _", "max", true),
    ("_ seconds or longer", "min", false),
    ("_ or above", "min", false),
    ("_ seconds and up to 4 players can join", "none", false),
    ("_ seconds and up to four players can join", "none", false),
    ("_ levels and more than 40 enemies", "none", false),
    ("_ seconds and over 3 rounds", "none", false),
    ("_ seconds or less than 90 with a boost", "none", false),
    ("_ seconds and at least 3 coins", "none", false),
    ("no fewer than _", "min", false),
    ("not fewer than _", "min", false),
    ("no less than _", "min", false),
    ("run at no less than _", "min", false),
    ("never below _", "min", false),
    ("must never drop below _", "min", false),
    ("must not drop below _", "min", false),
    ("cannot fall under _", "min", false),
    ("don't let the frame rate drop below _", "min", false),
    ("should not, at any point, dip below _", "min", false),
    ("no round is shorter than _ seconds", "min", false),
    ("without ever dropping below _", "min", false),
    ("no more than _", "max", false),
    ("not more than _", "max", false),
    ("never more than _", "max", false),
    ("there must never be more than _", "max", false),
    ("must not go over _", "max", false),
    ("must not exceed _", "max", false),
    ("never exceeds _", "max", false),
    ("can't take longer than _", "max", false),
    ("no level may last longer than _", "max", false),
    ("not above _", "max", false),
    ("players with no boosters need more than _", "min", true),
    ("without boosters a run lasts over _", "min", true),
    ("there is no timer and a run lasts more than _", "min", true),
    ("if you do not hurry, a run lasts over _", "min", true),
    ("not only more than _", "min", true),
    ("a player who has not died earns more than _", "min", true),
    ("a player who has no lives left waits over _", "min", true),
    ("you will never get bored with more than _", "min", true),
    ("players who do not pay still get over _", "min", true),
    ("no two of the more than _", "min", true),
    (
        "the list must not contain rounds longer than _",
        "max",
        false,
    ),
    ("does not take the player longer than _", "max", false),
    ("is not allowed to hold more than _", "max", false),
    ("should not be able to carry more than _", "max", false),
    ("do not pause or drop below _", "min", false),
    ("under no circumstances exceed _", "max", false),
    ("avoid rounds longer than _", "max", false),
    (
        "players should not be forced to watch ads longer than _",
        "max",
        false,
    ),
    ("it is not acceptable to drop below _", "min", false),
    ("players who do not play still see more than _", "min", true),
    ("a player who does not have a key waits over _", "min", true),
    ("players that do not use a booster get over _", "min", true),
    ("players that do not use boosters get over _", "min", true),
    (
        "a level that does not contain a round longer than _",
        "max",
        false,
    ),
    (
        "make sure that loading does not keep the player waiting longer than _",
        "max",
        false,
    ),
    (
        "ensure that a wave does not send the player back more than _",
        "max",
        false,
    ),
    (
        "check that the game does not make the player wait longer than _",
        "max",
        false,
    ),
    (
        "the trap must not throw the player back more than _",
        "max",
        false,
    ),
    ("rounds that do not use a booster last over _", "min", true),
    ("a player who does not have more than _", "max", false),
    ("must not, in any level, exceed _", "max", false),
    ("must not, on a slow phone, drop below _", "min", false),
    (
        "should never, even late in the game, be longer than _",
        "max",
        false,
    ),
    ("if it does not, the round lasts over _", "min", true),
    ("not at least _", "unclear", false),
    ("there are _ of them", "none", false),
    ("level _", "none", false),
    ("12 levels at least _ of which are hidden", "min", false),
];

const TURKISH: [Row; 29] = [
    ("en az _", "min", false),
    ("asgari _", "min", false),
    ("_ veya daha fazla", "min", false),
    ("_ ve üzeri", "min", false),
    ("_'dan fazla olmalı", "min", true),
    ("_ saniyeden uzun olmalı", "min", true),
    ("_'un üzerinde olmalı", "min", true),
    ("_ saniyeyi geçmeli", "min", true),
    ("en fazla _", "max", false),
    ("en çok _", "max", false),
    ("_ veya daha az", "max", false),
    ("_ ve altı", "max", false),
    ("_'dan az olmalı", "max", true),
    ("_ saniyeden kısa olmalı", "max", true),
    ("_ fps'in altında olmalı", "max", true),
    ("_'un altına düşmesin", "min", false),
    ("_ fps'in altına asla düşmemeli", "min", false),
    ("_ FPS'nin altına inmemeli", "min", false),
    ("_'dan az olmamalı", "min", false),
    ("_ saniyeden kısa olamaz", "min", false),
    ("_'dan fazla olmasın", "max", false),
    ("_'ten fazla düşman olmamalı", "max", false),
    ("_ saniyeden uzun sürmemeli", "max", false),
    ("_'un üstüne çıkmamalı", "max", false),
    ("_ saniyeyi geçmemeli", "max", false),
    ("_ saniyeyi aşamaz", "max", false),
    ("_ altına düşmesin", "min", false),
    ("_ altına satılır", "none", false),
    ("_ üzerinden hesaplanır", "none", false),
];

const OTHER: [Row; 11] = [
    ("nicht mehr als _", "max", false),
    ("nie unter _", "min", false),
    ("_ fps nicht unterschreiten", "min", false),
    ("no más de _", "max", false),
    ("no menos de _", "min", false),
    ("pas plus de _", "max", false),
    ("≥ _", "min", false),
    (">= _", "min", false),
    ("<= _", "max", false),
    ("> _", "min", true),
    ("= _", "eq", false),
];

#[test]
fn phrase_side() {
    for &(phrase, side, strict) in ENGLISH.iter().chain(&TURKISH).chain(&OTHER) {
        let expected = (side != "none").then_some((side, strict));
        assert_eq!(read(phrase), expected, "{phrase}");
    }
}

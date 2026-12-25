//! `campaign/turkish-bound.test.ts`: Turkish states the comparison after the figure and denies it
//! in the verb, whatever the verb and however far away. The figure is always 30.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::comparison_reader::read_bound;

fn read(phrase: &str) -> Option<(&'static str, bool)> {
    let (before, after) = phrase.split_once('_').unwrap();
    let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    read_bound(&units(before), &units(after))
        .unwrap()
        .map(|b| (b.side.as_str(), b.strict))
}

fn each(rows: &[(&str, &'static str)], strict: bool) {
    for &(phrase, side) in rows {
        assert_eq!(read(phrase), Some((side, strict)), "{phrase}");
    }
}

#[test]
fn phrase_side_the_denial_turns() {
    each(
        &[
            ("_ fps'in altına düşmemesi gerekir", "min"),
            ("_ fps'ten az olmaması gerekiyor", "min"),
            ("_ fps'in altında çalışmamalı", "min"),
            ("_ fps altına düşmeden çalışmalı", "min"),
            ("_ saniyeden kısa sürmeyecek", "min"),
            ("_'dan az gösterilemez", "min"),
            ("_'dan fazla düşman olmaması gerekir", "max"),
            ("_'dan fazla düşman gösterilmemeli", "max"),
            ("_'dan fazla eşya tutulamaz", "max"),
            ("_'dan fazla düşman aynı anda asla bulunmamalı", "max"),
            (
                "_'dan fazla kart oyuncunun elinde hiçbir zaman yer almamalı",
                "max",
            ),
            ("_'dan fazla taş gösterilmez", "max"),
            ("_'dan fazla sandık sahneden çıkarılmamalı", "max"),
            ("_ saniyeden uzun sürmesin", "max"),
            ("_ saniyeyi geçmemesi gerekir", "max"),
            ("_'dan fazla kart ve jeton olmamalı", "max"),
        ],
        false,
    );
}

#[test]
fn phrase_side_as_stated() {
    each(
        &[
            ("_'dan fazla olması gerekir", "min"),
            ("_'dan fazla düşman gösterilmeli", "min"),
            ("_ fps'in üzerinde çalışmalı", "min"),
            ("_ saniyeyi geçmesi gerekir", "min"),
            ("_ saniyeden kısa tamamlanmalı", "max"),
            ("_ fps'in altına düşmesi bir hatadır", "max"),
            ("_ saniyeden uzun sürer ve oyuncu sıkılmaz", "min"),
            ("_'dan fazla puan toplar ama elenmez", "min"),
            ("_'dan fazla olur fakat kaybolmaz", "min"),
            ("_'dan fazla düşman olursa oyun kolaylaşmaz", "min"),
            ("_'dan fazla puan alan oyuncu elenmez", "min"),
            (
                "_ saniyeden uzun süre hasar almadan kalan oyuncu kazanır",
                "min",
            ),
        ],
        true,
    );
}

#[test]
fn a_stage_is_not_the_verb_to_pass() {
    assert_eq!(read("_ aşamalı bir bölüm"), None);
}

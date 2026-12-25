//! Every `requirement-rows.test.ts` case that reads rows, by name
//! (`fixtures/sb-acceptance/W6-ACC2/ported-rows.txt`).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use sb_acceptance::campaign::requirement_identity::decode_requirement;
use sb_acceptance::campaign::requirement_rows::*;
use sb_acceptance::campaign::scope_types::{
    OwnershipReason, RequirementBounds, RequirementKind, RequirementRow, RequirementSource,
    RequirementStatus,
};
use sb_contracts::AppError;
use sb_js::JsString;

const ENGLISH: &[&str] = &[
    "# Orbit Garden — Game Design Document",
    "",
    "## 1. Introduction",
    "This document describes the game. Every reader must read it whole.",
    "",
    "## 2. Orchard Rules",
    "| ID | Requirement |",
    "|---|---|",
    "| FR-1 | The player must press a branch to mark it for pruning. |",
    "| FR-2 | A graft must take in 38 seconds. |",
    "| FR-4 | Pruned wood is added to the compost heap. |",
    "",
    "A pruning order covers at most 23 branches.",
    "Each round lasts 74–95 s.",
    "",
    "### 2.1 Frost Table",
    "Key",
    "Value",
    "Graft time",
    "38 s",
    "Frost checks",
    "3 /day",
    "",
    "## 3. Performance",
    "The game must hold 53 fps while the trees sway.",
    "",
    "## 4. Studio KPIs",
    "Week-2 returners must be at least 31% of installs.",
    "",
    "## 5. Screens",
    "### 5.1 Main Menu",
    "The main menu shows a Play button.",
    "### 5.2 Results Screen",
    "The results screen must show the harvest weight.",
    "",
    "## 6. Visual Mood",
    "The look must feel calm and warm.",
    "",
    "Rules FR-1 through FR-5 are the orchard rules.",
    "",
];
const TURKISH: &[&str] = &[
    "# Yıldız Bahçesi — Oyun Tasarım Belgesi",
    "",
    "## 1. Giriş",
    "Bu belge oyunu ve bir bahçeyi anlatır.",
    "",
    "## 2. Bahçe Kuralları",
    "K-1: Oyuncu bir dala basılı tutarak onu budama için işaretler.",
    "K-2: Bir aşı 38 saniyede tutmalıdır.",
    "K-3: Bir budama emri en fazla 23 dalı kapsar.",
    "",
    "Oyuncu asla aynı anda iki fidan taşıyamaz ve bu bir kuraldır.",
    "Her tur 74–95 saniye sürmelidir.",
    "",
    "3.2 Çiçeklenme Takvimi",
    "Bir tomurcuk 2 saniyede açmalıdır.",
    "",
    "## 5. Stüdyo KPI'ları",
    "İkinci hafta geri dönüş en az %31 olmalıdır.",
    "",
    "## 6. Ekranlar",
    "### 6.1 Ana Menü",
    "### 6.2 Sonuç Ekranı",
    "Sonuç ekranı toplam hasadı göstermelidir.",
    "",
];
const FLATTENED: &[&str] = &[
    "# Orchard Seasons — Game Design Document",
    "",
    "2. TOOLS",
    "2.7 Tool Codes",
    "Tool",
    "Code",
    "Use",
    "Pruning saw",
    "T4",
    "Cuts limbs thicker than a thumb.",
    "Grafting knife",
    "T9",
    "Opens the bark for a scion.",
    "",
    "5. SEASON PLAY",
    "5.6 Grafting rules",
    "Every grafter keeps to the rules below.",
    "GR-1",
    "A scion must come from a tree of the same family as its rootstock.",
    "GR-2",
    "Each graft's healing animation must finish within 0.7 s.",
    "GR-3",
    "A grafted branch bears no fruit until the following season.",
    "GR-4",
    "Two grafts may never share one cut.",
    "GR-5",
    "A failed graft returns its scion to the store.",
    "",
    "7. THE STORE",
    "7.5 Crate Labels",
    "Labels run from C1 to C6; only the first three crates are packed this season.",
    "Crate",
    "Holds",
    "Kept in",
    "C1",
    "Windfall apples gathered after a gale.",
    "Cider shed",
    "C2",
    "Pears picked firm to ripen indoors.",
    "Cool cellar",
    "C3",
    "Quinces wrapped one by one in paper.",
    "Loft",
    "",
    "7.6 Field Notes",
    "Observation",
    "Plot",
    "Rule",
    "Bark split after frost",
    "North row",
    "GR-3",
    "",
];
const MIXED: &[&str] = &[
    "# Rally Garden — Game Design Document",
    "## 2. Risk Management",
    "The store submission must finish within 6 days.",
    "## 3. Teams",
    "Players must pick a team before the first round.",
    "### 3.1 Team Size",
    "Each team must have exactly 4 players.",
    "## 4. Roadmap",
    "### 4.2 Autumn Milestone",
    "The autumn milestone must ship by week 37.",
    "## 5. Star Rating",
    "A level awards 3 stars when the player finishes with at least 5 moves left.",
    "## 6. Store KPIs",
    "### 6.2 Autumn Quarter",
    "Week-6 returners must be at least 13% of installs.",
    "## 7. Risk Cards",
    "Drawing a risk card must cost 2 coins.",
    "## 8. Studio",
    "### 8.1 Team",
    "The studio must hire 3 more animators by June.",
    "### 8.2 Budget",
    "The budget must stay under 38,000 EUR.",
    "## 9. Currency Conversion",
    "Ten gems must convert to exactly 100 coins.",
    "## 11. Performance Budget",
    "Frame time must stay under 16 ms.",
    "## 12. Weather",
    "### 12.1 Water Budget",
    "Each tree must receive 4–9 litres of water per turn.",
    "## 13. Project Scope",
    "The storefront page must be approved by week 12.",
    "## 14. Release Plan",
    "The studio must submit the build 10 days before launch.",
    "## 15. Risks and Countermeasures",
    "The outsourcing contract must be signed within 3 weeks.",
    "## 16. Spell Scope",
    "A fireball must scorch every tile within 3 metres of the player.",
    "## 17. Flood Countermeasures",
    "The player must stack 4 sandbags before the tide rises.",
];
const DIVING: &[&str] = &[
    "# Tide Lantern — Game Design Document",
    "## 2. Screens",
    "### 2.1 Map",
    "The map must mark every vent the diver has surfaced from.",
    "### 2.2 Inventory",
    "### 2.3 Logbook",
    "## 3. Reef Map Screen",
    "## 4. Gear Inventory Screen",
    "## 5. Map Menu",
    "## 6. Level List Screen",
    "## 7. Screen Map",
    "## 8. Screen Flow",
    "## 9. Popup Inventory",
    "## 10. Übersicht der Bildschirme",
    "## 11. Liste des écrans",
    "## 12. Mapa de pantallas",
];
const TIMING: &[&str] = &[
    "# Tide Lantern — Game Design Document",
    "## 2. Dive Timing",
    "Average stage time",
    "3–8 min",
    "Expected level length",
    "90 s; 400 s per player in a relay",
];
const DE: &[&str] = &[
    "# Sternengarten — Spieldesign",
    "## 1. Einleitung",
    "Dieses Dokument beschreibt das Spiel und die Welt.",
    "## 2. Obstgartenregeln",
    "OR-1: Der Spieler tippt auf einen Ast, um ihn für den Schnitt zu markieren.",
    "OR-2: Eine Veredelung muss in 38 Sekunden anwachsen.",
    "Ein Schnittauftrag umfasst höchstens 23 Äste.",
    "Ein Spieler darf nie zwei Samen gleichzeitig tragen.",
    "## 3. Übersicht der Bildschirme",
    "### 3.1 Hauptmenü",
    "### 3.2 Ergebnisbildschirm",
    "Der Ergebnisbildschirm muss die Ernte anzeigen.",
];
const ES: &[&str] = &[
    "# Jardín Estelar — Documento de diseño",
    "## 1. Introducción",
    "Este documento describe el juego y el mundo.",
    "## 2. Reglas del huerto",
    "OR-1: El jugador toca una rama para marcarla para la poda.",
    "OR-2: Un injerto debe prender en 38 segundos.",
    "Una orden de poda cubre como máximo 23 ramas.",
    "El jugador nunca puede llevar dos semillas a la vez.",
    "## 3. Pantallas",
    "### 3.1 Menú principal",
    "### 3.2 Pantalla de resultados",
    "La pantalla de resultados debe mostrar la cosecha.",
];
const FR: &[&str] = &[
    "# Jardin Stellaire — Document de conception",
    "## 1. Présentation",
    "Ce document décrit le jeu et le monde.",
    "## 2. Règles du verger",
    "OR-1 : Le joueur touche une branche pour la marquer pour la taille.",
    "OR-2 : Une greffe doit prendre en 38 secondes.",
    "Un ordre de taille couvre au plus 23 branches.",
    "Le joueur ne peut jamais porter deux graines à la fois.",
    "## 3. Écrans",
    "### 3.1 Menu principal",
    "### 3.2 Écran des résultats",
    "L'écran des résultats doit afficher la récolte.",
];

fn sha() -> String {
    "a".repeat(64)
}

fn gdd() -> ExtractOptions {
    ExtractOptions {
        gdd_sha256: sha(),
        gdd_revision: 1.0,
        ..ExtractOptions::default()
    }
}

fn js(text: &str) -> JsString {
    JsString::from(text)
}

fn extract(text: &str, options: &ExtractOptions) -> ExtractedRequirements {
    extract_requirement_rows(&js(text), options).unwrap()
}

fn read(text: &str) -> Vec<RequirementRow> {
    extract(text, &gdd()).rows
}

fn joined(lines: &[&str]) -> String {
    lines.join("\n")
}

fn t(row: &RequirementRow) -> String {
    row.text.to_string_lossy()
}

fn label(row: &RequirementRow) -> Option<String> {
    row.label.as_ref().map(JsString::to_string_lossy)
}

fn section(row: &RequirementRow) -> String {
    row.section.to_string_lossy()
}

fn number(row: &RequirementRow) -> Option<String> {
    row.section_number.as_ref().map(JsString::to_string_lossy)
}

fn by_label<'a>(rows: &'a [RequirementRow], wanted: &str) -> &'a RequirementRow {
    rows.iter()
        .find(|r| label(r).as_deref() == Some(wanted))
        .unwrap_or_else(|| panic!("no row labelled {wanted}"))
}

fn by_text<'a>(rows: &'a [RequirementRow], prefix: &str) -> &'a RequirementRow {
    rows.iter()
        .find(|r| t(r).starts_with(prefix))
        .unwrap_or_else(|| panic!("no row starting {prefix:?}"))
}

fn has_text(rows: &[RequirementRow], text: &str) -> bool {
    rows.iter().any(|r| t(r) == text)
}

/// `source.slice(span.start, span.end)`.
fn spanned(source: &str, row: &RequirementRow) -> String {
    let units: Vec<u16> = source.encode_utf16().collect();
    String::from_utf16_lossy(&units[row.span.start as usize..row.span.end as usize])
}

fn exact(value: f64, tolerance: f64, unit: Option<&str>) -> Option<RequirementBounds> {
    Some(RequirementBounds::Exact {
        value,
        tolerance,
        unit: unit.map(js),
    })
}

fn range(lo: Option<f64>, hi: Option<f64>, unit: Option<&str>) -> Option<RequirementBounds> {
    Some(RequirementBounds::Range {
        lo,
        hi,
        lo_exclusive: None,
        hi_exclusive: None,
        unit: unit.map(js),
        hi_first: false,
    })
}

// ---- an invented English GDD -----------------------------------------------------------------------

#[test]
fn reads_labelled_rules_from_a_pipe_table_verbatim_with_their_section() {
    let english = joined(ENGLISH);
    let rows = read(&english);
    let fr1 = by_label(&rows, "FR-1");
    assert_eq!(
        t(fr1),
        "FR-1 | The player must press a branch to mark it for pruning."
    );
    assert_eq!(section(fr1), "Orchard Rules");
    assert_eq!(number(fr1).as_deref(), Some("2"));
    assert_eq!(fr1.kind, RequirementKind::Input);
    assert_eq!(fr1.source, RequirementSource::Extracted);
    assert_eq!(fr1.status, RequirementStatus::Open);
    assert!(spanned(&english, fr1).contains("FR-1"));
    assert_eq!(fr1.line, 9.0);

    let fr2 = by_label(&rows, "FR-2");
    assert_eq!(fr2.kind, RequirementKind::Rule);
    assert_eq!(fr2.bounds, exact(38.0, 0.5, Some("s")));
    let grafts = rows.iter().filter(|r| t(r).contains("take in 38 seconds"));
    assert_eq!(grafts.count(), 1);

    assert_eq!(by_label(&rows, "FR-4").kind, RequirementKind::Rule);
}

#[test]
fn reads_normative_sentences_quantities_and_label_value_constants() {
    let rows = read(&joined(ENGLISH));
    let order = by_text(&rows, "A pruning order covers at most 23 branches.");
    assert_eq!(order.kind, RequirementKind::Range);
    assert_eq!(order.bounds, range(None, Some(23.0), None));

    let graft = by_text(&rows, "Graft time");
    assert_eq!(graft.kind, RequirementKind::Constant);
    assert_eq!(section(graft), "Frost Table");
    assert_eq!(number(graft).as_deref(), Some("2.1"));
    assert_eq!(
        graft.section_path,
        Some(vec![js("Orchard Rules"), js("Frost Table")])
    );
    assert_eq!(graft.bounds, exact(38.0, 0.5, Some("s")));
    assert_eq!(
        by_text(&rows, "Frost checks").bounds,
        exact(3.0, 0.5, Some("/day"))
    );

    assert!(!rows.iter().any(|r| t(r).starts_with("Key")));
}

#[test]
fn turns_a_session_length_range_into_one_claim_row_and_a_frame_rate_figure_into_a_claim() {
    let rows = read(&joined(ENGLISH));
    let round: Vec<_> = rows
        .iter()
        .filter(|r| t(r).starts_with("Each round lasts"))
        .collect();
    assert_eq!(round.len(), 1);
    assert_eq!(round[0].kind, RequirementKind::Claim);
    // Read maximum first, so the object holds `hi` before `lo`.
    let mut both = range(Some(74.0), Some(95.0), Some("s"));
    if let Some(RequirementBounds::Range { hi_first, .. }) = &mut both {
        *hi_first = true;
    }
    assert_eq!(round[0].bounds, both);

    let fps = by_text(&rows, "The game must hold 53 fps");
    assert_eq!(fps.kind, RequirementKind::Claim);
    assert_eq!(fps.bounds, range(Some(53.0), None, Some("fps")));
}

#[test]
fn reads_screens_from_their_headings_and_keeps_a_rule_under_a_screen_heading_as_its_own_row() {
    let rows = read(&joined(ENGLISH));
    assert_eq!(by_text(&rows, "Main Menu").kind, RequirementKind::Screen);
    assert_eq!(
        by_text(&rows, "Results Screen").kind,
        RequirementKind::Screen
    );
    assert_eq!(
        by_text(&rows, "The results screen must show the harvest weight.").kind,
        RequirementKind::Rule
    );
    assert!(!has_text(&rows, "Screens"));
}

#[test]
fn classifies_aspiration_and_judgement() {
    let rows = read(&joined(ENGLISH));
    let kpi = by_text(&rows, "Week-2 returners must be at least 31% of installs.");
    assert_eq!(kpi.kind, RequirementKind::Aspiration);
    assert_eq!(kpi.status, RequirementStatus::Excluded);
    let reason = kpi.excluded_because.as_ref().unwrap().to_string_lossy();
    assert!(reason.contains("aspiration"));

    let look = by_text(&rows, "The look must feel calm and warm.");
    assert_eq!(look.kind, RequirementKind::Judgement);
    assert_eq!(look.status, RequirementStatus::Open);
}

#[test]
fn drops_document_apparatus_nothing_is_read_from_the_introduction() {
    let rows = read(&joined(ENGLISH));
    assert!(
        !rows
            .iter()
            .any(|r| t(r).contains("Every reader must read it whole"))
    );
}

#[test]
fn reports_a_numbering_gap_and_never_invents_the_missing_rows() {
    let found = extract(&joined(ENGLISH), &gdd());
    assert_eq!(found.numbering_gaps.len(), 1);
    assert_eq!(found.numbering_gaps[0].series, js("FR-"));
    assert_eq!(
        found.numbering_gaps[0].missing,
        vec![js("FR-3"), js("FR-5")]
    );
    assert!(
        !found
            .rows
            .iter()
            .any(|r| matches!(label(r).as_deref(), Some("FR-3" | "FR-5")))
    );
    assert_eq!(found.overflow.count, 0.0);
    assert!(found.overflow.sections.is_empty());
}

#[test]
fn gives_every_row_an_identity_that_rides_in_its_encoded_string() {
    let rows = read(&joined(ENGLISH));
    let rid = sb_js::Regex::new(r"^req-\d{3}-[0-9a-f]{12}$", "").unwrap();
    let mut rid = rid;
    for row in &rows {
        assert!(rid.test(&row.rid).unwrap(), "{}", row.rid);
        let decoded = decode_requirement(row.encoded.clone()).unwrap();
        assert_eq!(decoded.text, row.text);
        let identity = decoded.identity.unwrap();
        assert_eq!(identity.id, row.rid);
        assert_eq!(identity.gdd_sha256, Some(sha()));
        assert_eq!(identity.gdd_revision, Some(1.0));
        assert_eq!(row.gdd_sha256, sha());
        assert_eq!(row.gdd_revision, 1.0);
        assert!(row.ownership.is_empty());
        assert!(row.checks.is_empty());
    }
    let ids: HashSet<_> = rows.iter().map(|r| &r.rid).collect();
    assert_eq!(ids.len(), rows.len());
}

#[test]
fn is_deterministic_the_same_text_gives_the_same_rows() {
    assert_eq!(read(&joined(ENGLISH)), read(&joined(ENGLISH)));
}

#[test]
fn a_cosmetic_rewording_keeps_the_rows_lineage() {
    let rows = read(&joined(ENGLISH));
    let reworded = joined(ENGLISH).replace(
        "A graft must take in 38 seconds.",
        "The graft must take in 38 seconds.",
    );
    let next = extract(
        &reworded,
        &ExtractOptions {
            gdd_sha256: "b".repeat(64),
            gdd_revision: 2.0,
            previous: rows.clone(),
            ..ExtractOptions::default()
        },
    )
    .rows;
    let before = by_label(&rows, "FR-2");
    let after = by_label(&next, "FR-2");
    assert_ne!(after.rid, before.rid);
    let identity = decode_requirement(after.encoded.clone())
        .unwrap()
        .identity
        .unwrap();
    assert_eq!(identity.lineage, before.rid);
    assert_eq!(identity.supersedes, Some(vec![before.rid.clone()]));
    assert_eq!(by_label(&next, "FR-1").rid, by_label(&rows, "FR-1").rid);
}

// ---- an invented Turkish GDD -----------------------------------------------------------------------

#[test]
fn reads_inline_labels_the_obligation_suffix_asla_and_en_fazla() {
    let rows = read(&joined(TURKISH));
    let k1 = by_label(&rows, "K-1");
    assert_eq!(k1.kind, RequirementKind::Input);
    assert_eq!(section(k1), "Bahçe Kuralları");
    assert_eq!(by_label(&rows, "K-2").bounds, exact(38.0, 0.5, Some("s")));
    assert_eq!(by_label(&rows, "K-3").bounds, range(None, Some(23.0), None));
    assert_eq!(
        by_text(&rows, "Oyuncu asla aynı anda iki fidan taşıyamaz").kind,
        RequirementKind::Rule
    );
    let round = by_text(&rows, "Her tur 74–95 saniye sürmelidir.");
    assert_eq!(round.kind, RequirementKind::Range);
    assert_eq!(round.bounds, range(Some(74.0), Some(95.0), Some("s")));
}

#[test]
fn reads_a_numbered_heading_that_opens_with_a_non_ascii_capital() {
    let rows = read(&joined(TURKISH));
    let sprout = by_text(&rows, "Bir tomurcuk 2 saniyede açmalıdır.");
    assert_eq!(section(sprout), "Çiçeklenme Takvimi");
    assert_eq!(number(sprout).as_deref(), Some("3.2"));
    assert_eq!(sprout.bounds, exact(2.0, 0.5, Some("s")));
}

#[test]
fn reads_turkish_screens_and_keeps_the_plural_group_heading_out() {
    let rows = read(&joined(TURKISH));
    assert_eq!(by_text(&rows, "Ana Menü").kind, RequirementKind::Screen);
    assert_eq!(by_text(&rows, "Sonuç Ekranı").kind, RequirementKind::Screen);
    assert!(!has_text(&rows, "Ekranlar"));
    assert_eq!(
        by_text(&rows, "Sonuç ekranı toplam hasadı göstermelidir.").kind,
        RequirementKind::Rule
    );
}

#[test]
fn classifies_a_kpi_row_as_aspiration() {
    let rows = read(&joined(TURKISH));
    let kpi = by_text(&rows, "İkinci hafta geri dönüş en az %31 olmalıdır.");
    assert_eq!(kpi.kind, RequirementKind::Aspiration);
    assert_eq!(kpi.status, RequirementStatus::Excluded);
    assert_eq!(kpi.bounds, range(Some(31.0), None, Some("%")));
}

#[test]
fn does_not_read_a_descriptive_sentence_as_a_rule() {
    let rows = read(&joined(TURKISH));
    assert!(!rows.iter().any(|r| t(r).starts_with("Bu belge")));
}

// ---- German, Spanish and French --------------------------------------------------------------------

#[test]
fn labels_obligation_words_bounds_parsed_by_code_screens_per_language() {
    let docs = [
        (
            DE,
            "Obstgartenregeln",
            "Ein Schnittauftrag umfasst höchstens 23 Äste.",
            "Ein Spieler darf nie zwei Samen",
            ["Hauptmenü", "Ergebnisbildschirm"],
            "Dieses Dokument",
        ),
        (
            ES,
            "Reglas del huerto",
            "Una orden de poda cubre como máximo 23 ramas.",
            "El jugador nunca puede llevar",
            ["Menú principal", "Pantalla de resultados"],
            "Este documento",
        ),
        (
            FR,
            "Règles du verger",
            "Un ordre de taille couvre au plus 23 branches.",
            "Le joueur ne peut jamais porter",
            ["Menu principal", "Écran des résultats"],
            "Ce document",
        ),
    ];
    for (lines, heading, capped, never, screens, descriptive) in docs {
        let rows = read(&joined(lines));
        let or1 = by_label(&rows, "OR-1");
        assert_eq!(or1.kind, RequirementKind::Input, "{heading}");
        assert_eq!(section(or1), heading);
        assert_eq!(by_label(&rows, "OR-2").bounds, exact(38.0, 0.5, Some("s")));
        assert_eq!(by_text(&rows, capped).bounds, range(None, Some(23.0), None));
        assert_eq!(by_text(&rows, never).kind, RequirementKind::Rule);
        for screen in screens {
            assert_eq!(by_text(&rows, screen).kind, RequirementKind::Screen);
        }
        assert!(!rows.iter().any(|r| t(r).starts_with(descriptive)));
    }
}

// ---- a flattened table -----------------------------------------------------------------------------

#[test]
fn reads_every_labelled_row_of_a_run_with_the_cells_after_its_label() {
    let flattened = joined(FLATTENED);
    let rows = read(&flattened);
    let labels: Vec<String> = rows.iter().filter_map(label).collect();
    assert_eq!(
        labels,
        [
            "T4", "T9", "GR-1", "GR-2", "GR-3", "GR-4", "GR-5", "C1", "C2", "C3"
        ]
    );

    let g1 = by_label(&rows, "GR-1");
    assert_eq!(
        t(g1),
        "GR-1 A scion must come from a tree of the same family as its rootstock."
    );
    assert_eq!(
        spanned(&flattened, g1),
        "GR-1\nA scion must come from a tree of the same family as its rootstock."
    );
    assert_eq!(section(g1), "Grafting rules");
    assert_eq!(number(g1).as_deref(), Some("5.6"));
    assert_eq!(g1.status, RequirementStatus::Open);

    let c1 = by_label(&rows, "C1");
    assert_eq!(
        t(c1),
        "C1 Windfall apples gathered after a gale. Cider shed"
    );
    assert_eq!(section(c1), "Crate Labels");
    assert_eq!(number(c1).as_deref(), Some("7.5"));

    assert_eq!(
        by_label(&rows, "GR-2").bounds,
        range(None, Some(0.7), Some("s"))
    );
    let finishing = rows
        .iter()
        .filter(|r| t(r).contains("must finish within 0.7 s"));
    assert_eq!(finishing.count(), 1);

    let header = [
        "Tool",
        "Code",
        "Use",
        "Crate",
        "Holds",
        "Kept in",
        "Observation",
        "Plot",
    ];
    assert!(!rows.iter().any(|r| {
        let text = t(r);
        header.iter().any(|h| text.starts_with(h))
            || (text.starts_with("Rule")
                && !text
                    .chars()
                    .nth(4)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_'))
    }));
}

#[test]
fn finds_the_labels_column_from_a_header_wider_than_the_row() {
    let rows = read(&joined(FLATTENED));
    assert_eq!(
        t(by_label(&rows, "T4")),
        "Pruning saw T4 Cuts limbs thicker than a thumb."
    );
    assert_eq!(
        t(by_label(&rows, "T9")),
        "Grafting knife T9 Opens the bark for a scion."
    );
}

#[test]
fn a_lone_label_in_another_table_refers_to_a_rule_it_defines_none() {
    let rows = read(&joined(FLATTENED));
    let gr3 = rows.iter().filter(|r| label(r).as_deref() == Some("GR-3"));
    assert_eq!(gr3.count(), 1);
    assert!(!rows.iter().any(|r| section(r) == "Field Notes"));
}

#[test]
fn reports_the_span_the_document_states_and_the_table_stops_short_of() {
    let found = extract(&joined(FLATTENED), &gdd());
    assert_eq!(found.numbering_gaps.len(), 1);
    let gap = &found.numbering_gaps[0];
    assert_eq!(gap.series, js("C"));
    assert_eq!(gap.missing, vec![js("C4"), js("C5"), js("C6")]);
    assert!(gap.detail.to_string_lossy().contains("C1 to C6"));
    assert!(!found.rows.iter().any(|r| label(r).as_deref() == Some("C4")));
}

// ---- a business word a game uses too ---------------------------------------------------------------

#[test]
fn keeps_a_game_rule_a_row_under_a_heading_that_shares_a_word_with_a_business_section() {
    let rows = read(&joined(MIXED));
    for rule in [
        "Players must pick a team before the first round.",
        "Each team must have exactly 4 players.",
        "A level awards 3 stars when the player finishes with at least 5 moves left.",
        "Drawing a risk card must cost 2 coins.",
        "Ten gems must convert to exactly 100 coins.",
        "Frame time must stay under 16 ms.",
        "Each tree must receive 4–9 litres of water per turn.",
        "A fireball must scorch every tile within 3 metres of the player.",
        "The player must stack 4 sandbags before the tide rises.",
    ] {
        let row = by_text(&rows, rule);
        assert_ne!(row.kind, RequirementKind::Aspiration, "{rule}");
        assert_eq!(row.status, RequirementStatus::Open, "{rule}");
    }
}

#[test]
fn still_excludes_the_business_sections_themselves() {
    let rows = read(&joined(MIXED));
    for goal in [
        "The store submission must finish within 6 days.",
        "The autumn milestone must ship by week 37.",
        "Week-6 returners must be at least 13% of installs.",
        "The studio must hire 3 more animators by June.",
        "The budget must stay under 38,000 EUR.",
        "The storefront page must be approved by week 12.",
        "The studio must submit the build 10 days before launch.",
        "The outsourcing contract must be signed within 3 weeks.",
    ] {
        let row = by_text(&rows, goal);
        assert_eq!(row.kind, RequirementKind::Aspiration, "{goal}");
        assert_eq!(row.status, RequirementStatus::Excluded, "{goal}");
    }
}

// ---- a screen, or a heading about the screens ------------------------------------------------------

fn screens() -> Vec<String> {
    read(&joined(DIVING))
        .iter()
        .filter(|r| r.kind == RequirementKind::Screen)
        .map(t)
        .collect()
}

#[test]
fn reads_a_screen_the_game_names_after_a_map_or_an_inventory() {
    assert_eq!(
        screens(),
        [
            "Map",
            "Inventory",
            "Logbook",
            "Reef Map Screen",
            "Gear Inventory Screen",
            "Map Menu",
            "Level List Screen",
        ]
    );
}

#[test]
fn leaves_a_heading_whose_head_is_the_container() {
    let screens = screens();
    for container in [
        "Screen Map",
        "Screen Flow",
        "Popup Inventory",
        "Übersicht der Bildschirme",
        "Liste des écrans",
        "Mapa de pantallas",
        "Screens",
    ] {
        assert!(!screens.iter().any(|s| s == container), "{container}");
    }
}

#[test]
fn keeps_the_rule_under_a_screen_heading_as_its_own_row() {
    let rows = read(&joined(DIVING));
    assert_eq!(
        by_text(&rows, "The map must mark every vent").kind,
        RequirementKind::Rule
    );
}

// ---- qualified duration labels and caps ------------------------------------------------------------

#[test]
fn reads_the_qualified_label_as_a_claim_and_drops_the_clause_that_states_a_rate() {
    let rows = read(&joined(TIMING));
    let stage = by_text(&rows, "Average stage time");
    assert_eq!(stage.kind, RequirementKind::Claim);
    assert_eq!(stage.bounds, range(Some(3.0), Some(8.0), Some("min")));
    let level = by_text(&rows, "Expected level length");
    assert_eq!(level.kind, RequirementKind::Claim);
    assert_eq!(level.bounds, range(Some(90.0), Some(90.0), Some("s")));
}

#[test]
fn counts_the_rows_past_the_per_section_cap_and_names_their_section() {
    let mut many = vec!["## 2. Rules".to_owned()];
    many.extend((0..12).map(|i| format!("Rule {}: the gate must open within {} s.", i + 1, i + 2)));
    let many = many.join("\n");
    let result = extract(
        &many,
        &ExtractOptions {
            per_section: Some(5.0),
            ..gdd()
        },
    );
    assert_eq!(result.rows.len(), 5);
    assert_eq!(result.overflow.count, 7.0);
    assert_eq!(result.overflow.sections, vec![js("Rules")]);

    let capped = extract(
        &many,
        &ExtractOptions {
            max_rows: Some(3.0),
            ..gdd()
        },
    );
    assert_eq!(capped.rows.len(), 3);
    assert_eq!(capped.overflow.count, 9.0);
}

#[test]
fn gives_the_caps_last_places_to_aspiration_and_judgement_rows() {
    let doc = [
        "## 2. Store KPIs",
        "Week-2 returners must be at least 31% of installs.",
        "Week-6 returners must be at least 13% of installs.",
        "## 3. Visual Mood",
        "The look must feel calm and warm.",
        "## 4. Rules",
        "The gate must open within 2 s.",
        "The bridge must hold at most 3 carts.",
    ]
    .join("\n");
    let capped = extract(
        &doc,
        &ExtractOptions {
            max_rows: Some(2.0),
            ..gdd()
        },
    );
    assert_eq!(
        capped.rows.iter().map(t).collect::<Vec<_>>(),
        [
            "The gate must open within 2 s.",
            "The bridge must hold at most 3 carts."
        ]
    );
    assert_eq!(capped.overflow.count, 3.0);
    assert_eq!(
        capped.overflow.sections,
        vec![js("Store KPIs"), js("Visual Mood")]
    );
}

// ---- the approved text -----------------------------------------------------------------------------

#[test]
fn reads_campaign_gdd_text_even_when_the_document_on_disk_says_something_else() {
    // The argument holds no path, so there is no disk copy for the call to reach.
    let english = js(&joined(ENGLISH));
    let campaign = ApprovedDocument {
        gdd_text: Some(&english),
        ..ApprovedDocument::default()
    };
    let ledger = requirement_ledger_from(campaign, 1000.0, ExtractOptions::default())
        .unwrap()
        .unwrap();
    assert!(!ledger.rows.iter().any(|r| t(r).contains("disk-only")));
    assert!(
        ledger
            .rows
            .iter()
            .any(|r| label(r).as_deref() == Some("FR-1"))
    );
    let digest = <sha2::Sha256 as sha2::Digest>::digest(joined(ENGLISH).as_bytes());
    let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(ledger.gdd_sha256, digest);
    assert_eq!(ledger.gdd_revision, 1.0);
    assert_eq!(ledger.version, 1.0);
    assert_eq!(ledger.extracted_at_ms, 1000.0);
    assert_eq!(ledger.llm_added, 0.0);
}

#[test]
fn uses_the_stored_hash_and_revision_and_has_no_ledger_without_text() {
    let english = js(&joined(ENGLISH));
    let sha = sha();
    let campaign = ApprovedDocument {
        gdd_text: Some(&english),
        gdd_sha256: Some(&sha),
        gdd_revision: Some(3.0),
    };
    let ledger = requirement_ledger_from(campaign, 1.0, ExtractOptions::default())
        .unwrap()
        .unwrap();
    assert_eq!(ledger.gdd_sha256, sha);
    assert_eq!(ledger.gdd_revision, 3.0);
    assert!(ledger.rows.iter().all(|r| r.gdd_revision == 3.0));
    let none = requirement_ledger_from(ApprovedDocument::default(), 1.0, ExtractOptions::default());
    assert_eq!(none.unwrap(), None);
}

// ---- the add-only pass -----------------------------------------------------------------------------

type Asks = Rc<RefCell<Vec<(String, JsString)>>>;

/// A model that always answers `reply`; `None` is a failed call. The asks are kept.
fn model(reply: Option<String>) -> (CompleteText, Asks) {
    let asks = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&asks);
    let ask: CompleteText = Rc::new(move |system, user| {
        seen.borrow_mut().push((system.to_owned(), user));
        let reply = reply.clone();
        Box::pin(async move {
            match reply {
                Some(reply) => Ok(JsString::from(reply.as_str())),
                None => Err(AppError::new("provider down")),
            }
        })
    });
    (ask, asks)
}

fn add_only(text: &str, ask: &CompleteText, rows: &[RequirementRow]) -> AddOnlyResult {
    let (text, ask, rows) = (js(text), Rc::clone(ask), rows.to_vec());
    let options = AddOnlyOptions {
        gdd_sha256: sha(),
        gdd_revision: 1.0,
        ..AddOnlyOptions::default()
    };
    sb_rt::run(async move {
        Rc::new(sb_rt::start(propose_rows_add_only(text, ask, rows, options)).await)
    })
    .unwrap()
    .as_ref()
    .clone()
    .unwrap()
}

fn reasons(result: &AddOnlyResult) -> Vec<String> {
    result
        .rejected
        .iter()
        .map(|r| r.reason.to_string_lossy())
        .collect()
}

#[test]
fn accepts_a_verbatim_quote_and_rejects_a_paraphrase() {
    let english = joined(ENGLISH);
    let base = read(&english);
    let reply = r#"{"rows":[{"requirement":"Branches are always pruned in pairs","quote":"Branches are always pruned in pairs along the orchard wall."},{"requirement":"The main menu shows a Play button","quote":"The   main menu shows a Play button."}]}"#;
    let (ask, asks) = model(Some(reply.to_owned()));
    let result = add_only(&english, &ask, &base);

    assert!(!asks.borrow().is_empty());
    assert_eq!(result.added.len(), 1);
    let added = &result.added[0];
    assert_eq!(t(added), "The main menu shows a Play button.");
    assert_eq!(added.source, RequirementSource::LlmAdded);
    assert_eq!(section(added), "Main Menu");
    assert_eq!(
        spanned(&english, added),
        "The main menu shows a Play button."
    );
    assert_eq!(result.rejected.len(), 1);
    assert!(reasons(&result)[0].contains("verbatim"));
    assert_eq!(&result.rows[..base.len()], &base[..]);
    assert_eq!(result.rows.len(), base.len() + 1);
    let ids: HashSet<_> = result.rows.iter().map(|r| &r.rid).collect();
    assert_eq!(ids.len(), result.rows.len());
}

#[test]
fn rejects_a_short_quote_a_duplicate_and_a_requirement_that_is_not_about_its_quote() {
    let english = joined(ENGLISH);
    let base = read(&english);
    let reply = r#"{"rows":[{"requirement":"Main menu","quote":"Main Menu"},{"requirement":"A pruning order covers at most 23 branches","quote":"A pruning order covers at most 23 branches."},{"requirement":"The boss has three phases and a rage timer","quote":"The main menu shows a Play button."}]}"#;
    let (ask, _) = model(Some(reply.to_owned()));
    let result = add_only(&english, &ask, &base);
    assert!(result.added.is_empty());
    let reasons = reasons(&result);
    assert_eq!(reasons.len(), 3);
    assert!(reasons[0].contains("short"));
    assert!(reasons[1].contains("duplicate"));
    assert!(reasons[2].contains("about"));
}

#[test]
fn takes_at_most_ten_rows_from_one_chunk_and_a_failed_call_removes_nothing() {
    let lines: Vec<String> = (0..14)
        .map(|i| format!("Orchard row number {} grows a different apple.", i + 1))
        .collect();
    let doc = format!("## 2. Beds\n{}\n", lines.join("\n"));
    let quoted: Vec<String> = lines
        .iter()
        .map(|quote| format!("{{\"quote\":\"{quote}\"}}"))
        .collect();
    let (many, _) = model(Some(format!("{{\"rows\":[{}]}}", quoted.join(","))));
    assert_eq!(add_only(&doc, &many, &[]).added.len(), 10);

    let english = joined(ENGLISH);
    let base = read(&english);
    let (failing, _) = model(None);
    let failed = add_only(&english, &failing, &base);
    assert_eq!(failed.rows, base);
    assert!(failed.failed_calls > 0);
}

// ---- ownership -------------------------------------------------------------------------------------

fn milestone(id: &str, covered: &[&str], prompt: &str) -> OwnerCandidate {
    OwnerCandidate {
        id: id.to_owned(),
        covered_sections: (!covered.is_empty()).then(|| covered.iter().map(|c| js(c)).collect()),
        prompt: Some(js(prompt)),
    }
}

fn assign(
    milestones: &[OwnerCandidate],
    excluded: &[&str],
    final_id: Option<&str>,
) -> OwnershipResult {
    let options = AssignOptions {
        excluded: excluded.iter().map(|e| js(e)).collect(),
        final_id: final_id.map(str::to_owned),
        at_ms: 5.0,
    };
    assign_owners(&read(&joined(ENGLISH)), milestones, &options).unwrap()
}

fn owner(row: &RequirementRow) -> Option<&str> {
    row.owner.as_deref()
}

fn filed<'a>(result: &'a OwnershipResult, id: &str) -> Option<&'a [String]> {
    result
        .by_milestone
        .iter()
        .find(|(milestone, _)| milestone == id)
        .map(|(_, rids)| rids.as_slice())
}

#[test]
fn gives_a_row_to_the_milestone_that_claims_its_heading_or_an_ancestor() {
    let result = assign(
        &[
            milestone("m1", &["Orchard Rules"], ""),
            milestone("m2", &["Screens"], ""),
            milestone("m3", &["Performance"], ""),
        ],
        &[],
        None,
    );
    let owned = |prefix| by_text(&result.rows, prefix);
    assert_eq!(owner(owned("FR-1")), Some("m1"));
    let entry = &owned("FR-1").ownership[0];
    assert_eq!(owned("FR-1").ownership.len(), 1);
    assert_eq!(entry.milestone_id, "m1");
    assert_eq!(entry.reason, OwnershipReason::CoveredSection);
    assert_eq!(entry.detail, Some(js("Orchard Rules")));
    assert_eq!(entry.at_ms, 5.0);
    assert_eq!(owner(owned("Graft time")), Some("m1"));
    assert_eq!(owner(owned("Results Screen")), Some("m2"));
    assert_eq!(owner(owned("Each round lasts")), Some("m3"));
    assert_eq!(
        owned("Each round lasts").ownership[0].reason,
        OwnershipReason::FinalMilestone
    );
    let look = owned("The look must feel");
    assert_eq!(owner(look), None);
    assert!(result.queued.contains(&look.rid));
    assert!(!result.queued.contains(&owned("Week-2 returners").rid));
    assert!(filed(&result, "m1").unwrap().contains(&owned("FR-1").rid));
}

#[test]
fn assign_owners_leaves_its_input_alone() {
    let rows = read(&joined(ENGLISH));
    let options = AssignOptions {
        at_ms: 5.0,
        ..AssignOptions::default()
    };
    assign_owners(&rows, &[milestone("m1", &["Orchard Rules"], "")], &options).unwrap();
    assert!(rows.iter().all(|r| r.owner.is_none()));
}

#[test]
fn falls_back_to_the_section_references_of_a_milestone_planned_without_covered_sections() {
    let result = assign(
        &[
            milestone("m1", &[], "Build the orchard rules of §2 and nothing else."),
            milestone("m2", &[], "Tune the frost table in §2.1."),
            milestone("m3", &[], "Ship it (§3)."),
        ],
        &[],
        None,
    );
    let owned = |prefix| by_text(&result.rows, prefix);
    assert_eq!(owner(owned("FR-2")), Some("m1"));
    assert_eq!(
        owned("FR-2").ownership[0].reason,
        OwnershipReason::SectionReference
    );
    assert_eq!(owned("FR-2").ownership[0].detail, Some(js("§2")));
    assert_eq!(owner(owned("Graft time")), Some("m2"));
    assert_eq!(
        owned("Graft time").ownership[0].reason,
        OwnershipReason::SectionReference
    );
    assert_eq!(owned("Graft time").ownership[0].detail, Some(js("§2.1")));
    assert_eq!(owner(owned("Main Menu")), None);
}

#[test]
fn reads_a_section_range_as_every_section_between_its_ends() {
    let result = assign(
        &[
            milestone("m1", &[], "Orchard rules: §1–§2."),
            milestone("m2", &[], "Screens and mood (§5.1–§5.2, §6 – 2 passes)."),
            milestone("m3", &[], "Polish the results screen (§5.2)."),
        ],
        &[],
        None,
    );
    let owned = |prefix| by_text(&result.rows, prefix);
    assert_eq!(owner(owned("Graft time")), Some("m1"));
    assert_eq!(
        owned("Graft time").ownership[0].reason,
        OwnershipReason::SectionReference
    );
    assert_eq!(owned("Graft time").ownership[0].detail, Some(js("§1–§2")));
    assert_eq!(owner(owned("Main Menu")), Some("m2"));
    assert_eq!(owner(owned("Results Screen")), Some("m3"));
    assert_eq!(
        owned("Results Screen").ownership[0].detail,
        Some(js("§5.2"))
    );
    assert_eq!(owner(owned("The look must feel")), Some("m2"));
}

#[test]
fn gives_claims_to_the_last_planned_milestone() {
    let ladder = [
        milestone("m1", &[], "Orchard rules: §1–§2."),
        milestone("m2", &[], "Performance (§3) and the rest (§4–§6)."),
        milestone(
            "mcov1",
            &[],
            "Close the gaps: the frost table of §2.1 and the mood of §6.",
        ),
        milestone("mfinal-4", &[], "Prove §3 at delivery."),
    ];
    let result = assign(&ladder, &[], None);
    let owned = |prefix| by_text(&result.rows, prefix);
    assert_eq!(owner(owned("Each round lasts")), Some("m2"));
    assert_eq!(
        owned("Each round lasts").ownership[0].reason,
        OwnershipReason::FinalMilestone
    );
    assert_eq!(owner(owned("The game must hold 53 fps")), Some("m2"));
    assert_eq!(owner(owned("Graft time")), Some("m1"));
    assert_eq!(owner(owned("The look must feel")), Some("m2"));
    assert_eq!(filed(&result, "mcov1"), None);
    assert_eq!(filed(&result, "mfinal-4"), None);

    let named = assign(&ladder, &[], Some("mfinal-4"));
    assert_eq!(
        owner(by_text(&named.rows, "Each round lasts")),
        Some("mfinal-4")
    );
}

#[test]
fn keeps_a_claim_under_an_excluded_heading_owned() {
    let result = assign(
        &[milestone("m1", &["Orchard Rules"], "")],
        &["Performance: tuned after launch"],
        None,
    );
    let fps = by_text(&result.rows, "The game must hold 53 fps");
    assert_eq!(fps.status, RequirementStatus::Open);
    assert_eq!(owner(fps), Some("m1"));
    assert_eq!(fps.ownership[0].reason, OwnershipReason::FinalMilestone);
    assert!(!result.excluded.contains(&fps.rid));
}

#[test]
fn marks_rows_under_a_heading_the_planner_excluded_as_excluded() {
    let result = assign(
        &[milestone("m1", &["Orchard Rules"], "")],
        &["Visual Mood: the GDD defers the look to phase two"],
        None,
    );
    let look = by_text(&result.rows, "The look must feel");
    assert_eq!(look.status, RequirementStatus::Excluded);
    let reason = look.excluded_because.as_ref().unwrap().to_string_lossy();
    assert!(reason.contains("Visual Mood: the GDD defers the look to phase two"));
    assert!(!result.queued.contains(&look.rid));
    assert!(result.excluded.contains(&look.rid));
}

#[test]
fn an_exclusion_that_only_mentions_a_heading_excludes_nothing_under_it() {
    let result = assign(
        &[milestone("m1", &["Orchard Rules"], "")],
        &["Seasonal events beyond the orchard rules: the GDD defers them past launch"],
        None,
    );
    let fr1 = by_label(&result.rows, "FR-1");
    assert_eq!(fr1.status, RequirementStatus::Open);
    assert_eq!(owner(fr1), Some("m1"));
    assert!(!result.excluded.contains(&fr1.rid));
}

// The queue's own strings belong to the coverage queue [W6-05]; what the case asks of ownership stays.
#[test]
fn rows_to_gaps_hands_back_the_encoded_strings_of_rows_still_to_do() {
    let result = assign(&[], &[], None);
    let queued = result
        .rows
        .iter()
        .filter(|r| result.queued.contains(&r.rid));
    assert!(queued.count() > 0);
    for row in &result.rows {
        if !matches!(
            row.status,
            RequirementStatus::Excluded | RequirementStatus::Waived
        ) {
            let decoded = decode_requirement(row.encoded.clone()).unwrap();
            assert!(decoded.identity.unwrap().id.starts_with("req-"));
        }
    }
}

// ---- denied comparisons ----------------------------------------------------------------------------

#[test]
fn a_denied_comparison_bounds_the_other_way() {
    let cases = [
        (
            "There must be never more than 5 herons on screen.",
            range(None, Some(5.0), None),
        ),
        (
            "The nest value must never drop below 1.",
            range(Some(1.0), None, None),
        ),
        (
            "The dusk timer must not go over 3 seconds.",
            range(None, Some(3.0), Some("s")),
        ),
        (
            "The dusk timer must not exceed 3 seconds.",
            range(None, Some(3.0), Some("s")),
        ),
        (
            "Yuvada 5'ten fazla yumurta olmamalı.",
            range(None, Some(5.0), None),
        ),
        (
            "Alacakaranlık sayacı 30 saniyeden uzun sürmemeli.",
            range(None, Some(30.0), Some("s")),
        ),
        (
            "Yuvada 5'ten fazla yumurta olmaması gerekir.",
            range(None, Some(5.0), None),
        ),
        (
            "Aynı anda 5'ten fazla balıkçıl gösterilmemeli.",
            range(None, Some(5.0), None),
        ),
        (
            "Sepette 5'ten fazla yumurta tutulamaz.",
            range(None, Some(5.0), None),
        ),
        (
            "Yuvada 5'ten fazla yumurta aynı anda asla bulunmamalı.",
            range(None, Some(5.0), None),
        ),
    ];
    for (sentence, bounds) in cases {
        let rows = read(&format!("# Heron Marsh\n\n## 2. Nest Rules\n{sentence}\n"));
        let found: Vec<_> = rows.iter().map(|r| r.bounds.clone()).collect();
        assert_eq!(found, [bounds], "{sentence}");
    }
}

#[test]
fn asserts_no_bound_when_the_direction_cannot_be_told() {
    let rows = read(
        "# Heron Marsh\n\n## 2. Nest Rules\nA nest must hold not exactly 3 seconds of rain.\n",
    );
    let found: Vec<_> = rows.iter().map(|r| (r.kind, r.bounds.clone())).collect();
    assert_eq!(found, [(RequirementKind::Rule, None)]);
}

//! The original dashboard server's recorded answers with services registered
//! (`fixtures/sb-web/W10-WEB3/record-held-out.ts`), asked of this one, and the calls each
//! request makes of them.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web3_held_out_support;
mod w10_web3_server_support;

use w10_web3_held_out_support::replay::replay;

#[test]
fn the_server_answers_and_calls_its_services_as_the_original_does() {
    replay(sb_replay::fixture_str!("sb-web/W10-WEB3/held-out.json"));
}

/// Values that are not text, and text holding half of a character, as they are handed on
/// (`fixtures/sb-web/W12-WEB1/web3-cases.ts`).
#[test]
fn odd_values_are_handed_on_as_the_original_hands_them() {
    replay(sb_replay::fixture_str!("sb-web/W12-WEB1/web3.json"));
}

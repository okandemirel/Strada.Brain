//! Names quoted out of a list, deep lists, a provider whose own name holds half of a character
//! and a persona's identity, as the original hands them on
//! (`fixtures/sb-web/W12-WEB1/web3-held-out-cases.ts`).

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web3_held_out_support;
mod w10_web3_server_support;

use w10_web3_held_out_support::replay::replay;

#[test]
fn more_odd_values_are_handed_on_as_the_original_hands_them() {
    replay(sb_replay::fixture_str!(
        "sb-web/W12-WEB1/web3-held-out.json"
    ));
}

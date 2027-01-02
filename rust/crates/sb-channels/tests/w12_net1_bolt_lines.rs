//! The console lines of the Slack libraries against what
//! `fixtures/sb-net/W12-NET1/bolt-lines.ts` recorded of the installed ones.

mod w12_net1_bolt;

#[test]
fn the_libraries_print_what_the_originals_print() {
    w12_net1_bolt::play_all(sb_replay::fixture_str!("sb-net/W12-NET1/bolt-lines.json"));
}

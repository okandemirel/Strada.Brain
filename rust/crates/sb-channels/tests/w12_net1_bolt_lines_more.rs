//! More console lines of the Slack libraries, as `fixtures/sb-net/W12-NET1/bolt-lines.ts` recorded
//! them: uploads, payloads without members, answers that are no object, wide warnings.

mod w12_net1_bolt;

#[test]
fn the_libraries_print_what_the_originals_print() {
    w12_net1_bolt::play_all(sb_replay::fixture_str!(
        "sb-net/W12-NET1/bolt-lines-more.json"
    ));
}

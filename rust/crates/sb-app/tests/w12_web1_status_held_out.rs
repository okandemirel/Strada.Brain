//! What `strada status` of the original says of more campaign rows nothing writes: errors that are
//! blobs, titles that throw, odd keys, missing columns
//! (`fixtures/sb-web/W12-WEB1/status-held-out.ts`).
#![allow(clippy::unwrap_used)]

mod w10_set1_world;
mod w12_web1_status_support;

#[test]
fn more_odd_campaign_rows_are_read_as_the_original_reads_them() {
    w12_web1_status_support::replays(sb_replay::fixture_str!(
        "sb-web/W12-WEB1/status-held-out.json"
    ));
}

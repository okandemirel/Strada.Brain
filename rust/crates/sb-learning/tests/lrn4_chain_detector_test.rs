//! `src/learning/chains/chain-detector.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn4_mock;

use std::rc::Rc;

use lrn4_mock::*;
use sb_contracts::learning::chains::chain_types::CandidateChain;
use sb_learning::learning::chains::ChainDetector;

const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// The detector over trajectories of `(tools, success)`, and its storage.
fn detector(trajectories: &[(&[&str], bool)]) -> (ChainDetector, Rc<Storage>) {
    let storage = Rc::new(Storage::default());
    *storage.trajectories.borrow_mut() = trajectories
        .iter()
        .map(|(tools, success)| trajectory(tools, *success))
        .collect();
    (ChainDetector::new(storage.clone(), config(|_| {})), storage)
}

fn detect(trajectories: &[(&[&str], bool)]) -> Vec<CandidateChain> {
    detector(trajectories).0.detect().unwrap()
}

fn find<'a>(found: &'a [CandidateChain], key: &str) -> Option<&'a CandidateChain> {
    found.iter().find(|c| c.key == key)
}

mod chain_detector {
    mod detect {
        use crate::*;

        const RW: &[&str] = &["file_read", "file_write"];
        const AB: &[&str] = &["a", "b"];

        #[test]
        fn should_detect_a_2_tool_sequence_appearing_3_times() {
            let results = detect(&[
                (&["file_read", "file_write", "git_commit"], true),
                (&["file_read", "file_write", "git_push"], true),
                (RW, true),
            ]);

            assert!(!results.is_empty());
            let chain = find(&results, "file_read,file_write").unwrap();
            assert_eq!(chain.occurrences, 3.0);
            assert_eq!(chain.tool_names, ["file_read", "file_write"]);
        }

        #[test]
        fn should_not_detect_a_sequence_with_fewer_than_minoccurrences() {
            let results = detect(&[(RW, true), (RW, true)]);
            assert!(find(&results, "file_read,file_write").is_none());
        }

        #[test]
        fn should_filter_out_chains_with_low_success_rate() {
            let results = detect(&[(RW, true), (RW, false), (RW, false), (RW, false)]);
            assert!(find(&results, "file_read,file_write").is_none());
        }

        #[test]
        fn should_respect_trajectory_age_filtering() {
            let (detector, storage) = detector(&[(RW, true), (RW, true), (RW, true)]);
            let now = sb_rt::date_now();

            detector.detect().unwrap();

            let since = storage.queries.borrow()[0].since.unwrap();
            assert!((since - (now - 30.0 * DAY_MS)).abs() < 1000.0);
        }

        #[test]
        fn should_respect_chain_length_bounds() {
            let long: &[&str] = &["a", "b", "c", "d", "e", "f", "g"];
            let results = detect(&[(long, true), (long, true), (long, true)]);
            assert!(!results.is_empty());
            for chain in results {
                assert!((2..=5).contains(&chain.tool_names.len()));
            }
        }

        #[test]
        fn should_apply_longest_match_wins_subsumption() {
            let abc: &[&str] = &["a", "b", "c"];
            let results = detect(&[(abc, true), (abc, true), (abc, true)]);
            assert!(find(&results, "a,b,c").is_some());
            assert!(find(&results, "a,b").is_none());
            assert!(find(&results, "b,c").is_none());
        }

        #[test]
        fn should_count_per_trajectory_same_sequence_twice_in_one_trajectory_counts_once() {
            let results = detect(&[(&["a", "b", "c", "a", "b"], true), (AB, true), (AB, true)]);
            assert_eq!(find(&results, "a,b").unwrap().occurrences, 3.0);
        }

        #[test]
        fn should_produce_no_candidates_from_empty_or_short_trajectories() {
            let results = detect(&[(&[], true), (&["single"], true), (&[], true)]);
            assert!(results.is_empty());
        }

        #[test]
        fn should_limit_sample_steps_to_3() {
            let results = detect(&[(AB, true); 5]);
            assert_eq!(find(&results, "a,b").unwrap().sample_steps.len(), 3);
        }

        #[test]
        fn should_return_candidates_sorted_by_occurrences_descending() {
            let xy: (&[&str], bool) = (&["x", "y"], true);
            let results = detect(&[xy, xy, xy, xy, xy, (AB, true), (AB, true), (AB, true)]);
            assert!(results.len() >= 2);
            assert!(results[0].occurrences >= results[1].occurrences);
        }

        #[test]
        fn should_track_success_count_correctly() {
            let results = detect(&[(AB, true), (AB, true), (AB, true), (AB, false)]);
            assert!(find(&results, "a,b").is_none());
        }
    }
}

//! Both tools against the original's recorded output, one test a case. The cases carry the
//! titles of the original's tests; those starting `odd:` were recorded beside them.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod north1;

recorded_cases! {
    scores_what_production_records_rung_4_fails_for_want_of_a_construct_map_rungs_8_and_9_are_not_measured_the_rest_pass => "scores what production records: rung 4 fails for want of a construct map, rungs 8 and 9 are not measured, the rest pass",
    passes_all_ten_rungs_each_on_a_measured_number_once_the_records_production_does_not_write_yet_are_there => "passes all ten rungs, each on a measured number, once the records production does not write yet are there",
    judges_the_proof_criteria_from_records_and_keeps_what_no_record_holds_as_not_measured => "judges the proof criteria from records, and keeps what no record holds as not measured",
    counts_the_calls_of_a_campaign_whose_row_stopped_updating_before_its_sprint_did => "counts the calls of a campaign whose row stopped updating before its sprint did",
    fails_rung_10_when_the_owner_wrote_to_the_campaigns_chat_while_it_ran => "fails rung 10 when the owner wrote to the campaign's chat while it ran",
    fails_rung_1_on_a_boot_older_than_head => "fails rung 1 on a boot older than HEAD",
    opens_every_database_read_only_not_one_byte_of_the_memory_directory_changes => "opens every database read-only: not one byte of the memory directory changes",
    prints_json_from_the_command_line => "prints JSON from the command line",
    does_not_pass_rung_9_on_a_lesson_that_records_no_origin_session_which_is_how_production_writes_every_lesson => "does not pass rung 9 on a lesson that records no origin session, which is how production writes every lesson",
    fails_rung_9_when_the_only_exposure_went_to_the_run_that_learned_the_lesson => "fails rung 9 when the only exposure went to the run that learned the lesson",
    scopes_rung_5_to_campaigns_under_the_scope_gate_when_no_campaign_is_given_as_rungs_2_3_and_10_are => "scopes rung 5 to campaigns under the scope gate when no --campaign is given, as rungs 2, 3 and 10 are",
    still_fails_rung_5_on_a_green_the_gate_never_proved_in_a_campaign_under_the_gate_and_counts_only_legacy_greens_out => "still fails rung 5 on a green the gate never proved in a campaign under the gate, and counts only legacy greens out",
    counts_the_greens_of_a_campaign_created_after_the_gate_first_decided_that_never_ran_under_it => "counts the greens of a campaign created after the gate first decided that never ran under it",
    makes_owner_messages_and_task_facts_not_measured_not_a_crash_when_tasks_db_lacks_the_columns_they_read => "makes owner messages and task facts not measured, not a crash, when tasks.db lacks the columns they read",
    makes_rung_9s_later_run_check_not_measured_when_instincts_has_no_provenance_column => "makes rung 9's later-run check not measured when instincts has no provenance column",
    makes_the_campaign_rungs_not_measured_when_campaigns_db_holds_a_judgements_table_of_another_shape => "makes the campaign rungs not measured when campaigns.db holds a judgements table of another shape",
    makes_a_vault_index_of_another_shape_not_measured_not_a_crash => "makes a vault index of another shape not measured, not a crash",
    refuses_an_unknown_campaign => "refuses an unknown --campaign",
    names_learning_that_was_loaded_and_did_not_match => "names learning that was loaded and did not match",
    names_a_scope_that_held_no_learning_at_all => "names a scope that held no learning at all",
    says_so_when_the_rows_predate_the_candidate_count => "says so when the rows predate the candidate count",
    fails_when_a_later_boot_failed_to_load_it_whatever_an_older_boot_loaded => "fails when a later boot failed to load it, whatever an older boot loaded",
    fails_when_a_later_boot_refused_to_load_it_whatever_an_older_boot_loaded => "fails when a later boot refused to load it, whatever an older boot loaded",
    fails_when_a_later_boot_found_no_strada_mcp_install_and_so_logged_nothing_about_it => "fails when a later boot found no Strada.MCP install and so logged nothing about it",
    reads_the_rotated_archives_oldest_first_when_the_current_file_holds_no_boot => "reads the rotated archives, oldest first, when the current file holds no boot",
    reads_the_rotated_archives_oldest_first_when_the_current_file_holds_no_boot_two_archives => "reads the rotated archives, oldest first, when the current file holds no boot (two archives)",
    is_not_measured_when_no_file_holds_a_boot_marker_not_failed_for_a_boot_that_rotated_away => "is not measured when no file holds a boot marker, not failed for a boot that rotated away",
    is_not_measured_when_the_newest_boot_may_sit_in_an_archive_that_cannot_be_read => "is not measured when the newest boot may sit in an archive that cannot be read",
    counts_a_queued_row_as_unowned_whatever_owners_its_history_names => "counts a queued row as unowned, whatever owners its history names",
    fails_every_rung_with_the_number_that_failed_it => "fails every rung with the number that failed it",
    measures_strada_core_conformance_in_the_games_own_code => "measures Strada.Core conformance in the game's own code",
    does_not_read_framework_copies_installed_under_assets_as_the_games_code => "does not read framework copies installed under Assets as the game's code",
    finds_notes_a_run_wrote_into_a_framework_copy_and_only_with_upstream_to_compare => "finds notes a run wrote into a framework copy, and only with upstream to compare",
    reports_every_rung_as_not_measured_naming_the_missing_source => "reports every rung as not measured, naming the missing source",
    counts_retrievals_that_were_rolled_up_past_the_retention_period => "counts retrievals that were rolled up past the retention period",
    passes_a_landscape_game_capped_at_30_fps_on_the_built_in_pipeline_when_its_spec_asks_for_exactly_that => "passes a landscape game capped at 30 fps on the built-in pipeline when its spec asks for exactly that",
    fails_the_same_project_against_a_spec_asking_for_portrait_on_orientation_alone => "fails the same project against a spec asking for portrait, on orientation alone",
    does_not_measure_what_a_spec_with_no_platform_section_does_not_state_and_fails_none_of_it => "does not measure what a spec with no platform section does not state, and fails none of it",
    reads_the_spec_from_the_ledger_rows_own_words_when_the_campaign_stores_no_gdd_text => "reads the spec from the ledger rows' own words when the campaign stores no GDD text",
    takes_the_frame_rate_target_from_productions_own_claim_lines_on_the_run_before_the_text => "takes the frame-rate target from production's own claim lines on the run before the text",
    holds_a_120_fps_target_against_the_number_the_game_sets_and_a_30_fps_cap_against_60 => "holds a 120 fps target against the number the game sets, and a 30 fps cap against 60",
    reads_a_named_constant_fails_a_game_that_sets_no_frame_rate_and_does_not_guess_an_expression => "reads a named constant, fails a game that sets no frame rate, and does not guess an expression",
    fails_a_urp_project_whose_spec_asks_for_hdrp_and_still_checks_a_scriptable_pipelines_asset_on_every_quality_level => "fails a URP project whose spec asks for HDRP, and still checks a scriptable pipeline's asset on every quality level",
    passes_a_game_that_allows_both_orientations_only_when_its_spec_allows_both => "passes a game that allows both orientations only when its spec allows both",
    does_not_choose_between_two_orientations_a_spec_names_it_says_so => "does not choose between two orientations a spec names; it says so",
    judges_the_platform_the_flags_state_when_there_is_no_campaign_and_exits_2_on_a_value_it_cannot_read => "judges the platform the flags state when there is no campaign, and exits 2 on a value it cannot read",
    rates_each_label_and_provider_on_its_own_counts_a_missing_cache_field_as_0_cached_and_reads_the_rotated_archive => "rates each label and provider on its own, counts a missing cache field as 0 cached, and reads the rotated archive",
    rates_a_group_of_reported_misses_0_names_the_cache_fields_each_groups_lines_came_in_and_keeps_a_group_with_no_field_unmeasured => "rates a group of reported misses 0%, names the cache fields each group's lines came in, and keeps a group with no field unmeasured",
    since_keeps_only_the_calls_logged_at_or_after_it => "--since keeps only the calls logged at or after it",
    names_a_log_with_no_provider_call_and_refuses_a_bad_invocation_or_a_missing_log => "names a log with no provider call, and refuses a bad invocation or a missing log",
    odd_a_database_that_is_not_one_an_empty_one_and_a_directory_where_one_should_be => "odd: a database that is not one, an empty one, and a directory where one should be",
    odd_databases_in_wal_mode_without_sidecars_and_with_them_held_open => "odd: databases in WAL mode without sidecars, and with them held open",
    odd_tables_of_another_shape_one_at_a_time => "odd: tables of another shape, one at a time",
    odd_a_campaign_row_whose_json_columns_are_broken_or_of_another_kind => "odd: a campaign row whose JSON columns are broken or of another kind",
    odd_task_and_learning_rows_holding_blobs_huge_numbers_and_names_javascript_objects_inherit => "odd: task and learning rows holding blobs, huge numbers and names JavaScript objects inherit",
    odd_boot_times_are_read_in_the_zone_of_the_reader => "odd: boot times are read in the zone of the reader",
    odd_log_lines_that_are_not_what_they_should_be => "odd: log lines that are not what they should be",
    odd_an_archive_with_two_members_and_trailing_zeroes_and_a_cut_one => "odd: an archive with two members and trailing zeroes, and a cut one",
    odd_bad_invocations => "odd: bad invocations",
    odd_no_git_on_path_and_a_brain_root_that_is_no_checkout => "odd: no git on PATH, and a brain root that is no checkout",
    odd_cache_hit_lines_with_wide_labels_large_and_fractional_numbers_and_inherited_names => "odd: cache-hit lines with wide labels, large and fractional numbers, and inherited names",
    odd_c_text_the_scan_must_keep_apart => "odd: C# text the scan must keep apart",
    odd_an_admitted_acceptance_run_with_neither_a_total_nor_the_tests_it_expected => "odd: an admitted acceptance run with neither a total nor the tests it expected",
    odd_a_campaign_whose_id_is_a_blob => "odd: a campaign whose id is a blob",
    odd_a_campaign_whose_project_root_is_a_blob => "odd: a campaign whose project root is a blob",
    odd_a_campaign_with_no_project_root => "odd: a campaign with no project root",
    odd_a_numbering_gap_with_a_series_that_has_no_text_and_a_missing_list_that_is_none => "odd: a numbering gap with a series that has no text and a missing list that is none",
    odd_vault_indexes_whose_embedding_mode_is_a_blob_a_number_and_nothing => "odd: vault indexes whose embedding mode is a blob, a number and nothing",
}

#[test]
fn every_recorded_case_has_a_test() {
    let recorded = north1::recorded();
    for case in north1::list(&recorded, "cases") {
        let name = north1::text(case, "name");
        let base = name
            .rsplit_once(" #")
            .map_or(name.as_str(), |(base, _)| base);
        assert!(NAMES.contains(&base), "no test for {name}");
    }
}

fn files_under(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
}

#[test]
fn a_run_leaves_every_byte_of_the_memory_directory_as_it_was() {
    let recorded = north1::recorded();
    for name in [
        "opens every database read-only: not one byte of the memory directory changes",
        "odd: databases in WAL mode without sidecars, and with them held open",
    ] {
        let case = north1::list(&recorded, "cases")
            .iter()
            .find(|case| north1::text(case, "name") == name)
            .unwrap();
        let folder = north1::build(case);
        let memory = folder.0.join("home/.strada-memory");
        let snapshot = || {
            let mut out = Vec::new();
            files_under(&memory, &mut out);
            out.sort();
            out
        };
        let before = snapshot();
        assert!(before.len() >= 3);
        for run in north1::list(case, "runs") {
            if run.get("hold").is_none() {
                north1::tool(&folder, run);
            }
        }
        assert!(snapshot() == before, "{name}: the memory directory changed");
    }
}

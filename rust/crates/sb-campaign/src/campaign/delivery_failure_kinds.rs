//! `campaign/delivery-failure-kinds.ts`: the identity of a delivery round's failure.

/// Marks a signature built from structured kinds rather than from prose.
pub const STRUCTURED_SIGNATURE_PREFIX: &str = "kinds:";

/// The gates' outcomes. A field left at `false` is one the original omits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryFailureFlags {
    pub tests_not_run: bool,
    pub tests_filtered: bool,
    pub compile_broken: bool,
    pub compile_not_run: bool,
    pub playthrough_missing: bool,
    pub playthrough_refused: bool,
    /// The run could not drive the game at all (no driver, no scene, no session).
    pub playthrough_undriveable: bool,
    /// It drove nothing: zero actions recorded.
    pub playthrough_no_actions: bool,
    /// It captured no frames, so nothing was seen.
    pub playthrough_no_frames: bool,
    pub build_broken: bool,
    pub build_not_run: bool,
    pub player_missing: bool,
    pub player_broken: bool,
    pub claims_broken: bool,
    pub structure_refused: bool,
    pub queued_gaps: bool,
    /// The game crashed, threw or quit on the device it was installed on.
    pub device_broken: bool,
    /// A platform the document asked for that no successful build named.
    pub target_unbuilt: bool,
    /// Scope gate (on): GDD rows still failing the system's checks at delivery.
    pub scope_rows_failing: bool,
    /// Scope gate (on): rows whose system check could not be made to work.
    pub scope_checks_faulted: bool,
    /// Scope gate (on): the final acceptance run was not admitted.
    pub scope_unmeasured: bool,
}

/// WHICH GATES failed, from the gates' own outcomes. Sorted, so the set is the identity.
#[must_use]
pub fn delivery_failure_kinds(flags: DeliveryFailureFlags) -> Vec<&'static str> {
    let entries = [
        ("testsNotRun", flags.tests_not_run),
        ("testsFiltered", flags.tests_filtered),
        ("compileBroken", flags.compile_broken),
        ("compileNotRun", flags.compile_not_run),
        ("playthroughMissing", flags.playthrough_missing),
        ("playthroughRefused", flags.playthrough_refused),
        ("playthroughUndriveable", flags.playthrough_undriveable),
        ("playthroughNoActions", flags.playthrough_no_actions),
        ("playthroughNoFrames", flags.playthrough_no_frames),
        ("buildBroken", flags.build_broken),
        ("buildNotRun", flags.build_not_run),
        ("playerMissing", flags.player_missing),
        ("playerBroken", flags.player_broken),
        ("claimsBroken", flags.claims_broken),
        ("structureRefused", flags.structure_refused),
        ("queuedGaps", flags.queued_gaps),
        ("deviceBroken", flags.device_broken),
        ("targetUnbuilt", flags.target_unbuilt),
        ("scopeRowsFailing", flags.scope_rows_failing),
        ("scopeChecksFaulted", flags.scope_checks_faulted),
        ("scopeUnmeasured", flags.scope_unmeasured),
    ];
    let mut kinds: Vec<&'static str> = entries
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(kind, _)| kind)
        .collect();
    // ASCII names: byte order is the order of `sort()`.
    kinds.sort_unstable();
    kinds
}

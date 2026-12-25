## Area "settle": acceptance-prompt, scope-settle, playmode-run

| original | lines | Rust (`sb_acceptance::campaign::`) | lines |
|---|---|---|---|
| `campaign/acceptance-prompt.ts` | 283 | `acceptance_prompt` | 366 |
| `campaign/scope-settle.ts` | 420 | `scope_settle` | 596 |
| `campaign/playmode-run.ts` | 282 | `playmode_run` | 383 |

Proof: `record-settle.ts` → `cases-settle.json` and, with `SB_SEED=90210`, `heldout-settle.json`
(3420 cases each; 8 `derive` cases of each are inputs for the ported tests, not replayed), replayed by `tests/replay_settle.rs`. The 40 tests of the two TypeScript test
files are listed in `ported-settle.txt`; `acceptance-prompt.ts` has no test file of its own and is
covered by the recorded cases.

### Await points
None on either side: all three originals are synchronous.

### Left out, with the search
- The two local `clip` functions (scope-settle.ts 32-35, acceptance-prompt.ts 40-43) are
  `scope_verdict::clip`. `grep -rn -A3 "function clip" src/campaign` shows the same body in both
  and in scope-verdict.ts (the latter only naming its variable `flat`). acceptance-prompt's `flat`
  is that `clip` with no length limit.

### Shape differences
- `read_playmode_run` takes the clock (`now_ms`) as a fourth argument, as `generate_campaign_id`
  does. The original calls `Date.now()` inside.
- `PLAYMODE_RUN_RECORD_REL` is written with `/`.
- `Pick<...>` arguments: the prompt functions take `&CampaignMilestone`; `promptedRequirementIds`
  and `acceptancePromptFor` take the ledger (and GDD path) instead of the campaign.
- `rows_*` return owned rows; `unbound_rows_of` returns `Vec<(rid, text)>` in insertion order;
  `acceptance_block` takes `AcceptanceBlockInput` with `unbound` as a slice (empty for none).
- `scope_bounce_text` takes a not-green verdict's `state` and `reasons`, and the failures map is
  not optional.
- `infrastructure_only` and `worker_integrity` take `sb_contracts`' `TaskRunIntegrity`;
  `ended_on_outage` takes `RunIntegrity`. Keys are typed, so the original's `isTerminalKey` filter
  and its non-array `terminalKeys` branch have nothing to remove.
- `WorkerRunRecord` is a struct, with `From<&PlaymodeRunEvidence>`. Prose verdicts are
  `TaskTestVerdict`. Type guards on non-strings in `failsOnlyOnAcceptance` are the types.
- `parse_worker_lines` returns the disputes themselves. Its pattern is a literal that spells
  `ACCEPTANCE_DISPUTE_PREFIX` with `\s+`.
- A record nested deeper than `sb_js::json`'s limit reads as malformed.

### Lower-crate additions
None.

### Not done
- `UNMEASURABLE_PROOF_RE` belongs to `campaign-manager`; one test holds a copy of it, which the
  port of that file must replace with its own. `deriveTestVerdict` is in `sb-records`, not a dependency here; four tests read its
  verdicts from the recorded `derive` cases.

## Writer C: the campaign storage's JSON codec

`campaign_storage/codec.rs` and `codec/{ledger,judge,evidence,milestone,merge}.rs` (1570 lines). The original
has no codec: `campaign-storage.ts` casts what `JSON.parse` gives and stringifies what it is handed.

- Encoders write keys in the order the original's producers build each object, and omit what is absent.
- Decoders accept any JSON. A missing or wrong-typed field is absent or the type's default; arrays keep one
  element for each stored one. `reconcileDeferred`, `acceptanceFile` and `timeBoxSplitFrom` are not read.
- `merge(raw, base, mine)` is how a stored row is written back: unchanged parts keep the stored JSON, keys
  nothing reads stay, changed keys keep their place, new ones are appended. It recurses only where `base` and
  `mine` are both objects or arrays, so its depth is that of the types; no `DepthGuard`.

Recorded cases: `record-c.ts` writes `cases-c.json` (seed 4411) and `heldout-c.json` (`SB_SEED=987321`), Node
26.15.0, from the original producers (ledger and owners, judge, visual verdict, play-through reader, acceptance
run, device stage, phone build); `tests/codec_w6.rs` replays both byte for byte. The judge's input object is
written in the script in the order `campaign-manager.ts` builds it (that builder is not exported).

No async function, no await points.

Where the shape differs, because the merged types cannot hold it (a row that was read keeps it through `merge`;
a value built in Rust does not have it):

- `ScenarioPlaythroughEvidence.scenarios` is not part of `types::PlaythroughEvidence`.
- A judgement's input: `AcceptanceSource` has no `writtenAtMs`, and `GreenIntegrity` has no `nodes` or
  unreviewed-node count, so a newly appended input lacks them and its `input_sha256` differs from Node's for
  the same settle.
- Milestone keys of a new object follow the construction order in the source; Node's order also depends on
  which later assignment came first.
- `encode_run` tells the early refusal's key order from the judged one by what the result holds.
- An enum word nobody defined reads as: kind `rule`, status `open`, outcome `unmeasured`, reason class
  `unmeasurable`, milestone status `pending`, writer independence `same-model`.

# W6-TOOL2, vault and Obsidian tools

## Files and lines

| Original, src/agents/tools | lines | Port, src/agents/tools | lines |
| --- | ---: | --- | ---: |
| vault-graph-explore-tool.ts | 163 | vault_graph_explore_tool.rs | 316 |
| vault-init-tool.ts | 60 | vault_init_tool.rs | 102 |
| vault-not-found.ts | 11 | vault_not_found.rs | 20 |
| vault-search-tool.ts | 432 | vault_search_tool.rs | 520 |
| vault-status-tool.ts | 34 | vault_status_tool.rs | 114 |
| vault-sync-tool.ts | 37 | vault_sync_tool.rs | 78 |
| vault-write-note-tool.ts | 222 | vault_write_note_tool.rs | 319 |
| obsidian-append-tool.ts | 97 | obsidian_append_tool.rs | 137 |
| obsidian-search-tool.ts | 95 | obsidian_search_tool.rs | 267 |
| (shared) | | vault_shared.rs | 116 |

1151 original lines, 1989 port lines.

## Folded into one

- The vault pick of the two Obsidian tools: `vault_shared::obsidian_vaults`. Proof:
  `diff <(sed -n 60,73p obsidian-append-tool.ts) <(sed -n 41,54p obsidian-search-tool.ts)`
  is empty.
- The registry and query checks of graph-explore and search: `vault_shared::registry_and_query`.
  `diff <(sed -n 59,72p vault-graph-explore-tool.ts) <(sed -n 116,129p vault-search-tool.ts)`
  gives one line, the length test: `!rawQuery` against `rawQuery.length < MIN_QUERY_LEN`. The
  minimum and the refusal's text are the caller's.
- The two empty answers of search: `Notes::reply`.
  `diff <(sed -n 319,326p vault-search-tool.ts) <(sed -n 330,337p vault-search-tool.ts)` is
  empty; they differ in the first line.
- `resolve_untyped` (in `vault_status_tool.rs`) is what `registry.resolve` does with a `vaultId`
  that is not text; status and sync, which check no type, share it.

Nothing is left out. `vault-search-tool.ts`'s trailing type re-exports have no counterpart.

## Lower crates

No change. `sb-tools` gains the dev-dependencies `sb-net` and `sb-sqlite` (`Cargo.lock` follows).

## Test seams

None added. The clock is `sb_rt::date_now`, frozen in the tests by `sb_rt::use_virtual_time`.

## Where the port differs, by the lower crates' types

- `VaultDirectory::resolve`, `VaultRegistry::get`, `VaultQuery::focus_files` and `lang_filter`,
  `IVault::write_file`, `reindex_file`, `append_note` and `append_to_heading` take a `String` or
  `&str` path or id: a lone surrogate there reaches the vault as U+FFFD.
  `VaultNoteWriteResult::reindex_error` is a `String`, with the same effect on the text shown.
  The held-out draws put no lone surrogate in those places.
- The manifest is read as UTF-8 text and compared with the content's lossy form.
- The constructor tools (init, status, sync, both Obsidian) hold `sb_retrieval`'s
  `VaultRegistry`, as the original holds its class; the others take `ToolContext`'s
  `VaultDirectory`.

## Await points

`x` is `start(x()).await`. An `await x?.()` or a guarded call that makes no `await` when the
method is absent is `if_there`.

| Function | Original awaits, in order | Port, in order |
| --- | --- | --- |
| graph-explore `execute` | per vault: `vault.query`; `vault.readCanvas?.()` | the same two; the second takes its turn without the method too |
| init `execute` | `registry.createAndRegister` (root only); `init`; `vault.startWatch()` (if there) | the same three |
| search `execute` | `Promise.allSettled` | `all` |
| search, the mapped arrow | `v.query` | `query_one`: `query` |
| status `execute` | per vault: `v.stats()` | `stats` |
| sync `execute` | `v.sync()` | `sync` |
| write-note `execute` | per vault: `noteWriteRefusal`; then per vault: `writeFile` (if there); `reindexFile` (if there); `regenerateCanvas` (if there) | the same four; the last two in `refresh`, awaited in place |
| `noteWriteRefusal` | `readFile(...).catch` (manifest only) | `ready` read |
| obsidian-append `execute` | `appendToHeading` or `appendNote` (none if absent) | the same |
| obsidian-search `execute` | per vault: `searchObsidian` (none if absent); on failure `vault.query` | the same; the second in `fallback_lines`, awaited in place |

`vault_status`, `vault_not_found` and the other helpers are synchronous in both.

## Proof

- `fixtures/sb-tools/W6-TOOL2/vault/scenarios.json`: recorded calls of the eight tools over a
  real registry of fake vaults: the answer or what was thrown, every call of a vault and of the
  context's registry in order, warnings, registry ids and init states, the tree afterwards;
  names, descriptions and schemas. The log carries a mark for every turn of the microtask queue,
  so a missing or added `await` shows. Off where real files are read (`ticks: false`: creating a
  vault, the manifest).
- `heldout.json`: seeded random calls drawn after the port was written (seed 20261225; seeds 1,
  9, 77 and 4242 also replayed equal, not kept).
- Recorded with Node 26.15.0 on Linux. Both sides name the temporary folder by its real path.
  The cases with links need Unix.
- `ported-tests.txt`: every case by name, with those of `vault-search-lease.test.ts`. The
  obsidian-append API cases run a real `ObsidianVault` over a fake transport.

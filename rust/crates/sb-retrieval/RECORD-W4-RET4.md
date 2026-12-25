- Start: Fri Dec 25 15:45:44 UTC 2026

# W4-RET4: the vaults

## Left out or folded, with proof
- W4-03: query, stats, listBacklinks, the edge cache, readCanvas, delete, readFile, canvas
  serialization and the embed helper exist once (`vault_core`, `unity_project_vault`), used by
  both vaults. Kept per vault: findCallers id matching, what an embedding failure leaves, when the
  hash is committed, whether extractor errors are rethrown, path canonicalisation, wikilinks,
  canvas error validation and redaction.
- W4-10: ObsidianVault rebuild/writeNote/deleteNote, ObsidianClient ObsidianNote/getNote/deleteNote/
  listFiles/getActiveNote, UnityProjectVault rebuild/listSymbolsForTest.
  `grep -rnE "\.(rebuild|writeNote|deleteNote|getNote|getActiveNote|hasFactory)\(" src scripts`
  (tests excluded) finds only `obsidian-vault.ts:443` (inside the left-out deleteNote) and
  DevKnowledgeWriter's own writeNote interface (`dev-knowledge-writer.ts:240`,
  `learning-pipeline.ts:2732`). `IVault` declares no rebuild, so nothing is stubbed.
- W4-33: UnityProjectVault imports the watcher directly; the import await, the second guard and the
  "not available" error are gone. SelfVault keeps its own awaits and double check.
- Obsidian client: the non-string body branch (JSON.stringify) is unreachable, every body is text.

## Changes to lower crates
- sb-contracts `vault_interface.rs`: `VaultSyncResult.canvas` (new field: a struct literal of
  another unit would need it at merge), `VaultCanvasStatus`, `VaultNoteWriteResult`,
  trait `DevKnowledgeNoteWriter`, optional `IVault` methods `reindex_file`, `start_watch`,
  `append_note`, `append_to_heading`, `search_obsidian` (default `None`; the tools duck-type them).
- sb-net: `Client::agent_with_ca`, `Client::close_agent` (test `tests/w4_agent_ca.rs`).

## Differences
- A vector hit's `chunkId` is taken only when it is a string. Unreachable otherwise: the one writer
  of the store is the embedding adapter, with `{ chunkId: string }` (`embedding-adapter.ts:147`).
- `IVault` takes `String`, so a lone surrogate cannot arrive through query text or paths.
- The Obsidian client's TLS is rustls: the plugin's self-signed certificate is accepted when it is
  the configured one and names the host.

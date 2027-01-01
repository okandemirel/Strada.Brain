//! The differences that stay, one by one: where, which line, and what explains it. One that no
//! longer occurs fails the comparison as a new one does.

/// (section, a part of the line, why).
pub type Expected = (&'static str, &'static str, &'static str);

const LRN1: &str = "W5-LRN1: the solutions table, error_patterns_fts with its triggers, and evolution_proposals are left out";
const MEM1: &str = "W5-MEM1 (W5-06): the patterns table is left out";
const REC1: &str = "W4-REC1: the digest_state table is left out";
const RET1_QUANTIZED: &str = "W4-RET1 (W4-05): the scalar copies and their field are left out";
const RET1: &str = "W4-RET1: the port has the one exact vector index";

macro_rules! learning {
    ($db:literal) => {
        [
            ($db, "idx_solutions_pattern", LRN1),
            ($db, "sqlite_autoindex_solutions_1", LRN1),
            ($db, "\"name\":\"solutions\"", LRN1),
            ($db, "\"name\":\"error_patterns_fts\"", LRN1),
            ($db, "\"name\":\"error_patterns_fts_config\"", LRN1),
            ($db, "\"name\":\"error_patterns_fts_data\"", LRN1),
            ($db, "\"name\":\"error_patterns_fts_docsize\"", LRN1),
            ($db, "\"name\":\"error_patterns_fts_idx\"", LRN1),
            ($db, "\"name\":\"error_patterns_ad\"", LRN1),
            ($db, "\"name\":\"error_patterns_ai\"", LRN1),
            ($db, "\"name\":\"error_patterns_au\"", LRN1),
            ($db, "\"name\":\"evolution_proposals\"", LRN1),
            ($db, "sqlite_autoindex_evolution_proposals_1", LRN1),
        ]
    };
}

/// Section names with `<epoch-ms>` stand for the backup the learning store makes at a boot.
pub fn all() -> Vec<Expected> {
    let mut out: Vec<Expected> = Vec::new();
    out.extend(learning!("home/memory/learning.db schema"));
    out.extend(learning!("home/memory/learning.db.bak-<epoch-ms> schema"));
    macro_rules! tables {
        ($db:literal, $($table:literal),*) => {
            $(
                out.push((concat!($db, " table_info ", $table), "only original", LRN1));
                out.push((concat!($db, " rows ", $table), "only original", LRN1));
            )*
        };
    }
    tables!(
        "home/memory/learning.db",
        "solutions",
        "error_patterns_fts",
        "error_patterns_fts_config",
        "error_patterns_fts_data",
        "error_patterns_fts_docsize",
        "error_patterns_fts_idx",
        "evolution_proposals"
    );
    tables!(
        "home/memory/learning.db.bak-<epoch-ms>",
        "solutions",
        "error_patterns_fts",
        "error_patterns_fts_config",
        "error_patterns_fts_data",
        "error_patterns_fts_docsize",
        "error_patterns_fts_idx",
        "evolution_proposals"
    );
    const MEMORY: &str = "home/memory/agentdb/memory.db schema";
    out.extend([
        (MEMORY, "idx_patterns_confidence", MEM1),
        (MEMORY, "\"name\":\"idx_patterns_key\"", MEM1),
        (MEMORY, "idx_patterns_key_unique", MEM1),
        (MEMORY, "sqlite_autoindex_patterns_1", MEM1),
        (MEMORY, "sqlite_autoindex_patterns_2", MEM1),
        (MEMORY, "\"name\":\"patterns\"", MEM1),
        (
            "home/memory/agentdb/memory.db table_info patterns",
            "only original",
            MEM1,
        ),
        (
            "home/memory/agentdb/memory.db rows patterns",
            "only original",
            MEM1,
        ),
        (
            "home/memory/daemon.db schema",
            "sqlite_autoindex_digest_state_1",
            REC1,
        ),
        (
            "home/memory/daemon.db schema",
            "\"name\":\"digest_state\"",
            REC1,
        ),
        (
            "home/memory/daemon.db table_info digest_state",
            "only original",
            REC1,
        ),
        (
            "home/memory/daemon.db rows digest_state",
            "only original",
            REC1,
        ),
        // The graph file of hnswlib against the manifest of the exact index, and its name in
        // the metadata, which is one line of both sides.
        ("home/memory/agentdb/hnsw/hnsw.index", "96 bytes", RET1),
        (
            "home/memory/agentdb/hnsw/hnsw.index",
            "strada-exact-v1",
            RET1,
        ),
        (
            "home/memory/agentdb/hnsw/metadata.json",
            "\"indexFormat\":\"hnswlib\"",
            RET1,
        ),
        (
            "home/memory/agentdb/hnsw/metadata.json",
            "\"indexFormat\":\"strada-exact-v1\"",
            RET1,
        ),
        (
            "home/memory/agentdb/hnsw/metadata.json",
            "\"quantizedVectors\":[]",
            RET1_QUANTIZED,
        ),
        // The original is started without its launcher, which is what prints this.
        (
            "log",
            "Preparing Strada build...",
            "the launcher's preparation, which the original's side does not run",
        ),
    ]);
    out
}

/// On a home the original wrote, the stores are there already: no table differs. The vector
/// index still does.
pub fn written() -> Vec<Expected> {
    all()
        .into_iter()
        .filter(|(section, _, why)| *section == "log" || *why == RET1 || *why == RET1_QUANTIZED)
        .collect()
}

/// A delegate keeps a memory of its own, with the same two omissions as the daemon's.
pub fn delegation() -> Vec<Expected> {
    let mut out = all();
    out.extend([
        (AGENT_SCHEMA, "idx_patterns_confidence", MEM1),
        (AGENT_SCHEMA, "\"name\":\"idx_patterns_key\"", MEM1),
        (AGENT_SCHEMA, "idx_patterns_key_unique", MEM1),
        (AGENT_SCHEMA, "sqlite_autoindex_patterns_1", MEM1),
        (AGENT_SCHEMA, "sqlite_autoindex_patterns_2", MEM1),
        (AGENT_SCHEMA, "\"name\":\"patterns\"", MEM1),
        (
            "home/memory/agents/<agent>/memory.db table_info patterns",
            "only original",
            MEM1,
        ),
        (
            "home/memory/agents/<agent>/memory.db rows patterns",
            "only original",
            MEM1,
        ),
        (
            "home/memory/agents/<agent>/hnsw/hnsw.index",
            "96 bytes",
            RET1,
        ),
        (
            "home/memory/agents/<agent>/hnsw/hnsw.index",
            "strada-exact-v1",
            RET1,
        ),
        (
            "home/memory/agents/<agent>/hnsw/metadata.json",
            "\"indexFormat\":\"hnswlib\"",
            RET1,
        ),
        (
            "home/memory/agents/<agent>/hnsw/metadata.json",
            "\"indexFormat\":\"strada-exact-v1\"",
            RET1,
        ),
        (
            "home/memory/agents/<agent>/hnsw/metadata.json",
            "\"quantizedVectors\":[]",
            RET1_QUANTIZED,
        ),
    ]);
    out
}

const AGENT_SCHEMA: &str = "home/memory/agents/<agent>/memory.db schema";

/// Lines of the log that each vault writes on its own: the vaults index side by side, so no
/// order holds among them or against the rest. Only that both sides have them is compared.
pub const UNPLACED: &[&str] = &[
    "[vault] async init complete for knowledge:",
    "[vault] async init complete for generic:",
    "vector store is non-semantic: chunks are indexed lexically only",
];

/// Detached work of the log, one strand each. A strand's lines are compared in their own
/// order; where they fall among the other lines hangs on how long file calls and a child
/// process take, and is not compared.
pub const STRANDS: &[&[&str]] = &[
    // The sync of the framework packages.
    &[
        // The fallback of a sync is a `git clone`, a child process.
        "Git fallback clone failed for ",
        "Framework source origin reconciled for ",
        "Framework Knowledge Layer synced",
        "Framework knowledge section trimmed to fit the prompt budget",
    ],
    // The providers, brought up beside the memory: `w10_boot2_boot` holds them apart too.
    &[
        "Provider ready: ollama",
        "AI provider chain initialized",
        "AI provider health check passed",
        "Ollama verified as reachable",
    ],
    // The pass that gives hash embeddings real ones, which the boot does not wait for.
    &[
        "[AgentDB] Batch re-embed failed",
        "[AgentDB] Failed to re-embed entry",
        "[AgentDB] Re-embedding:",
        "[AgentDB] Hash-to-real embedding scan complete",
        "[Bootstrap] Re-embedded ",
    ],
];

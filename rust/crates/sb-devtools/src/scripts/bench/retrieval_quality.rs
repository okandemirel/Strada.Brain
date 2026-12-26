//! `scripts/bench/retrieval-quality.mjs`: does the vault's search find the right chunks.

use std::fs;
use std::sync::LazyLock;

use sb_contracts::vault::vault_interface::{VaultChunk, VaultFile, VaultFileKind, VaultFileLang};
use sb_js::json::{Object, Value, parse, stringify_pretty};
use sb_js::number::{number_to_string, to_fixed};
use sb_js::{DepthGuard, JsString, Regex, cmp16, locale_compare, path};
use sb_log::runtime_paths::Env;
use sb_retrieval::vault::chunker::chunk_file;
use sb_retrieval::vault::fts_query::{VaultQueryError, escape_fts_query};
use sb_retrieval::vault::sqlite_vault_store::SqliteVaultStore;
use sb_sqlite::Db;
use sha2::{Digest, Sha256};

use crate::scripts::bench::make_corpus::hex;
use crate::scripts::support::{
    exists, fs_error, make_temp, read_text, remove_all, thrown, uncaught,
};

/// How far quality may drop before `--check` fails, in absolute metric points.
const TOLERANCE: f64 = 0.005;
const TOP_K: usize = 10;
const QUERY_COUNT: usize = 60;
const CORPUS_NAME: &str = "unity-synth-v1-s";

const METRICS: [(&str, &str); 4] = [
    ("ndcg10", "nDCG@10"),
    ("recall10", "Recall@10"),
    ("recallCapped10", "Recall@10cap"),
    ("mrr", "MRR"),
];

struct CorpusFile {
    path: String,
    content: JsString,
    lang: &'static str,
}

fn names_of(dir: &str) -> Result<Vec<String>, String> {
    let mut names = fs::read_dir(dir)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| fs_error(&e, "scandir", dir))?
        .iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort_by(|a, b| cmp16(a, b));
    Ok(names)
}

fn load_corpus(corpus: &str) -> Result<Vec<CorpusFile>, String> {
    let mut files = Vec::new();
    for (folder, prefix, lang) in [
        (&["Assets", "Scripts"][..], "Assets/Scripts", "csharp"),
        (&["Docs"][..], "Docs", "markdown"),
    ] {
        let mut parts = vec![corpus];
        parts.extend_from_slice(folder);
        let dir = path::join(&parts);
        for name in names_of(&dir)? {
            let content = read_text(&path::join(&[&dir, &name]))?;
            files.push(CorpusFile {
                path: format!("{prefix}/{name}"),
                content: content.as_str().into(),
                lang,
            });
        }
    }
    Ok(files)
}

/// A query and the chunks that answer it, in the order they were found.
#[derive(Clone, Debug)]
pub struct Query {
    pub query: String,
    pub relevant: Vec<String>,
}

/// The query set and its relevance judgments: the two families, `exact` and `split`.
///
/// # Errors
///
/// What the regular expression throws.
pub fn build_queries(
    chunks_by_file: &[Vec<VaultChunk>],
) -> Result<[(&'static str, Vec<Query>); 2], String> {
    let declaration = Regex::new(r"public void ([A-Za-z]+)\(int id, float delta\)", "g")
        .map_err(|e| thrown(&e))?;
    // Method name to the chunks declaring it, both in the order first met.
    let mut declaring = hashlink::LinkedHashMap::<String, hashlink::LinkedHashSet<String>>::new();
    for chunks in chunks_by_file {
        for chunk in chunks {
            let found = declaration
                .match_all(&chunk.content.to_string_lossy())
                .map_err(|e| thrown(&e))?;
            for m in found {
                let name = m.groups.get(1).cloned().flatten().unwrap_or_default();
                let ids = declaring.entry(name).or_insert_with(Default::default);
                if !ids.contains(&chunk.chunk_id) {
                    ids.insert(chunk.chunk_id.clone());
                }
            }
        }
    }
    let mut usable: Vec<_> = declaring
        .into_iter()
        .filter(|(_, ids)| ids.len() >= 2)
        .collect();
    usable.sort_by(|(a, _), (b, _)| locale_compare(a, b));
    usable.truncate(QUERY_COUNT);

    let mut exact = Vec::new();
    let mut split = Vec::new();
    for (name, ids) in usable {
        let relevant: Vec<String> = ids.into_iter().collect();
        split.push(Query {
            query: split_identifier(&name)?,
            relevant: relevant.clone(),
        });
        exact.push(Query {
            query: name,
            relevant,
        });
    }
    Ok([("exact", exact), ("split", split)])
}

/// `UpdateBuff` -> `Update Buff`.
fn split_identifier(name: &str) -> Result<String, String> {
    Regex::new("([a-z0-9])([A-Z])", "g")
        .and_then(|mut re| re.replace(name, "$1 $2"))
        .map_err(|e| thrown(&e))
}

fn discount(i: usize) -> f64 {
    1.0 / libm::log2(i as f64 + 2.0)
}

/// Binary-relevance nDCG.
#[must_use]
pub fn ndcg(ranked: &[String], relevant: &[String], k: usize) -> f64 {
    let mut dcg = 0.0;
    for (i, id) in ranked.iter().take(k).enumerate() {
        if relevant.contains(id) {
            dcg += discount(i);
        }
    }
    let mut ideal = 0.0;
    for i in 0..k.min(relevant.len()) {
        ideal += discount(i);
    }
    if ideal == 0.0 { 0.0 } else { dcg / ideal }
}

fn hits(ranked: &[String], relevant: &[String], k: usize) -> f64 {
    ranked
        .iter()
        .take(k)
        .filter(|id| relevant.contains(id))
        .count() as f64
}

/// True recall@k.
#[must_use]
pub fn recall(ranked: &[String], relevant: &[String], k: usize) -> f64 {
    if relevant.is_empty() {
        0.0
    } else {
        hits(ranked, relevant, k) / relevant.len() as f64
    }
}

/// Recall@k divided by `min(|relevant|, k)`.
#[must_use]
pub fn recall_capped(ranked: &[String], relevant: &[String], k: usize) -> f64 {
    if relevant.is_empty() {
        0.0
    } else {
        hits(ranked, relevant, k) / relevant.len().min(k) as f64
    }
}

#[must_use]
pub fn reciprocal_rank(ranked: &[String], relevant: &[String]) -> f64 {
    ranked
        .iter()
        .position(|id| relevant.contains(id))
        .map_or(0.0, |i| 1.0 / (i as f64 + 1.0))
}

struct Scored {
    /// In the order of [`METRICS`].
    metrics: [f64; 4],
    zero_hit: usize,
}

struct Measured {
    chunks: usize,
    queries: usize,
    /// `family`, `query`, `relevantChunks`.
    pins: Vec<(&'static str, String, usize)>,
    judgments_hash: String,
    families: Vec<(&'static str, Scored)>,
}

/// The identity of the measurement: which queries were asked, and which chunks answer them.
fn ground_truth_pins(
    families: &[(&'static str, Vec<Query>)],
) -> (Vec<(&'static str, String, usize)>, String) {
    let mut lines = Vec::new();
    let mut queries = Vec::new();
    for (family, entries) in families {
        for Query { query, relevant } in entries {
            let mut ids = relevant.clone();
            ids.sort_by(|a, b| cmp16(a, b));
            lines.push(format!("{family}\t{query}\t{}", ids.join(",")));
            queries.push((*family, query.clone(), ids.len()));
        }
    }
    let mut hash = hex(&Sha256::digest(lines.join("\n").as_bytes()));
    hash.truncate(32);
    (queries, hash)
}

fn rounded(sum: f64, n: usize) -> Result<f64, String> {
    let fixed = to_fixed(sum / n as f64, 4).map_err(|e| thrown(&e))?;
    Ok(sb_js::number::to_number(&fixed))
}

fn score(store: &SqliteVaultStore, queries: &[Query]) -> Result<Scored, String> {
    let mut sums = [0.0_f64; 4];
    let mut zero_hit = 0;
    for Query { query, relevant } in queries {
        let fts = escape_fts_query(&query.as_str().into())
            .map_err(|e| format!("{}: {e}", VaultQueryError::NAME))?;
        let ranked: Vec<String> = store
            .search_fts(&fts, TOP_K as f64)
            .into_iter()
            .map(|hit| hit.chunk_id)
            .collect();
        let each = [
            ndcg(&ranked, relevant, TOP_K),
            recall(&ranked, relevant, TOP_K),
            recall_capped(&ranked, relevant, TOP_K),
            reciprocal_rank(&ranked, relevant),
        ];
        for (sum, one) in sums.iter_mut().zip(each) {
            *sum += one;
        }
        if !ranked.iter().any(|id| relevant.contains(id)) {
            zero_hit += 1;
        }
    }
    let mut metrics = [0.0; 4];
    for (metric, sum) in metrics.iter_mut().zip(sums) {
        *metric = rounded(sum, queries.len())?;
    }
    Ok(Scored { metrics, zero_hit })
}

/// How a run of the measurement ends before the script's end.
enum Stop {
    Exit(u8),
    Thrown(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Thrown(message)
    }
}

struct Places {
    corpus: String,
    baseline: String,
    queries: String,
}

fn measure(places: &Places, env: &Env, err: &mut dyn FnMut(&str)) -> Result<Measured, Stop> {
    sb_log::logger::create_logger("error", "retrieval.log").map_err(|e| e.to_string())?;
    if !exists(&places.corpus) {
        err(&format!(
            "Corpus missing at {}\nRun: npm run bench:corpus",
            places.corpus
        ));
        return Err(Stop::Exit(2));
    }
    let corpus = load_corpus(&places.corpus)?;
    let chunks_by_file: Vec<Vec<VaultChunk>> = corpus
        .iter()
        .map(|file| chunk_file(&file.path, &file.content, file.lang))
        .collect();

    let dir = make_temp(env, "strada-retr-")?;
    let db = Db::spawn().map_err(|e| e.to_string())?;
    let store =
        SqliteVaultStore::new(&db, &path::join(&[&dir, "index.db"])).map_err(|e| e.to_string())?;
    let measured = fill_and_score(&store, &corpus, &chunks_by_file, err);
    // `process.exit` runs no `finally`, and leaves the database as it is.
    if matches!(measured, Err(Stop::Exit(_))) {
        std::mem::forget(store);
        std::mem::forget(db);
    } else {
        store.close().map_err(|e| e.to_string())?;
        remove_all(&dir);
    }
    measured
}

fn fill_and_score(
    store: &SqliteVaultStore,
    corpus: &[CorpusFile],
    chunks_by_file: &[Vec<VaultChunk>],
    err: &mut dyn FnMut(&str),
) -> Result<Measured, Stop> {
    store.migrate().map_err(|e| e.to_string())?;
    for (file, chunks) in corpus.iter().zip(chunks_by_file) {
        let kind = if file.lang == "markdown" {
            "doc"
        } else {
            "source"
        };
        store
            .upsert_file(&VaultFile {
                path: file.path.clone(),
                blob_hash: file.path.clone(),
                mtime_ms: 0.0,
                size: file.content.len() as f64,
                lang: VaultFileLang::from(file.lang),
                kind: VaultFileKind::from(kind),
                indexed_at: 0.0,
            })
            .map_err(|e| e.to_string())?;
        for chunk in chunks {
            store.upsert_chunk(chunk).map_err(|e| e.to_string())?;
        }
    }
    let families = build_queries(chunks_by_file)?;
    let queries = families.first().map_or(0, |(_, q)| q.len());
    if queries == 0 {
        err("No usable queries derived from the corpus — the generator's shape changed.");
        return Err(Stop::Exit(2));
    }
    let mut scored = Vec::new();
    for (family, queries) in &families {
        scored.push((*family, score(store, queries)?));
    }
    let (pins, judgments_hash) = ground_truth_pins(&families);
    Ok(Measured {
        chunks: chunks_by_file.iter().map(Vec::len).sum(),
        queries,
        pins,
        judgments_hash,
        families: scored,
    })
}

fn fixed4(n: f64) -> String {
    to_fixed(n, 4).unwrap_or_default()
}

fn report(root: &str, cwd: &str, r: &Measured, places: &Places, out: &mut dyn FnMut(&str)) {
    out(&format!(
        "corpus {CORPUS_NAME}: {} chunks, {} queries per family, top-{TOP_K}",
        r.chunks, r.queries
    ));
    out(&format!(
        "judgments {} (chunker-derived; pinned in {})",
        r.judgments_hash,
        path::relative(root, &places.queries, || cwd.to_owned())
    ));
    for (family, m) in &r.families {
        let label = if *family == "exact" {
            "exact identifier   (UpdateBuff)"
        } else {
            "as a human types it (Update Buff)"
        };
        out(&format!("\n  {label}"));
        for ((_, label), value) in METRICS.iter().zip(m.metrics) {
            out(&format!("    {label:<13} {}", fixed4(value)));
        }
        out(&format!(
            "    {:<13} {} / {} queries",
            "zero-hit", m.zero_hit, r.queries
        ));
    }
    out(
        "\n  Recall@10 is the true fraction of relevant chunks returned; Recall@10cap divides by\n  min(relevant, 10), so it can read 1.0 while half the answers were never returned.",
    );
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Object {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    out
}

fn count(n: usize) -> Value {
    Value::Number(n as f64)
}

fn text(s: &str) -> Value {
    Value::String(s.into())
}

fn query_list(r: &Measured) -> Value {
    Value::Array(
        r.pins
            .iter()
            .map(|(family, query, relevant)| {
                Value::Object(object([
                    ("family", text(family)),
                    ("query", text(query)),
                    ("relevantChunks", count(*relevant)),
                ]))
            })
            .collect(),
    )
}

fn baseline_of(r: &Measured) -> Value {
    let families = r.families.iter().map(|(family, m)| {
        let mut scores = Object::new();
        for ((key, _), value) in METRICS.iter().zip(m.metrics) {
            scores.insert(*key, Value::Number(value));
        }
        scores.insert("zeroHitQueries", count(m.zero_hit));
        (*family, Value::Object(scores))
    });
    let mut scored = Object::new();
    for (family, scores) in families {
        scored.insert(family, scores);
    }
    Value::Object(object([
        ("corpus", text(CORPUS_NAME)),
        ("chunks", count(r.chunks)),
        ("queries", count(r.queries)),
        ("topK", count(TOP_K)),
        (
            "groundTruth",
            Value::Object(object([("judgmentsHash", text(&r.judgments_hash))])),
        ),
        ("families", Value::Object(scored)),
    ]))
}

fn pins_of(r: &Measured) -> Value {
    Value::Object(object([
        (
            "_",
            text(
                "Pinned query set and the hash of the judgments the chunker derived for it. A moved hash means the chunker changed what counts as a right answer, so the metrics no longer answer the baseline's question. Re-record deliberately.",
            ),
        ),
        ("corpus", text(CORPUS_NAME)),
        ("topK", count(TOP_K)),
        ("chunks", count(r.chunks)),
        ("queries", query_list(r)),
        ("judgmentsHash", text(&r.judgments_hash)),
    ]))
}

/// `value.key` of a parsed JSON value.
fn member<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    static UNDEFINED: Value = Value::Undefined;
    match value {
        Value::Null | Value::Undefined => Err(format!(
            "TypeError: Cannot read properties of {} (reading '{key}')",
            if matches!(value, Value::Null) {
                "null"
            } else {
                "undefined"
            }
        )),
        Value::Object(o) => Ok(o.get(key).unwrap_or(&UNDEFINED)),
        _ => Ok(&UNDEFINED),
    }
}

fn shown(value: &Value) -> Result<String, String> {
    sb_js::template_string(value, &mut DepthGuard::new(512)).map_err(|e| thrown(&e))
}

fn is_count(value: &Value, n: usize) -> bool {
    value.as_number() == Some(n as f64)
}

fn is_text(value: &Value, s: &str) -> bool {
    matches!(value, Value::String(v) if v == s)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null | Value::Bool(false) => false,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// What differs between the pinned query set and judgments and this run's.
fn compare_pins(pinned: &Value, current: &Measured) -> Result<Vec<String>, String> {
    let given = member(pinned, "queries")?;
    let pinned_queries: &[Value] = match given {
        Value::Undefined | Value::Null => &[],
        Value::Array(items) => items,
        _ => return Err("TypeError: pinnedQ.map is not a function".to_owned()),
    };
    let pinned_keys = pinned_queries
        .iter()
        .map(|q| {
            Ok(format!(
                "{}/{}",
                shown(member(q, "family")?)?,
                shown(member(q, "query")?)?
            ))
        })
        .collect::<Result<Vec<_>, String>>()?
        .join("|");
    let current_keys = current
        .pins
        .iter()
        .map(|(family, query, _)| format!("{family}/{query}"))
        .collect::<Vec<_>>()
        .join("|");
    if pinned_keys != current_keys {
        return Ok(vec![format!(
            "the QUERY SET changed: {} pinned, {} derived. The corpus generator or the query derivation moved; re-record deliberately.",
            pinned_queries.len(),
            current.pins.len()
        )]);
    }
    let hash = member(pinned, "judgmentsHash")?;
    if is_text(hash, &current.judgments_hash) {
        return Ok(Vec::new());
    }
    static UNDEFINED: Value = Value::Undefined;
    let was = |i: usize| match pinned_queries.get(i) {
        Some(Value::Object(o)) => o.get("relevantChunks").unwrap_or(&UNDEFINED),
        _ => &UNDEFINED,
    };
    let moved: Vec<_> = current
        .pins
        .iter()
        .enumerate()
        .filter(|(i, (_, _, relevant))| !is_count(was(*i), *relevant))
        .collect();
    let tail = if moved.is_empty() {
        " (counts unchanged, boundaries moved)".to_owned()
    } else {
        let examples = moved
            .iter()
            .take(3)
            .map(|(i, (family, query, relevant))| {
                Ok(format!(
                    "{family}/{query}: {} -> {relevant}",
                    shown(was(*i))?
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        format!(
            ", and {} query/queries changed how many chunks they match (e.g. {})",
            moved.len(),
            examples.join("; ")
        )
    };
    Ok(vec![format!(
        "the GROUND TRUTH changed (judgments {} -> {}). The chunker now splits the corpus differently, so the relevant-chunk ids moved{tail}. Every metric below answers a different question than the baseline. Re-record deliberately.",
        shown(hash)?,
        current.judgments_hash
    )])
}

fn read_json(file: &str) -> Result<Value, String> {
    parse(&read_text(file)?).map_err(|e| thrown(&e))
}

struct Console<'a> {
    out: &'a mut dyn FnMut(&str),
    err: &'a mut dyn FnMut(&str),
}

fn check(
    argv: &[String],
    root: &str,
    cwd: &str,
    places: &Places,
    result: &Measured,
    console: &mut Console<'_>,
) -> Result<u8, String> {
    let flag = |name: &str| argv.iter().any(|a| a == name);
    let relative = |file: &str| path::relative(root, file, || cwd.to_owned());
    if !exists(&places.baseline) {
        (console.err)(&format!(
            "\nNo baseline at {} — run with --record first.",
            relative(&places.baseline)
        ));
        return Ok(2);
    }
    if !exists(&places.queries) {
        (console.err)(&format!(
            "\nNo pinned query set at {} — without it a chunker change silently rewrites the ground truth. Run with --record first.",
            relative(&places.queries)
        ));
        return Ok(2);
    }
    let base = read_json(&places.baseline)?;
    let pinned = read_json(&places.queries)?;
    let mut failures = Vec::new();

    let corpus = member(&base, "corpus")?;
    let queries = member(&base, "queries")?;
    if !is_text(corpus, CORPUS_NAME) || !is_count(queries, result.queries) {
        (console.err)(&format!(
            "\nBaseline is not comparable: recorded {}/{} queries, measured {CORPUS_NAME}/{}. Re-record deliberately.",
            shown(corpus)?,
            shown(queries)?,
            result.queries
        ));
        return Ok(2);
    }
    let problems = compare_pins(&pinned, result)?;
    if !problems.is_empty() {
        let lines: Vec<String> = problems.iter().map(|p| format!("  {p}")).collect();
        (console.err)(&format!(
            "\nThe measurement changed, not just the result:\n{}",
            lines.join("\n")
        ));
        return Ok(2);
    }
    let truth = member(&base, "groundTruth")?;
    if truthy(truth) {
        let hash = member(truth, "judgmentsHash")?;
        if !is_text(hash, &result.judgments_hash) {
            (console.err)(&format!(
                "\nBaseline was recorded against different judgments ({} vs {}). Re-record deliberately.",
                shown(hash)?,
                result.judgments_hash
            ));
            return Ok(2);
        }
    }

    let mut missing = Vec::new();
    for (family, m) in &result.families {
        static UNDEFINED: Value = Value::Undefined;
        static METHOD: LazyLock<Value> = LazyLock::new(|| Value::Object(Object::new()));
        let all = member(&base, "families")?;
        let b = match all {
            Value::Object(o) => o.get(*family).unwrap_or(&UNDEFINED),
            // A text has a `split` of its own, without a metric in it.
            Value::String(_) if *family == "split" => &METHOD,
            _ => &UNDEFINED,
        };
        if !truthy(b) {
            failures.push(format!("family \"{family}\" is missing from the baseline"));
            continue;
        }
        for ((key, label), measured) in METRICS.iter().zip(m.metrics) {
            let Some(recorded) = member(b, key)?.as_number() else {
                missing.push(format!(
                    "{family}/{label} (measured {}, nothing recorded)",
                    fixed4(measured)
                ));
                continue;
            };
            let delta = measured - recorded;
            if delta < -TOLERANCE {
                failures.push(format!(
                    "{family}/{label} {} -> {} ({})",
                    fixed4(recorded),
                    fixed4(measured),
                    fixed4(delta)
                ));
            }
        }
        match member(b, "zeroHitQueries")?.as_number() {
            None => missing.push(format!(
                "{family}/zero-hit (measured {}, nothing recorded)",
                m.zero_hit
            )),
            Some(recorded) if m.zero_hit as f64 > recorded => failures.push(format!(
                "{family}/zero-hit {} -> {}",
                number_to_string(recorded),
                m.zero_hit
            )),
            Some(_) => {}
        }
    }

    if !missing.is_empty() {
        let fatal = flag("--fail-on-missing-metric");
        let how = if fatal {
            "failing, as --fail-on-missing-metric requires"
        } else {
            "NOT GATED (pass --fail-on-missing-metric to make this fatal)"
        };
        let lines: Vec<String> = missing.iter().map(|m| format!("  {m}")).collect();
        if fatal {
            failures.extend(
                missing
                    .iter()
                    .map(|m| format!("{m}: no baseline number to compare against")),
            );
        }
        (console.err)(&format!(
            "\n{} metric(s) missing from the baseline — {how}:\n{}",
            missing.len(),
            lines.join("\n")
        ));
    }
    if !failures.is_empty() {
        let lines: Vec<String> = failures.iter().map(|f| format!("  {f}")).collect();
        (console.err)(&format!(
            "\nRetrieval quality regressed:\n{}",
            lines.join("\n")
        ));
        return Ok(1);
    }
    (console.out)(&format!(
        "\nNo regression against the baseline (tolerance {}).",
        number_to_string(TOLERANCE)
    ));
    Ok(0)
}

fn record(
    root: &str,
    cwd: &str,
    places: &Places,
    result: &Measured,
    out: &mut dyn FnMut(&str),
) -> Result<u8, String> {
    for (file, value) in [
        (&places.baseline, baseline_of(result)),
        (&places.queries, pins_of(result)),
    ] {
        let text = stringify_pretty(&value, "  ").map_err(|e| thrown(&e))? + "\n";
        fs::write(file, text).map_err(|e| fs_error(&e, "open", file))?;
    }
    let relative = |file: &str| path::relative(root, file, || cwd.to_owned());
    out(&format!(
        "\nBaseline written to {}",
        relative(&places.baseline)
    ));
    out(&format!(
        "Query pins written to {}",
        relative(&places.queries)
    ));
    Ok(0)
}

/// The command line. `root` is the checkout.
pub fn main(
    argv: &[String],
    env: &Env,
    root: &str,
    cwd: &str,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
) -> u8 {
    let benchmarks = path::join(&[root, "benchmarks"]);
    let places = Places {
        corpus: path::join(&[&benchmarks, "corpus", CORPUS_NAME]),
        baseline: path::join(&[&benchmarks, "retrieval-baseline.json"]),
        queries: path::join(&[&benchmarks, "retrieval-queries.json"]),
    };
    let flag = |name: &str| argv.iter().any(|a| a == name);
    let ran = measure(&places, env, err).and_then(|result| {
        report(root, cwd, &result, &places, out);
        if flag("--record") {
            return Ok(record(root, cwd, &places, &result, out)?);
        }
        if flag("--check") {
            let mut console = Console { out, err };
            return Ok(check(argv, root, cwd, &places, &result, &mut console)?);
        }
        Ok(0)
    });
    match ran {
        Ok(code) | Err(Stop::Exit(code)) => code,
        Err(Stop::Thrown(message)) => {
            err(&uncaught(&message));
            1
        }
    }
}

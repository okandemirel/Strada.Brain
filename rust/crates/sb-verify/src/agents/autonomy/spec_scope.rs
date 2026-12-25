//! `agents/autonomy/spec-scope.ts`: the design document's schedule of elements, read row by row
//! and searched for in the delivered source.

use std::collections::{HashMap, HashSet};

pub use sb_codeintel::agents::autonomy::csharp_source::strip_cs_comments;
use sb_js::dir::read_dir_sorted;
use sb_js::{DepthGuard, JsError, JsString, Regex, len16, to_lower_case, to_upper_case, trim};

use crate::re::{Pattern, group};
use crate::text::{exists, join, read_utf8, split_lines};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledElement {
    /// When the element arrives, as the schedule table writes it, e.g. "Cave 38".
    pub unlock: String,
    /// Element name as the spec spells it.
    pub name: String,
}

/// Strip formatting from a spec element name for code search.
pub fn element_code_tokens(name: &str) -> Result<Vec<String>, JsError> {
    let mut tokens: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |token: String| {
        if seen.insert(token.clone()) {
            tokens.push(token);
        }
    };
    // A PARENTHETICAL IS AN ANNOTATION, not part of the name.
    let mut spellings = vec![name.to_owned()];
    let without_notes = re!(r"\s*\([^)]*\)\s*", "g").replace(name, " ")?;
    let without_notes = trim(&without_notes).to_owned();
    if !without_notes.is_empty() && without_notes != name {
        spellings.push(without_notes);
    }
    for spelling in spellings {
        // What is left of a word is ASCII, so it splits at JavaScript whitespace.
        let spaced = re!(r"[^\w\s]", "g").replace(&spelling, " ")?;
        let words: Vec<&str> = spaced
            .split(sb_js::is_js_space)
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() {
            continue;
        }
        let pascal_of = |words: &[&str]| -> String {
            words
                .iter()
                .map(|w| {
                    let (first, rest) = w.split_at_checked(1).unwrap_or((w, ""));
                    to_upper_case(first) + &to_lower_case(rest)
                })
                .collect()
        };
        add(pascal_of(&words));
        add(to_lower_case(&words.concat()));
        // Common compound splits the code might choose instead.
        if words.len() > 1 {
            add(pascal_of(words.get(..2).unwrap_or_default()));
        }
    }
    Ok(tokens)
}

/// Second-cell text that names a person or a role rather than a game element.
fn not_an_element() -> Pattern {
    re!(
        r"\((?:producer|designer|artist|engineer|programmer|lead|qa|pm|owner|manager)\b|\b(?:producer|designer|artist|engineer|programmer|lead|qa|manager)\s*$",
        "i"
    )
}

/// A header cell naming WHEN an element arrives, and one naming WHAT arrives.
fn unlock_header() -> Pattern {
    re!(
        r"^(?:unlock(?:s|ed)?(?:\s+at)?|introduced(?:\s+at)?|levels?|stage|arrives?|from|when)$",
        "i"
    )
}

fn element_header() -> Pattern {
    re!(
        r"^(?:elements?|features?|mechanics?|items?|obstacles?|content|name)$",
        "i"
    )
}

/// An arrival id in a schedule's first cell: "47", "Ch33", "37-39", "Cave 47".
fn unlock_cell() -> Pattern {
    re!(
        r"^(?:[A-Za-z][A-Za-z ]{0,9}\s*)?\d{1,4}(?:[.-]\d{1,4})?$",
        ""
    )
}

fn pipe_row() -> Pattern {
    re!(r"^\s*\|", "")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TableKind {
    Schedule,
    Other,
    Unknown,
}

/// What the header over a pipe table says it is.
fn pipe_table_kind(header: &str) -> Result<TableKind, JsError> {
    // A header cell that, WHOLE, names a record about the document or the work, or a control
    // list.
    let admin = re!(
        r"^(?:(?:change|release|due|start|end)\s+)?(?:version|revision|date|change(?:log)?|author|reviewer|status|owner|assignee|task|deliverable|deadline|due|estimate|milestone|sprint|priority|risk|cost|price|budget|control|key|button|input|action|binding|gesture|shortcut|goal|focus|note|sürüm|tarih|değişiklik|yazar|görev|teslim|hafta|tuş|kontrol)s?(?:\s+(?:date|notes?|list|log))?$",
        "iu"
    );
    // A first column that makes the table a history or a plan of the work.
    let record = re!(
        r"^(?:version|revision|date|change(?:log)?|milestone|sprint|sürüm|tarih)$",
        "iu"
    );
    // A period of the game or of the plan.
    let period = re!(r"^(?:week|phase|hafta)$", "iu");
    // Beside a period, a column of prose about the work.
    let describes = re!(
        r"^(?:description|summary|details|activity|activities|work|output|açıklama)$",
        "iu"
    );

    let inner = re!(r"^\s*\||\|\s*$", "g").replace(header, "")?;
    let mut cells = Vec::new();
    for cell in inner.split('|') {
        let plain = re!(r"[*_`]", "g").replace(cell, "")?;
        cells.push(trim(&plain).to_owned());
    }
    let first = cells.first().map_or("", String::as_str);
    let second = cells.get(1).map_or("", String::as_str);
    if unlock_header().test(first)?
        || element_header().test(second)?
        || unlock_header().test(second)?
    {
        return Ok(TableKind::Schedule);
    }
    if record.test(first)? || admin.test(second)? {
        return Ok(TableKind::Other);
    }
    if !period.test(first)? {
        return Ok(TableKind::Unknown);
    }
    Ok(if describes.test(second)? {
        TableKind::Other
    } else {
        TableKind::Schedule
    })
}

/// Do the rows of the table around line `at` read as a history of changes?
fn records_changes(lines: &[&str], at: usize) -> Result<bool, JsError> {
    let note = re!(
        r"\|\s*(?:added|removed|cut|changed|updated|fixed|revised|renamed|moved|reworked|rewrote|dropped|clarified|initial|first (?:draft|version)|new draft)\b|(?:eklendi|çıkarıldı|kaldırıldı|güncellendi|değiştirildi|düzeltildi)\s*\||\|\s*(?:\d{4}-\d{2}-\d{2}|\d{1,2}[./]\d{1,2}[./]\d{2,4})\s*\|",
        "iu"
    );
    let row = |i: usize| lines.get(i).map_or(Ok(false), |l| pipe_row().test(l));
    let mut from = at;
    while from > 0 && row(from - 1)? {
        from -= 1;
    }
    let mut i = from;
    while row(i)? {
        if lines.get(i).map_or(Ok(false), |l| note.test(l))? {
            return Ok(true);
        }
        i += 1;
    }
    Ok(false)
}

/// Blank lines a converter may leave between two rows of one table.
const MAX_ROW_SEPARATORS: usize = 3;

/// The lines of a document with the marks a converter leaves around them taken off.
fn bare_lines(text: &str) -> Result<Vec<String>, JsError> {
    let marks = re!(r"^[\s•\t|-]+|[\s|]+$", "g");
    split_lines(text)
        .into_iter()
        .map(|l| marks.replace(l, ""))
        .collect()
}

/// The elements of a list, one per lower-cased name, the first kept.
#[derive(Default)]
struct Found {
    elements: Vec<ScheduledElement>,
    seen: HashSet<String>,
}

impl Found {
    fn add(&mut self, element: ScheduledElement) {
        if self.seen.insert(to_lower_case(&element.name)) {
            self.elements.push(element);
        }
    }
}

/// A schedule table that lost its pipes: one cell per LINE. `partial` is set when a table parsed
/// here stopped before its last row.
pub fn extract_flattened_schedule(
    doc_text: &str,
    mut partial: Option<&mut bool>,
) -> Result<Vec<ScheduledElement>, JsError> {
    let mut found = Found::default();
    // TAB-SEPARATED ROWS are the other converter shape: split them into cells first.
    let mut lines = Vec::new();
    for line in bare_lines(doc_text)? {
        let cells: Vec<String> = line.split('\t').map(|c| trim(c).to_owned()).collect();
        if cells.len() >= 2 && cells.iter().filter(|c| !c.is_empty()).count() >= 2 {
            lines.extend(cells);
        } else {
            lines.push(line);
        }
    }
    let ends_sentence = re!(r"[.;:!?]$", "");
    let short = |cell: &str| -> Result<bool, JsError> {
        Ok(!cell.is_empty() && len16(cell) <= 30 && !ends_sentence.test(cell)?)
    };
    let text_at = |list: &[String], i: usize| list.get(i).map_or(String::new(), Clone::clone);
    let any_unlock = |list: &[String], from: usize| -> Result<bool, JsError> {
        for cell in list.iter().skip(from) {
            if unlock_cell().test(cell)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let spaced_cells: Vec<String> = lines
        .iter()
        .filter(|cell| !trim(cell).is_empty())
        .cloned()
        .collect();
    for at in 0..lines.len() {
        if !unlock_header().test(&text_at(&lines, at))? {
            continue;
        }
        // BLANK-SEPARATED CELLS: blanks are dropped only where that is the shape.
        let spaced = text_at(&lines, at + 1).is_empty() && !text_at(&lines, at + 2).is_empty();
        let cells = if spaced { &spaced_cells } else { &lines };
        let here = if spaced {
            lines
                .iter()
                .take(at)
                .filter(|cell| !trim(cell).is_empty())
                .count()
        } else {
            at
        };
        // THE HEADER BLOCK may begin BEFORE the arrival column.
        let mut first = here;
        while first > 0 {
            let above = text_at(cells, first - 1);
            if !short(&above)? || unlock_cell().test(&above)? || here - first >= 7 {
                break;
            }
            first -= 1;
        }
        let window = cells.get(first..).unwrap_or_default();
        // THE WIDTH IS WHAT MAKES THE ROWS LINE UP: the narrowest that parses a row wins.
        for width in 2..=8 {
            let Some(header) = window.get(..width) else {
                break;
            };
            let mut all_short = true;
            for cell in header {
                if !short(cell)? {
                    all_short = false;
                    break;
                }
            }
            if !all_short {
                break;
            }
            let mut name_at = None;
            let mut unlock_at = None;
            for (i, cell) in header.iter().enumerate() {
                if name_at.is_none() && element_header().test(cell)? {
                    name_at = Some(i);
                }
                if unlock_at.is_none() && unlock_header().test(cell)? {
                    unlock_at = Some(i);
                }
            }
            let (Some(name_at), Some(unlock_at)) = (name_at, unlock_at) else {
                continue;
            };
            let mut rows = Vec::new();
            let mut row = width;
            while row + width <= window.len() {
                let block = |row: usize| window.get(row..row + width).unwrap_or_default();
                // BLANK LINES BETWEEN ROWS are separators, not the end of the table.
                let mut skipped = 0;
                while block(row).first().is_some_and(String::is_empty)
                    && skipped < MAX_ROW_SEPARATORS
                    && row + width < window.len()
                {
                    row += 1;
                    skipped += 1;
                }
                let cell = |i: usize| block(row).get(i).map_or("", String::as_str);
                if !unlock_cell().test(cell(unlock_at))? {
                    // STOPPED SHORT, and there is more table below.
                    if !rows.is_empty()
                        && any_unlock(window, row)?
                        && let Some(out) = partial.as_deref_mut()
                    {
                        *out = true;
                    }
                    break;
                }
                let name = trim(cell(name_at));
                if !name.is_empty() && len16(name) <= 60 && !not_an_element().test(name)? {
                    rows.push(ScheduledElement {
                        unlock: cell(unlock_at).to_owned(),
                        name: name.to_owned(),
                    });
                }
                row += width;
            }
            if rows.is_empty() {
                continue;
            }
            // A TRAILING ROW THE WIDTH DOES NOT COMPLETE is a row this reader did not read.
            let consumed = width + rows.len() * width;
            if let Some(out) = partial.as_deref_mut()
                && any_unlock(window, consumed)?
            {
                *out = true;
            }
            for element in rows {
                found.add(element);
            }
            break;
        }
    }
    Ok(found.elements)
}

/// Does the document LOOK like it holds a schedule table, whether or not its rows parse?
pub fn schedule_looks_present(doc_text: &str) -> Result<bool, JsError> {
    let lines = bare_lines(doc_text)?;
    for (i, line) in lines.iter().enumerate() {
        if !unlock_header().test(line)? {
            continue;
        }
        let near = lines
            .get(i.saturating_sub(7)..lines.len().min(i + 8))
            .unwrap_or_default();
        for l in near {
            if element_header().test(l)? {
                return Ok(true);
            }
        }
    }
    // A header ROW on one line, whatever separates its cells.
    for line in split_lines(doc_text) {
        let cells: Vec<&str> = line
            .split(['|', '\t'])
            .map(trim)
            .filter(|c| !c.is_empty())
            .collect();
        if cells.len() < 2 {
            continue;
        }
        let mut unlock = false;
        for c in &cells {
            if unlock_header().test(c)? {
                unlock = true;
                break;
            }
        }
        if !unlock {
            continue;
        }
        for c in &cells {
            if element_header().test(c)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Parse a table listing when each feature arrives out of a design document.
pub fn extract_scheduled_elements(
    doc_text: &str,
    partial: Option<&mut bool>,
) -> Result<Vec<ScheduledElement>, JsError> {
    let separator = re!(r"^\s*\|[\s:|-]*-[\s:|-]*$", "");
    // A version ("v0.2") or a plan's period ("Week 1") is not when an element arrives.
    let not_an_arrival = re!(
        r"^(?:v\s?\d|(?:week|sprint|version|ver|rev|phase|hafta)\b)",
        "i"
    );
    // "1.0" is a version in a change history and a world and level anywhere else.
    let dotted = re!(r"^\d+\.\d", "");
    // Any arrival id in the first cell.
    let row = re!(
        r"^\s*\|\s*((?:[A-Za-z][A-Za-z ]{0,9}\s*)?\d{1,4}(?:[.-]\d{1,4})?)\s*\|\s*([^|]+?)\s*\|",
        ""
    );
    let mut found = Found::default();
    let lines: Vec<&str> = doc_text.split('\n').collect();
    let mut table = TableKind::Unknown;
    for (i, line) in lines.iter().enumerate() {
        if !pipe_row().test(line)? {
            table = TableKind::Unknown;
        } else if separator.test(lines.get(i + 1).copied().unwrap_or(""))? {
            table = pipe_table_kind(line)?;
        }
        let Some(m) = row.exec(line)? else { continue };
        if table == TableKind::Other {
            continue;
        }
        let unlock = group(&m, 1).unwrap_or_default();
        if table == TableKind::Unknown
            && (not_an_arrival.test(&unlock)?
                || (dotted.test(&unlock)? && records_changes(&lines, i)?))
        {
            continue;
        }
        let name = trim(&group(&m, 2).unwrap_or_default()).to_owned();
        // A header row repeated inside the table names a column, not an element.
        if name.is_empty() || unlock_header().test(&name)? || element_header().test(&name)? {
            continue;
        }
        // A table of PEOPLE is not a table of game elements.
        if not_an_element().test(&name)? {
            continue;
        }
        found.add(ScheduledElement { unlock, name });
    }
    // …and the same table with its pipes stripped by a document converter.
    for element in extract_flattened_schedule(doc_text, partial)? {
        found.add(element);
    }
    Ok(found.elements)
}

/// `readdirSync(dir)`, and nothing where it throws.
fn safe_readdir(dir: &str) -> Vec<String> {
    read_dir_sorted(dir).map_or_else(
        |_| Vec::new(),
        |entries| entries.into_iter().map(|e| e.name).collect(),
    )
}

/// The largest markdown file under `dir`, kept in `best`. A level Node has no stack for is one
/// the original's `try` around it skips.
fn walk_docs(dir: &str, depth: &mut DepthGuard, best: &mut Option<(String, u64)>) {
    if !exists(dir) {
        return;
    }
    for entry in safe_readdir(dir) {
        let path = join(&[dir, &entry]);
        let Ok(st) = std::fs::metadata(&path) else {
            continue;
        };
        if st.is_dir() {
            let _ = depth.enter(|depth| walk_docs(&path, depth, best));
        } else if re!(r"\.md$", "i").test(&entry).unwrap_or(false)
            && best.as_ref().is_none_or(|(_, size)| st.len() > *size)
        {
            *best = Some((path, st.len()));
        }
    }
}

/// Find the likeliest design-doc file inside the project (largest docs markdown).
pub fn find_design_doc(project_path: &str) -> Result<Option<String>, JsError> {
    let mut best = None;
    walk_docs(
        &join(&[project_path, "docs"]),
        &mut DepthGuard::new(10_000),
        &mut best,
    );
    if let Some((path, _)) = best {
        return Ok(Some(path));
    }
    // Fall back to a single top-level GDD-style markdown beside the project root.
    let gdd = re!(r"gdd|design.*doc", "i");
    let markdown = re!(r"\.md$", "i");
    for entry in safe_readdir(project_path) {
        if gdd.test(&entry)? && markdown.test(&entry)? {
            return Ok(Some(join(&[project_path, &entry])));
        }
    }
    Ok(None)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpecCoverageReport {
    pub scheduled: usize,
    pub missing: Vec<ScheduledElement>,
    pub gdd_path: Option<String>,
    /// The document holds a schedule table and not a single row of it parsed.
    pub schedule_unreadable: bool,
    /// A schedule table was parsed but the reader stopped before its last row.
    pub schedule_partial: bool,
    /// The code walk stopped on its budget.
    pub corpus_partial: bool,
}

/// `listFiles` and `readFile` of a caller.
pub type ListFiles<'a> = &'a dyn Fn(&str) -> Vec<String>;
pub type ReadFile<'a> = &'a dyn Fn(&str) -> std::io::Result<String>;

/// Which spec-scheduled elements have NO implementation signal in Assets code?
pub fn assess_spec_scope(
    project_path: &str,
    gdd_path: Option<&str>,
    list_files: Option<ListFiles<'_>>,
    read_file: Option<ReadFile<'_>>,
) -> Result<SpecCoverageReport, JsError> {
    let doc = match gdd_path {
        Some(path) => Some(path.to_owned()),
        None => find_design_doc(project_path)?,
    };
    let Some(doc) = doc.filter(|d| !d.is_empty() && exists(d)) else {
        return Ok(SpecCoverageReport::default());
    };
    let text = match read_file {
        Some(read) => read(&doc),
        None => read_utf8(&doc),
    };
    let Ok(text) = text else {
        return Ok(SpecCoverageReport {
            gdd_path: Some(doc),
            ..SpecCoverageReport::default()
        });
    };
    assess_spec_scope_of_text(project_path, &text, Some(&doc), list_files, read_file)
}

/// The same check against a document the caller already holds. `doc` is what the report names as
/// the document: its path, or `None` for text alone.
pub fn assess_spec_scope_of_text(
    project_path: &str,
    text: &str,
    doc: Option<&str>,
    list_files: Option<ListFiles<'_>>,
    read_file: Option<ReadFile<'_>>,
) -> Result<SpecCoverageReport, JsError> {
    let mut partial = false;
    let elements = extract_scheduled_elements(text, Some(&mut partial))?;
    let gdd_path = doc.map(str::to_owned);
    if elements.is_empty() {
        return Ok(SpecCoverageReport {
            gdd_path,
            schedule_unreadable: schedule_looks_present(text)?,
            ..SpecCoverageReport::default()
        });
    }

    let assets_root = join(&[project_path, "Assets"]);
    let (walked, truncated) = match list_files {
        Some(list) => (list(&assets_root), false),
        None => walk_cs(&assets_root)?,
    };
    let mut sources = Vec::new();
    for f in walked.iter().filter(|f| f.ends_with(".cs")) {
        let source = match read_file {
            Some(read) => read(f),
            None => read_utf8(f),
        };
        // Comments are not an implementation.
        let stripped = source.ok().and_then(|source| {
            let units: Vec<u16> = source.encode_utf16().collect();
            strip_cs_comments(&units, false).ok()
        });
        sources.push(stripped.map_or_else(String::new, |s: JsString| s.to_string_lossy()));
    }
    let raw_corpus = sources.join("\n");
    let corpus = to_lower_case(&raw_corpus);

    // A TOKEN TWO ELEMENTS SHARE PROVES NEITHER.
    let mut tokens_for = HashMap::new();
    let mut order = Vec::new();
    for element in &elements {
        if tokens_for
            .insert(element.name.as_str(), element_code_tokens(&element.name)?)
            .is_none()
        {
            order.push(element.name.as_str());
        }
    }
    let mut times_used: HashMap<String, usize> = HashMap::new();
    for name in order {
        let lowered: HashSet<String> = tokens_for
            .get(name)
            .into_iter()
            .flatten()
            .map(|t| to_lower_case(t))
            .collect();
        for token in lowered {
            *times_used.entry(token).or_insert(0) += 1;
        }
    }
    let special = re!(r"[.*+?^${}()|[\]\\]", "g");
    let as_identifier = |needle: &str, text: &str| -> Result<bool, JsError> {
        let escaped = special.replace(needle, "\\$&")?;
        Regex::new(&format!("(?<![A-Za-z0-9_]){escaped}(?![A-Za-z0-9_])"), "")?.test(text)
    };
    let present = |token: &str, whole_only: bool| -> Result<bool, JsError> {
        let needle = to_lower_case(token);
        // One or two letters are searched as the spec's own capitalised spelling, whole.
        if len16(&needle) < 3 {
            return Ok(token != needle && as_identifier(token, &raw_corpus)?);
        }
        if len16(&needle) >= 5 && !whole_only {
            return Ok(corpus.contains(&needle));
        }
        as_identifier(&needle, &corpus)
    };
    let any = |tokens: &[&String], whole_only: bool| -> Result<bool, JsError> {
        for token in tokens {
            if present(token, whole_only)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut missing = Vec::new();
    for element in &elements {
        let tokens: Vec<&String> = tokens_for
            .get(element.name.as_str())
            .into_iter()
            .flatten()
            .collect();
        let own: Vec<&String> = tokens
            .iter()
            .copied()
            .filter(|t| times_used.get(&to_lower_case(t)).copied().unwrap_or(0) == 1)
            .collect();
        // Every spelling shared: it counts only as a whole identifier.
        let found = if own.is_empty() {
            any(&tokens, true)?
        } else {
            any(&own, false)?
        };
        if !found {
            missing.push(element.clone());
        }
    }
    Ok(SpecCoverageReport {
        scheduled: elements.len(),
        missing,
        gdd_path,
        schedule_unreadable: false,
        schedule_partial: partial,
        corpus_partial: truncated,
    })
}

/// How many .cs files, and directory entries, the spec-scope walk reads before it stops.
pub const SPEC_SCOPE_CS_BUDGET: usize = 20_000;
pub const SPEC_SCOPE_VISIT_CAP: usize = 120_000;

/// Every .cs under `root`, bounded; the flag says the corpus is partial.
fn walk_cs(root: &str) -> Result<(Vec<String>, bool), JsError> {
    let source = re!(r"\.cs$", "i");
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    let mut visited = 0;
    while out.len() < SPEC_SCOPE_CS_BUDGET && visited < SPEC_SCOPE_VISIT_CAP {
        let Some(dir) = stack.pop() else { break };
        for entry in safe_readdir(&dir) {
            visited += 1;
            let path = join(&[&dir, &entry]);
            let Ok(st) = std::fs::metadata(&path) else {
                continue;
            };
            if st.is_dir() {
                stack.push(path);
            } else if source.test(&entry)? {
                out.push(path);
            }
        }
    }
    Ok((out, !stack.is_empty()))
}

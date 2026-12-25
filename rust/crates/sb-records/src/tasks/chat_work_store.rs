//! `tasks/chat-work-store.ts`: what the chat confirmation remembers, in the task database.
//!
//! Every method is one job on the database thread and no call is a yield point.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::json::{self, Object, Value};
use sb_js::number::number_to_string;
use sb_sqlite::{Connection, Db, Handle};
use sb_verify::agents::write_judge::{Ledger, TrustKind};

use crate::store_error::{StoreError, type_error};
use crate::stored::{filled_json, json_source, truthy};
use crate::transaction::transaction;

type Result<T> = std::result::Result<T, StoreError>;

const SCHEMA: &str = include_str!("chat_work_store.sql");

/// Whose task continues which lineage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lineage {
    pub root: String,
    pub sender: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedState {
    Open,
    Refused,
    Unanswered,
}

impl ClosedState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Refused => "refused",
            Self::Unanswered => "unanswered",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatLineage {
    /// Set from the moment a question goes out until a yes clears it.
    pub closed: Option<String>,
    pub ledger: Ledger,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrustRow {
    pub project: String,
    pub kind: String,
    pub streak: f64,
}

fn kind_name(kind: TrustKind) -> &'static str {
    match kind {
        TrustKind::UnkeptDelete => "file delete(s) with no kept copy",
        TrustKind::UnkeptOverwrite => "overwrite(s) with no kept copy",
        TrustKind::LargeChange => "file(s) of a large change",
    }
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn column(row: &Object, name: &str) -> String {
    row.get(name)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn number(row: &Object, name: &str) -> f64 {
    row.get(name).and_then(Value::as_number).unwrap_or(0.0)
}

fn run(c: &Connection, sql: &str, params: &[Value]) -> Result<()> {
    sb_sqlite::run(c, sql, params)?;
    Ok(())
}

// ─── The stored ledger ────────────────────────────────────────────────────────

fn empty_ledger_object() -> Object {
    let mut out = Object::new();
    for key in ["changed", "deleted", "created"] {
        out.insert(key, Value::Array(Vec::new()));
    }
    out.insert("own", Value::Object(Object::new()));
    out.insert("windows", 0.0);
    out.insert("trusted", Value::Object(Object::new()));
    out
}

/// `{ ...emptyLedger(), ...JSON.parse(stored) }`, or the empty ledger.
fn stored_ledger(row: Option<&Object>) -> Result<Object> {
    let mut out = empty_ledger_object();
    let Some(stored) = row.and_then(|row| filled_json(row, "ledger")) else {
        return Ok(out);
    };
    match &mut json::parse(&stored)? {
        Value::Object(object) => {
            for (key, value) in object.iter() {
                out.insert(key.clone(), value.clone());
            }
        }
        // A spread array or string gives its indices.
        Value::Array(items) => {
            for (i, item) in std::mem::take(items).into_iter().enumerate() {
                out.insert(i.to_string().as_str(), item);
            }
        }
        Value::String(s) => {
            for (i, unit) in s.units().iter().enumerate() {
                out.insert(
                    i.to_string().as_str(),
                    Value::String(sb_js::JsString::from_units(vec![*unit])),
                );
            }
        }
        _ => {}
    }
    Ok(out)
}

fn names(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.to_string_lossy())
        .collect()
}

fn typed_ledger(stored: &Object) -> Ledger {
    let entries = |key: &str| stored.get(key).and_then(Value::as_object);
    Ledger {
        changed: names(stored.get("changed")),
        deleted: names(stored.get("deleted")),
        created: names(stored.get("created")),
        own: entries("own")
            .map(|own| {
                own.iter()
                    .filter_map(|(path, hash)| {
                        Some((path.to_string_lossy(), hash.as_str()?.to_string_lossy()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        windows: stored
            .get("windows")
            .and_then(Value::as_number)
            .map_or(0, |n| n as usize),
        trusted: entries("trusted")
            .map(|trusted| {
                trusted
                    .iter()
                    .filter_map(|(kind, count)| {
                        let kind = TrustKind::parse(&kind.to_string_lossy())?;
                        Some((kind, count.as_number()? as usize))
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Writes what `change` altered into the stored object; what it left alone stays as stored.
fn write_back(stored: &mut Object, before: &Ledger, after: &Ledger) {
    let list = |items: &[String]| Value::Array(items.iter().map(|s| text(s)).collect());
    for (key, old, new) in [
        ("changed", &before.changed, &after.changed),
        ("deleted", &before.deleted, &after.deleted),
        ("created", &before.created, &after.created),
    ] {
        if old != new {
            stored.insert(key, list(new));
        }
    }
    if before.own != after.own {
        let mut own = Object::new();
        for (path, hash) in &after.own {
            own.insert(path.as_str(), hash.as_str());
        }
        stored.insert("own", Value::Object(own));
    }
    if before.windows != after.windows {
        stored.insert("windows", after.windows as f64);
    }
    if before.trusted != after.trusted {
        let mut trusted = stored
            .get("trusted")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (kind, _) in &before.trusted {
            if after.trusted.iter().all(|(k, _)| k != kind) {
                trusted.remove(kind.as_str());
            }
        }
        for (kind, count) in &after.trusted {
            trusted.insert(kind.as_str(), *count as f64);
        }
        stored.insert("trusted", Value::Object(trusted));
    }
}

const READ_LINEAGE: &str = "SELECT closed, ledger FROM chat_lineage WHERE root = ?";

fn forget_on(c: &Connection, project: &str, person: &str, kind: &str) -> Result<()> {
    let params = [text(project), text(person), text(kind)];
    run(
        c,
        "DELETE FROM chat_trust WHERE project = ? AND person = ? AND kind = ?",
        &params,
    )?;
    run(
        c,
        "DELETE FROM chat_trust_path WHERE project = ? AND person = ? AND kind = ?",
        &params,
    )?;
    // A yes still waiting for its task to end was given before this, so it no longer counts.
    run(
        c,
        "DELETE FROM chat_task_use WHERE project = ? AND person = ? AND kind = ? AND yes = 1",
        &params,
    )
}

fn keep_paths_on(
    c: &Connection,
    project: &str,
    person: &str,
    kind: &str,
    paths: &[String],
) -> Result<()> {
    let keep =
        "INSERT OR IGNORE INTO chat_trust_path (project, person, kind, path) VALUES (?, ?, ?, ?)";
    sb_sqlite::check(c, keep)?;
    transaction(c, || {
        for path in paths {
            run(
                c,
                keep,
                &[text(project), text(person), text(kind), text(path)],
            )?;
        }
        Ok(())
    })
}

/// Tasks of the same request that stopped without an outcome of their own.
fn earlier_attempts(c: &Connection, has_tasks: bool, task_id: &str) -> Result<Vec<String>> {
    if !has_tasks {
        return Ok(Vec::new());
    }
    let rows = sb_sqlite::all(
        c,
        "SELECT DISTINCT u.task_id AS id FROM chat_task_use u \
         JOIN chat_task other ON other.task_id = u.task_id JOIN chat_task mine ON mine.root = other.root \
         JOIN tasks t ON t.id = u.task_id \
         WHERE mine.task_id = ? AND u.task_id <> mine.task_id AND t.status IN ('blocked', 'failed')",
        &[text(task_id)],
    )?;
    Ok(rows.iter().map(|row| column(row, "id")).collect())
}

/// `JSON.parse(paths).length`; `NaN` where there is no such property.
fn stored_length(paths: Option<&Value>) -> Result<f64> {
    Ok(match &json::parse(&json_source(paths))? {
        Value::Array(items) => items.len() as f64,
        Value::String(s) => s.len() as f64,
        Value::Object(object) => object
            .get("length")
            .and_then(Value::as_number)
            .unwrap_or(f64::NAN),
        Value::Null => {
            return Err(type_error(
                "Cannot read properties of null (reading 'length')",
            ));
        }
        _ => f64::NAN,
    })
}

fn settle_on(
    c: &Connection,
    has_tasks: bool,
    task_id: &str,
    outcome: Outcome,
) -> Result<Option<String>> {
    let mut ids = vec![task_id.to_owned()];
    ids.extend(earlier_attempts(c, has_tasks, task_id)?);
    let mut uses = Vec::new();
    for id in &ids {
        uses.extend(sb_sqlite::all(
            c,
            "SELECT project, person, kind, yes, paths FROM chat_task_use WHERE task_id = ?",
            &[text(id)],
        )?);
        run(
            c,
            "DELETE FROM chat_task_use WHERE task_id = ?",
            &[text(id)],
        )?;
    }
    if uses.is_empty() {
        return Ok(None);
    }
    // In the order the kinds were first counted.
    let mut trusted: Vec<(TrustKind, f64)> = Vec::new();
    for used in &uses {
        let name = column(used, "kind");
        let Some(kind) = TrustKind::parse(&name) else {
            continue;
        };
        let (project, person) = (column(used, "project"), column(used, "person"));
        if outcome == Outcome::Failed {
            forget_on(c, &project, &person, &name)?;
            continue;
        }
        if used.get("yes").is_some_and(truthy) {
            run(
                c,
                "INSERT INTO chat_trust (project, person, kind, streak) VALUES (?, ?, ?, 1) \
                 ON CONFLICT(project, person, kind) DO UPDATE SET streak = streak + 1",
                &[text(&project), text(&person), text(&name)],
            )?;
        } else {
            let count = stored_length(used.get("paths"))?;
            match trusted.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, total)) => *total += count,
                None => trusted.push((kind, count)),
            }
        }
    }
    if trusted.is_empty() {
        return Ok(None);
    }
    let what: Vec<String> = trusted
        .iter()
        .map(|(kind, count)| format!("{} {}", number_to_string(*count), kind_name(*kind)))
        .collect();
    Ok(Some(format!(
        "Approved without asking, from your earlier yes answers: {}. (/autonomous trust)",
        what.join(", ")
    )))
}

pub struct ChatWorkStore {
    db: Db,
    connection: Handle,
    has_tasks: bool,
}

impl ChatWorkStore {
    /// Creates the tables that are missing on the connection it is handed.
    pub fn new(db: Db, connection: Handle) -> Result<Self> {
        let has_tasks = db.with(&connection, |c| {
            sb_sqlite::exec(c, SCHEMA)?;
            Ok(sb_sqlite::get(
                c,
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'tasks'",
                &[],
            )?
            .is_some())
        })?;
        Ok(ChatWorkStore {
            db,
            connection,
            has_tasks,
        })
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        self.db.with(&self.connection, move |c| Ok(job(c)))?
    }

    fn execute(&self, sql: &'static str, params: Vec<Value>) -> Result<()> {
        self.with(move |c| run(c, sql, &params))
    }

    fn first(&self, sql: &'static str, params: Vec<Value>) -> Result<Option<Object>> {
        self.with(move |c| Ok(sb_sqlite::get(c, sql, &params)?))
    }

    // ─── Lineage ──────────────────────────────────────────────────────────────

    pub fn is_task(&self, task_id: &str) -> Result<bool> {
        if !self.has_tasks {
            return Ok(false);
        }
        Ok(self
            .first("SELECT 1 FROM tasks WHERE id = ?", vec![text(task_id)])?
            .is_some())
    }

    /// `task_id` runs a chat request of `sender`. A task already in a lineage stays in it.
    pub fn note(&self, task_id: &str, sender: &str) -> Result<()> {
        self.execute(
            "INSERT OR IGNORE INTO chat_task (task_id, root, sender) VALUES (?, ?, ?)",
            vec![text(task_id), text(task_id), text(sender)],
        )
    }

    /// `task_id` continues `from_id`: a retry, a resume or a handed-off goal.
    pub fn inherit(&self, from_id: &str, task_id: &str) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO chat_task (task_id, root, sender) SELECT ?, root, sender FROM chat_task WHERE task_id = ?",
            vec![text(task_id), text(from_id)],
        )
    }

    /// `task_id` takes over the work of a lineage that may have no task row.
    pub fn join(&self, task_id: &str, lineage: &Lineage) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO chat_task (task_id, root, sender) VALUES (?, ?, ?)",
            vec![text(task_id), text(&lineage.root), text(&lineage.sender)],
        )
    }

    pub fn lineage_of(&self, task_id: &str) -> Result<Option<Lineage>> {
        let row = self.first(
            "SELECT root, sender FROM chat_task WHERE task_id = ?",
            vec![text(task_id)],
        )?;
        Ok(row.map(|row| Lineage {
            root: column(&row, "root"),
            sender: column(&row, "sender"),
        }))
    }

    pub fn read(&self, root: &str) -> Result<ChatLineage> {
        let row = self.first(READ_LINEAGE, vec![text(root)])?;
        let ledger = typed_ledger(&stored_ledger(row.as_ref())?);
        // A blob is there but is none of the states: the original hands on the bytes themselves,
        // which equal no text. It reads here as the empty string.
        let closed = row.as_ref().and_then(|row| match row.get("closed") {
            Some(Value::Object(_)) => Some(String::new()),
            _ => filled_json(row, "closed"),
        });
        Ok(ChatLineage { closed, ledger })
    }

    pub fn set_closed(&self, root: &str, closed: Option<ClosedState>) -> Result<()> {
        self.execute(
            "INSERT INTO chat_lineage (root, closed) VALUES (?, ?) ON CONFLICT(root) DO UPDATE SET closed = excluded.closed",
            vec![
                text(root),
                closed.map_or(Value::Null, |state| text(state.as_str())),
            ],
        )
    }

    /// Reads, changes and writes a lineage's ledger in one synchronous step.
    pub fn update(&self, root: &str, change: impl FnOnce(&mut Ledger)) -> Result<()> {
        let row = self.first(READ_LINEAGE, vec![text(root)])?;
        let mut stored = stored_ledger(row.as_ref())?;
        let before = typed_ledger(&stored);
        let mut after = before.clone();
        change(&mut after);
        write_back(&mut stored, &before, &after);
        let written = json::stringify(&Value::Object(stored))?;
        self.execute(
            "INSERT INTO chat_lineage (root, ledger) VALUES (?, ?) ON CONFLICT(root) DO UPDATE SET ledger = excluded.ledger",
            vec![text(root), Value::from(written)],
        )
    }

    // ─── Trust ────────────────────────────────────────────────────────────────

    pub fn streak(&self, project: &str, person: &str, kind: TrustKind) -> Result<f64> {
        let row = self.first(
            "SELECT streak FROM chat_trust WHERE project = ? AND person = ? AND kind = ?",
            vec![text(project), text(person), text(kind.as_str())],
        )?;
        Ok(row.map_or(0.0, |row| number(&row, "streak")))
    }

    pub fn forget(&self, project: &str, person: &str, kind: TrustKind) -> Result<()> {
        let (project, person) = (project.to_owned(), person.to_owned());
        self.with(move |c| forget_on(c, &project, &person, kind.as_str()))
    }

    /// A yes answer (`yes`) or an approval by trust (`use` in the original). The paths are kept
    /// from now; the use itself is held until the task ends.
    pub fn r#use(
        &self,
        task_id: Option<&str>,
        project: &str,
        person: &str,
        kind: TrustKind,
        yes: bool,
        paths: &[String],
    ) -> Result<()> {
        self.keep_paths(project, person, kind, paths)?;
        let Some(task_id) = task_id else {
            return Ok(());
        };
        let stored = Value::Array(paths.iter().map(|p| text(p)).collect());
        let params = vec![
            text(task_id),
            text(project),
            text(person),
            text(kind.as_str()),
            Value::Number(if yes { 1.0 } else { 0.0 }),
            Value::from(json::stringify(&stored)?),
        ];
        self.execute(
            "INSERT INTO chat_task_use (task_id, project, person, kind, yes, paths) VALUES (?, ?, ?, ?, ?, ?)",
            params,
        )
    }

    /// These files are changed under a yes or by trust: undoing one takes the kind back.
    pub fn keep_paths(
        &self,
        project: &str,
        person: &str,
        kind: TrustKind,
        paths: &[String],
    ) -> Result<()> {
        let (project, person) = (project.to_owned(), person.to_owned());
        let paths = paths.to_vec();
        self.with(move |c| keep_paths_on(c, &project, &person, kind.as_str(), &paths))
    }

    /// The task has ended. Returns the line for the final message about what trust approved.
    pub fn settle(&self, task_id: &str, outcome: Outcome) -> Result<Option<String>> {
        let task_id = task_id.to_owned();
        let has_tasks = self.has_tasks;
        self.with(move |c| settle_on(c, has_tasks, &task_id, outcome))
    }

    /// A change was undone in the change review: the kinds that approved it start again.
    pub fn forget_undone(&self, project: &str, paths: &[String]) -> Result<()> {
        let project = project.to_owned();
        let paths = paths.to_vec();
        self.with(move |c| {
            let find = "SELECT person, kind FROM chat_trust_path WHERE project = ? AND path = ?";
            sb_sqlite::check(c, find)?;
            for path in &paths {
                for row in sb_sqlite::all(c, find, &[text(&project), text(path)])? {
                    let (person, kind) = (column(&row, "person"), column(&row, "kind"));
                    forget_on(c, &project, &person, &kind)?;
                }
            }
            Ok(())
        })
    }

    pub fn trust_of(&self, person: &str) -> Result<Vec<TrustRow>> {
        let person = vec![text(person)];
        let rows = self.with(move |c| {
            Ok(sb_sqlite::all(
                c,
                "SELECT project, kind, streak FROM chat_trust WHERE person = ? ORDER BY project, kind",
                &person,
            )?)
        })?;
        Ok(rows
            .iter()
            .map(|row| TrustRow {
                project: column(row, "project"),
                kind: column(row, "kind"),
                streak: number(row, "streak"),
            })
            .collect())
    }

    pub fn reset_trust(&self, person: &str) -> Result<()> {
        let person = [text(person)];
        self.with(move |c| {
            for table in ["chat_trust", "chat_trust_path", "chat_task_use"] {
                run(c, &format!("DELETE FROM {table} WHERE person = ?"), &person)?;
            }
            Ok(())
        })
    }
}

thread_local! {
    static KEPT: RefCell<Option<Rc<ChatWorkStore>>> = const { RefCell::new(None) };
    static IN_MEMORY: RefCell<Option<Rc<ChatWorkStore>>> = const { RefCell::new(None) };
}

/// The task storage hands over its database; without one, memory only.
pub fn keep_chat_work_in(store: Rc<ChatWorkStore>) {
    KEPT.with_borrow_mut(|kept| *kept = Some(store));
}

pub fn release_chat_work(store: &Rc<ChatWorkStore>) {
    KEPT.with_borrow_mut(|kept| {
        if kept.as_ref().is_some_and(|k| Rc::ptr_eq(k, store)) {
            *kept = None;
        }
    });
}

/// The store of the task storage, or one in memory; `db` is where the latter is opened.
pub fn chat_work_store(db: &Db) -> Result<Rc<ChatWorkStore>> {
    if let Some(kept) = KEPT.with_borrow(Clone::clone) {
        return Ok(kept);
    }
    if let Some(store) = IN_MEMORY.with_borrow(Clone::clone) {
        return Ok(store);
    }
    let store = Rc::new(ChatWorkStore::new(db.clone(), db.open(":memory:")?)?);
    IN_MEMORY.with_borrow_mut(|memory| *memory = Some(Rc::clone(&store)));
    Ok(store)
}

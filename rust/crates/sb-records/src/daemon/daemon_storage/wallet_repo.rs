//! The wallet: pending reservations, the registry of live owners and the durable claim order.

use sb_js::json::Value;
use sb_sqlite::{Connection, DbError};

use super::schema::{columns_of, transaction};
use super::{
    DaemonStorage, DaemonStorageError, Result, number, optional_number, optional_text, or_null,
    text,
};

const UPSERT_RESERVATION: &str = "INSERT INTO budget_reservations (id, source, source_id, estimate_usd, charged_usd, owner_pid, created_at, last_activity_at, owner_generation, owner_host, claim_seq)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(id) DO UPDATE SET estimate_usd = excluded.estimate_usd, charged_usd = excluded.charged_usd, last_activity_at = excluded.last_activity_at";
const CHARGE_RESERVATION: &str =
    "UPDATE budget_reservations SET charged_usd = ?, last_activity_at = ? WHERE id = ?";
const DELETE_RESERVATION: &str = "DELETE FROM budget_reservations WHERE id = ?";
const ALL_RESERVATIONS: &str = "SELECT * FROM budget_reservations ORDER BY created_at ASC";
const TOUCH_OWNER: &str = "INSERT INTO budget_owners (owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at) VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT(owner_host, owner_pid) DO UPDATE SET
         owner_generation = excluded.owner_generation,
         heartbeat_at = excluded.heartbeat_at,
         registered_seq = excluded.registered_seq,
         -- A NEW incarnation stamps its own arrival; the same one KEEPS what
         -- it had, including not knowing (round 12 #2): COALESCE here gave a
         -- pre-migration row an arrival time it never had, which then read as
         -- a replacement of claims that were actually older than it.
         registered_at = CASE WHEN budget_owners.owner_generation = excluded.owner_generation
           THEN budget_owners.registered_at
           ELSE excluded.registered_at END";
const ALL_OWNERS: &str = "SELECT owner_pid, owner_generation, heartbeat_at, registered_at, registered_seq, owner_host FROM budget_owners";
const PRUNE_OWNERS: &str = "DELETE FROM budget_owners WHERE heartbeat_at < ?
         AND owner_pid NOT IN (SELECT owner_pid FROM budget_reservations WHERE reconciled_at IS NULL)";

/// Prepared by `initialize`.
pub(super) const STATEMENTS: [(&str, &str); 7] = [
    ("upsertReservation", UPSERT_RESERVATION),
    ("chargeReservation", CHARGE_RESERVATION),
    ("deleteReservation", DELETE_RESERVATION),
    ("allReservations", ALL_RESERVATIONS),
    ("touchOwner", TOUCH_OWNER),
    ("allOwners", ALL_OWNERS),
    ("pruneOwners", PRUNE_OWNERS),
];

const STAGE_OWNERS: &str = include_str!("owner_stage.sql");
const REBUILD_OWNERS: &str = include_str!("owner_rebuild.sql");

/// An in-flight reservation as it is recorded.
#[derive(Clone, Debug, Default)]
pub struct BudgetReservationUpsert {
    pub id: String,
    pub source: String,
    pub source_id: Option<String>,
    pub estimate_usd: f64,
    pub charged_usd: f64,
    pub owner_pid: f64,
    pub owner_generation: Option<String>,
    pub owner_host: Option<String>,
    pub created_at: f64,
    pub last_activity_at: Option<f64>,
}

/// A persisted reservation, recovered estimates included.
#[derive(Clone, Debug, PartialEq)]
pub struct BudgetReservation {
    pub id: String,
    pub source: String,
    pub source_id: Option<String>,
    pub estimate_usd: f64,
    pub charged_usd: f64,
    pub owner_host: Option<String>,
    pub claim_seq: Option<f64>,
    pub owner_pid: f64,
    pub owner_generation: Option<String>,
    pub created_at: f64,
    pub last_activity_at: Option<f64>,
    pub reconciled_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BudgetOwner {
    pub owner_pid: f64,
    pub owner_generation: String,
    pub heartbeat_at: f64,
    pub registered_at: Option<f64>,
    pub registered_seq: Option<f64>,
    /// Absent for this host.
    pub owner_host: Option<String>,
}

/// Copies owner rows into another table, keeping the destination's row when both name the same
/// (host, pid). Columns the source predates read as unrecorded.
fn merge_owner_rows(
    connection: &Connection,
    from: &str,
    into: &str,
) -> std::result::Result<(), DbError> {
    let columns = columns_of(connection, from)?;
    let host = if columns.contains("owner_host") {
        "COALESCE(owner_host, '')"
    } else {
        "''"
    };
    let kept = |name: &'static str| {
        if columns.contains(name) { name } else { "NULL" }
    };
    let (seq, at) = (kept("registered_seq"), kept("registered_at"));
    sb_sqlite::exec(
        connection,
        &format!(
            "
      INSERT OR IGNORE INTO {into} (owner_host, owner_pid, owner_generation, heartbeat_at, registered_seq, registered_at)
        SELECT {host}, owner_pid, owner_generation, heartbeat_at, {seq}, {at} FROM {from};
    "
        ),
    )
}

/// Gives `budget_owners` a (host, pid) primary key, keeping every row that exists anywhere,
/// including in what an earlier crashed attempt left behind: a leftover's rows are merged, and
/// the live row wins. The rows are staged in a TEMP table. Runs inside the budget migration's
/// transaction.
pub(super) fn reconcile_budget_owner_key(
    connection: &Connection,
) -> std::result::Result<(), DbError> {
    // Listed before the staging table exists, so the list is only residue.
    let leftovers: Vec<String> = sb_sqlite::all(
        connection,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'budget_owners=_%' ESCAPE '='",
        &[],
    )?
    .iter()
    .map(|row| text(row, "name"))
    .collect();
    let host_is_key = sb_sqlite::all(connection, "PRAGMA table_info(budget_owners)", &[])?
        .iter()
        .any(|column| text(column, "name") == "owner_host" && number(column, "pk") > 0.0);
    let drop = |table: &str| sb_sqlite::exec(connection, &format!("DROP TABLE {table}"));

    if host_is_key {
        // A leftover can still hold rows this table does not.
        for leftover in &leftovers {
            merge_owner_rows(connection, leftover, "budget_owners")?;
            drop(leftover)?;
        }
        return Ok(());
    }

    sb_sqlite::exec(connection, STAGE_OWNERS)?;
    // The live table first, so its rows win; then anything only a leftover has.
    merge_owner_rows(connection, "budget_owners", "temp.owner_key_rebuild")?;
    for leftover in &leftovers {
        merge_owner_rows(connection, leftover, "temp.owner_key_rebuild")?;
    }
    sb_sqlite::exec(connection, "DROP TABLE budget_owners")?;
    for leftover in &leftovers {
        drop(leftover)?;
    }
    sb_sqlite::exec(connection, REBUILD_OWNERS)
}

impl DaemonStorage {
    /// Serializes wallet reads and writes across connections; every write of `work` is rolled
    /// back when it fails.
    pub fn budget_transaction<T, E: From<DaemonStorageError>>(
        &self,
        work: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let connection = self.open_connection()?;
        let exec = |sql: &'static str| self.db.with(&connection, move |c| sb_sqlite::exec(c, sql));
        let in_transaction = || {
            self.db
                .with(&connection, |c| Ok(!c.is_autocommit()))
                .unwrap_or(false)
        };
        /// What the transaction's own statements throw, or the work.
        enum Failed<E> {
            Db(DbError),
            Work(E),
        }
        impl<E> From<DbError> for Failed<E> {
            fn from(error: DbError) -> Self {
                Failed::Db(error)
            }
        }
        transaction(exec, in_transaction, "BEGIN IMMEDIATE", || {
            work().map_err(Failed::Work)
        })
        .map_err(|failed| match failed {
            Failed::Db(e) => E::from(DaemonStorageError::Db(e)),
            Failed::Work(e) => e,
        })
    }

    /// Records (or updates) an in-flight reservation.
    pub fn upsert_budget_reservation(&self, row: &BudgetReservationUpsert) -> Result<()> {
        let connection = self.open_connection()?;
        // A new row takes the next place in the claim order; an update keeps its place.
        let existing = self.get_on(
            &connection,
            "SELECT claim_seq FROM budget_reservations WHERE id = ?",
            vec![row.id.as_str().into()],
        )?;
        let seq = match existing {
            None => Value::Number(self.next_budget_claim_seq()?),
            Some(found) => found.get("claim_seq").cloned().unwrap_or(Value::Null),
        };
        let statement = self.statement("upsertReservation", "run")?;
        let params = vec![
            row.id.as_str().into(),
            row.source.as_str().into(),
            or_null(row.source_id.as_deref()),
            row.estimate_usd.into(),
            row.charged_usd.into(),
            row.owner_pid.into(),
            row.created_at.into(),
            or_null(row.last_activity_at),
            or_null(row.owner_generation.as_deref()),
            or_null(row.owner_host.as_deref()),
            seq,
        ];
        self.run_on(&statement, UPSERT_RESERVATION, params)?;
        Ok(())
    }

    /// Books progress against a persisted reservation.
    pub fn charge_budget_reservation(
        &self,
        id: &str,
        charged_usd: f64,
        last_activity_at: f64,
    ) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("chargeReservation", "run")?;
        self.run_on(
            &statement,
            CHARGE_RESERVATION,
            vec![charged_usd.into(), last_activity_at.into(), id.into()],
        )?;
        Ok(())
    }

    /// Releases a reservation.
    pub fn delete_budget_reservation(&self, id: &str) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("deleteReservation", "run")?;
        self.run_on(&statement, DELETE_RESERVATION, vec![id.into()])?;
        Ok(())
    }

    /// Registers or refreshes a process incarnation as a live wallet owner.
    pub fn touch_budget_owner(
        &self,
        owner_pid: f64,
        owner_generation: &str,
        now: f64,
        owner_host: Option<&str>,
    ) -> Result<()> {
        let connection = self.open_connection()?;
        let host = owner_host.unwrap_or_default();
        // A new incarnation takes the next place in the claim order; the same one keeps its
        // own, not knowing it included.
        let existing = self.get_on(
            &connection,
            "SELECT owner_generation, registered_seq FROM budget_owners WHERE owner_host = ? AND owner_pid = ?",
            vec![host.into(), owner_pid.into()],
        )?;
        let same = existing.filter(|row| {
            row.get("owner_generation")
                .and_then(Value::as_str)
                .is_some_and(|g| *g == owner_generation)
        });
        let seq = match same {
            Some(row) => row.get("registered_seq").cloned().unwrap_or(Value::Null),
            None => Value::Number(self.next_budget_claim_seq()?),
        };
        let statement = self.statement("touchOwner", "run")?;
        let params = vec![
            host.into(),
            owner_pid.into(),
            owner_generation.into(),
            now.into(),
            seq,
            now.into(),
        ];
        self.run_on(&statement, TOUCH_OWNER, params)?;
        Ok(())
    }

    /// The next number in the wallet's durable claim order: AUTOINCREMENT does not hand a
    /// deleted number out again.
    pub fn next_budget_claim_seq(&self) -> Result<f64> {
        let connection = self.open_connection()?;
        let seq = self.with(&connection, |c| {
            sb_sqlite::run(c, "INSERT INTO budget_claim_seq DEFAULT VALUES", &[])?;
            Ok(c.last_insert_rowid() as f64)
        })?;
        self.run_on(
            &connection,
            "DELETE FROM budget_claim_seq WHERE id = ?",
            vec![seq.into()],
        )?;
        Ok(seq)
    }

    /// Registered wallet owners with their last heartbeat.
    pub fn list_budget_owners(&self) -> Result<Vec<BudgetOwner>> {
        self.open_connection()?;
        let statement = self.statement("allOwners", "all")?;
        let rows = self.all_on(&statement, ALL_OWNERS, Vec::new())?;
        Ok(rows
            .iter()
            .map(|r| BudgetOwner {
                owner_pid: number(r, "owner_pid"),
                owner_generation: text(r, "owner_generation"),
                heartbeat_at: number(r, "heartbeat_at"),
                registered_at: optional_number(r, "registered_at"),
                registered_seq: optional_number(r, "registered_seq"),
                owner_host: optional_text(r, "owner_host").filter(|h| !h.is_empty()),
            })
            .collect())
    }

    /// Forgets owners that stopped heartbeating, except those an unreconciled reservation
    /// still asks about.
    pub fn prune_budget_owners(&self, heartbeat_before: f64) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("pruneOwners", "run")?;
        self.run_on(&statement, PRUNE_OWNERS, vec![heartbeat_before.into()])?;
        Ok(())
    }

    /// Claims an uncertain reservation without booking a charge. The caller holds the wallet
    /// transaction.
    pub fn reconcile_budget_reservation(&self, id: &str, now: f64) -> Result<bool> {
        let connection = self.open_connection()?;
        let changes = self.run_on(
            &connection,
            "UPDATE budget_reservations SET reconciled_at = ? WHERE id = ? AND reconciled_at IS NULL",
            vec![now.into(), id.into()],
        )?;
        Ok(changes == 1)
    }

    pub fn list_budget_reservations(&self) -> Result<Vec<BudgetReservation>> {
        self.open_connection()?;
        let statement = self.statement("allReservations", "all")?;
        let rows = self.all_on(&statement, ALL_RESERVATIONS, Vec::new())?;
        Ok(rows
            .iter()
            .map(|r| BudgetReservation {
                id: text(r, "id"),
                source: text(r, "source"),
                source_id: optional_text(r, "source_id"),
                estimate_usd: number(r, "estimate_usd"),
                charged_usd: number(r, "charged_usd"),
                owner_host: optional_text(r, "owner_host"),
                claim_seq: optional_number(r, "claim_seq"),
                owner_pid: number(r, "owner_pid"),
                owner_generation: optional_text(r, "owner_generation"),
                created_at: number(r, "created_at"),
                last_activity_at: optional_number(r, "last_activity_at"),
                reconciled_at: optional_number(r, "reconciled_at"),
            })
            .collect())
    }
}

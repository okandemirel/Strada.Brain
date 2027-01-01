//! `channels/web/web-attachment-store.ts`: the attachments the portal can still fetch after a
//! restart. A row owns the bytes of a small file; a larger one is retained as a private copy in
//! a spool directory and served only from a descriptor whose size and SHA-256 were checked.
//!
//! Every call is a blocking call on the database thread.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::rc::Rc;

use rusqlite::Connection;
use rusqlite::types::Value as Sql;
use sb_js::path;
use sb_log::node_fs::{self, named};
use sb_rt::{TimerHandle, date_now, set_interval};
#[cfg(unix)]
use sb_security::security::open_no_follow::nofollow_flag;
use sb_sqlite::{Db, DbError, Handle};
use sb_sqlite::{SqliteProfile, configure_sqlite_pragmas};
pub use sb_values::spool::{PENDING_ATTACHMENT_DIR, RETAINED_ATTACHMENT_DIR};
use sha2::{Digest, Sha256};

use super::node_bytes::{base64url, hex, random_bytes};

/// Files up to this size are copied into the row; larger ones are retained as a private copy.
pub const DEFAULT_MAX_INLINE_ATTACHMENT_BYTES: f64 = 8.0 * 1024.0 * 1024.0;

/// A staged copy untouched for this long was left by a crash and is swept.
pub const PENDING_ATTACHMENT_GRACE_MS: f64 = 60.0 * 60_000.0;

/// Floor and ceiling on the idle expiry sweep derived from the TTL.
pub const MIN_ATTACHMENT_SWEEP_MS: f64 = 25.0;
pub const MAX_ATTACHMENT_SWEEP_MS: f64 = 5.0 * 60_000.0;

const LINK_KEY: &str = "link_scope_key";

/// How often an idle store purges expired rows and their copies.
pub fn attachment_sweep_interval_ms(ttl_ms: f64) -> f64 {
    let half = (ttl_ms / 2.0).floor();
    if !half.is_finite() || half < MIN_ATTACHMENT_SWEEP_MS {
        return MIN_ATTACHMENT_SWEEP_MS;
    }
    half.min(MAX_ATTACHMENT_SWEEP_MS)
}

/// The directory holding every attachment spool next to `db_path`; `None` for an in-memory
/// database.
pub fn attachment_spool_root(db_path: &str) -> Option<String> {
    (db_path != ":memory:").then(|| path::join(&[&path::dirname(db_path), RETAINED_ATTACHMENT_DIR]))
}

/// Where the retained copies of this database live.
pub fn attachment_spool_dir(db_path: &str) -> Option<String> {
    let root = attachment_spool_root(db_path)?;
    let name = path::basename(db_path);
    let mut readable: String = name
        .encode_utf16()
        .take(64)
        .map(|unit| match u8::try_from(unit) {
            Ok(c) if c.is_ascii_alphanumeric() || b"._-".contains(&c) => char::from(c),
            _ => '_',
        })
        .collect();
    if readable.is_empty() {
        readable.push_str("db");
    }
    let digest = hex(&Sha256::digest(name.as_bytes()));
    let digest = digest.get(..12).unwrap_or_default();
    Some(path::join(&[&root, &format!("{readable}-{digest}")]))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredAttachment {
    pub token: String,
    pub name: String,
    pub mime_type: Option<String>,
    /// A file too large to snapshot, by path.
    pub path: Option<String>,
    /// True when `path` names the store's private copy.
    pub retained: bool,
    /// The bytes themselves.
    pub data: Option<Vec<u8>>,
    pub chat_id: Option<String>,
    /// The web profile identity this attachment was delivered to.
    pub owner_profile_id: Option<String>,
    pub size_bytes: Option<f64>,
    /// SHA-256 measured at registration.
    pub checksum: Option<String>,
    pub expires_at: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttachmentToStore {
    pub name: String,
    pub mime_type: Option<String>,
    pub path: Option<String>,
    pub data: Option<Vec<u8>>,
    pub chat_id: Option<String>,
    pub owner_profile_id: Option<String>,
}

/// An open, verified handle on a retained file: the descriptor the bytes must be read from.
#[derive(Debug)]
pub struct OpenStoredFile {
    pub file: File,
    pub size_bytes: f64,
}

#[cfg(unix)]
fn read_at(file: &File, into: &mut [u8], position: u64) -> io::Result<usize> {
    file.read_at(into, position)
}

/// A positioned read that leaves the descriptor's own offset, which `seek_read` would move.
#[cfg(windows)]
fn read_at(file: &File, into: &mut [u8], position: u64) -> io::Result<usize> {
    use std::io::{Seek, SeekFrom};
    let mut file = file;
    let own = file.stream_position()?;
    let read = std::os::windows::fs::FileExt::seek_read(file, into, position);
    file.seek(SeekFrom::Start(own))?;
    read
}

/// SHA-256 of whatever `file` is open on, by positioned reads: the descriptor's own offset is
/// left where it was.
fn hash_descriptor(file: &File) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut position = 0_u64;
    loop {
        let read = match read_at(file, &mut buffer, position) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if read == 0 {
            break;
        }
        hash.update(buffer.get(..read).unwrap_or_default());
        position += read as u64;
    }
    Ok(hex(&hash.finalize()))
}

fn hash_file(path: &str) -> io::Result<String> {
    hash_descriptor(&File::open(named(path))?)
}

#[derive(Default)]
struct Snapshot {
    path: Option<String>,
    retained: bool,
    data: Option<Vec<u8>>,
    size_bytes: Option<f64>,
    checksum: Option<String>,
    /// Where a retained copy is waiting while its row is written.
    staged: Option<String>,
}

impl Snapshot {
    fn of_bytes(data: Vec<u8>) -> Self {
        Self {
            size_bytes: Some(data.len() as f64),
            checksum: Some(hex(&Sha256::digest(&data))),
            data: Some(data),
            ..Self::default()
        }
    }

    /// A record that names a path and nothing about it: never served.
    fn unmeasured(path: Option<String>) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }
}

/// What the constructor takes besides the database thread.
#[derive(Clone, Debug)]
pub struct AttachmentStoreOptions {
    /// `dbPath`; `":memory:"` by default.
    pub db_path: String,
    pub ttl_ms: f64,
    pub max_entries: f64,
    pub max_inline_bytes: f64,
    pub retain_dir: Option<String>,
    /// Where the SQLite maintenance lock is looked for.
    pub strada_home: String,
    /// `os.tmpdir()`.
    pub tmp_dir: String,
}

impl Default for AttachmentStoreOptions {
    fn default() -> Self {
        Self {
            db_path: ":memory:".to_owned(),
            ttl_ms: 24.0 * 60.0 * 60_000.0,
            max_entries: 200.0,
            max_inline_bytes: DEFAULT_MAX_INLINE_ATTACHMENT_BYTES,
            retain_dir: None,
            strada_home: String::new(),
            tmp_dir: "/tmp".to_owned(),
        }
    }
}

struct Inner {
    db: Db,
    connection: RefCell<Option<Handle>>,
    ttl_ms: f64,
    max_entries: f64,
    max_inline_bytes: f64,
    retain_dir: String,
    retain_dir_ready: Cell<bool>,
    /// A temp spool this store created for itself, removed on `close`.
    owned_spool_root: Option<String>,
    sweep_timer: RefCell<Option<TimerHandle>>,
    closed: Cell<bool>,
    #[cfg(any(test, feature = "test-hooks"))]
    sweeps: Cell<u32>,
    /// Runs between a copy being staged and the row that claims it being inserted.
    #[cfg(any(test, feature = "test-hooks"))]
    before_insert: RefCell<Option<Box<dyn Fn()>>>,
    #[cfg(any(test, feature = "test-hooks"))]
    after_open: RefCell<Option<AfterOpen>>,
}

#[cfg(any(test, feature = "test-hooks"))]
type AfterOpen = Box<dyn Fn(&str)>;

/// `WebAttachmentStore`. Clones are the same store.
#[derive(Clone)]
pub struct WebAttachmentStore(Rc<Inner>);

fn system_error(error: &io::Error, call: &str) -> DbError {
    DbError::system(error, call)
}

/// `mkdtempSync(join(tmpdir(), "strada-attachments-"))`.
fn make_temp_dir(tmp_dir: &str) -> Result<String, DbError> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let prefix = path::join(&[tmp_dir, "strada-attachments-"]);
    loop {
        let suffix: String = random_bytes::<6>()
            .iter()
            .filter_map(|b| LETTERS.get(usize::from(*b) % LETTERS.len()))
            .map(|c| char::from(*c))
            .collect();
        let dir = format!("{prefix}{suffix}");
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(system_error(&error, &format!("mkdtemp '{prefix}XXXXXX'"))),
        }
    }
}

const SCHEMA: &str = "
      CREATE TABLE IF NOT EXISTS web_attachments (
        token TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        mime_type TEXT,
        path TEXT,
        data BLOB,
        chat_id TEXT,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        byte_size INTEGER,
        checksum TEXT,
        retained INTEGER NOT NULL DEFAULT 0,
        owner_profile_id TEXT
      )
    ";

const META_SCHEMA: &str = "
      CREATE TABLE IF NOT EXISTS web_attachment_meta (
        key TEXT PRIMARY KEY,
        value BLOB NOT NULL,
        created_at INTEGER NOT NULL
      )
    ";

fn initialize(connection: &Connection, name: &str, strada_home: &str) -> Result<(), DbError> {
    configure_sqlite_pragmas(connection, name, SqliteProfile::Identity, strada_home)?;
    connection.execute_batch(SCHEMA)?;
    connection.execute_batch(META_SCHEMA)?;
    let columns: HashSet<String> = connection
        .prepare("PRAGMA table_info(web_attachments)")?
        .query_map([], |row| row.get::<_, String>("name"))?
        .collect::<Result<_, _>>()?;
    for (column, declaration) in [
        ("byte_size", "byte_size INTEGER"),
        ("checksum", "checksum TEXT"),
        ("retained", "retained INTEGER NOT NULL DEFAULT 0"),
        ("owner_profile_id", "owner_profile_id TEXT"),
    ] {
        if !columns.contains(column) {
            connection.execute_batch(&format!(
                "ALTER TABLE web_attachments ADD COLUMN {declaration}"
            ))?;
        }
    }
    connection.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_web_attachments_expiry ON web_attachments(expires_at)",
    )?;
    Ok(())
}

fn text(value: Option<&str>) -> Sql {
    value.map_or(Sql::Null, |v| Sql::Text(v.to_owned()))
}

fn number(value: Option<f64>) -> Sql {
    value.map_or(Sql::Null, Sql::Real)
}

/// Delete a retained copy: only ever a path this store wrote, and never a directory.
fn discard_copy(path: &str) {
    if !path.is_empty() {
        // Already gone, or not ours to remove: the row is going away regardless.
        let _ = fs::remove_file(named(path));
    }
}

fn mtime_ms(info: &fs::Metadata) -> f64 {
    let (seconds, nanos) = sb_log::node_fs::mtime(info);
    seconds as f64 * 1000.0 + nanos as f64 / 1e6
}

impl WebAttachmentStore {
    pub fn new(db: Db, options: AttachmentStoreOptions) -> Result<Self, DbError> {
        let db_path = options.db_path;
        if db_path != ":memory:" {
            let dir = path::dirname(&db_path);
            if !dir.is_empty() && dir != "." && !node_fs::exists(&dir) {
                node_fs::make_dirs(std::path::Path::new(&dir))
                    .map_err(|e| system_error(&e, &format!("mkdir '{dir}'")))?;
            }
        }
        let mut owned = None;
        let retain_dir = match options.retain_dir {
            Some(dir) if !dir.is_empty() => dir,
            _ => match attachment_spool_dir(&db_path) {
                Some(dir) => dir,
                None => {
                    let root = make_temp_dir(&options.tmp_dir)?;
                    let dir = path::join(&[&root, RETAINED_ATTACHMENT_DIR]);
                    owned = Some(root);
                    dir
                }
            },
        };
        let handle = db.open(&db_path)?;
        let (name, strada_home) = (db_path, options.strada_home);
        db.with(&handle, move |c| initialize(c, &name, &strada_home))?;
        let store = Self(Rc::new(Inner {
            db,
            connection: RefCell::new(Some(handle)),
            ttl_ms: options.ttl_ms,
            max_entries: options.max_entries,
            max_inline_bytes: options.max_inline_bytes,
            retain_dir,
            retain_dir_ready: Cell::new(false),
            owned_spool_root: owned,
            sweep_timer: RefCell::default(),
            closed: Cell::new(false),
            #[cfg(any(test, feature = "test-hooks"))]
            sweeps: Cell::new(0),
            #[cfg(any(test, feature = "test-hooks"))]
            before_insert: RefCell::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            after_open: RefCell::default(),
        }));
        // Expiry before the orphan sweep, and both at startup.
        store.purge_expired(date_now())?;
        store.sweep_orphaned_copies();
        let weak = Rc::downgrade(&store.0);
        let timer = set_interval(attachment_sweep_interval_ms(store.0.ttl_ms), move || {
            if let Some(inner) = weak.upgrade() {
                WebAttachmentStore(inner).sweep_idle();
            }
        });
        // Retention must never be the reason the process stays alive.
        timer.unref();
        *store.0.sweep_timer.borrow_mut() = Some(timer);
        Ok(store)
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        let connection = self.0.connection.borrow().clone();
        match &connection {
            Some(handle) => self.0.db.with(handle, job),
            None => Err(DbError::Type(
                "The database connection is not open".to_owned(),
            )),
        }
    }

    /// Where this store keeps its retained copies.
    pub fn spool_dir(&self) -> &str {
        &self.0.retain_dir
    }

    /// Idle sweep ticks: the timer firing, not the work it did.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn idle_sweeps(&self) -> u32 {
        self.0.sweeps.get()
    }

    /// The original's test wraps `openStoredFile` and `verifyStoredFile`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_after_open(&self, hook: Option<AfterOpen>) {
        *self.0.after_open.borrow_mut() = hook;
    }

    /// The original's test wraps the private insert statement.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_before_insert(&self, hook: Option<Box<dyn Fn()>>) {
        *self.0.before_insert.borrow_mut() = hook;
    }

    /// The tick a timer had already queued: the original's test calls the private `sweepIdle`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn sweep_idle_now(&self) {
        self.sweep_idle();
    }

    /// The timer half of retention.
    fn sweep_idle(&self) {
        #[cfg(any(test, feature = "test-hooks"))]
        self.0.sweeps.set(self.0.sweeps.get() + 1);
        if self.0.closed.get() {
            return;
        }
        // A busy database is swept on the next tick.
        let _ = self.purge_expired(date_now());
    }

    /// Drops every expired row, and the copies they owned.
    fn purge_expired(&self, now: f64) -> Result<(), DbError> {
        let doomed = self.with(move |c| {
            let mut select = c.prepare_cached(
                "SELECT path FROM web_attachments WHERE expires_at <= ? AND retained = 1 AND path IS NOT NULL",
            )?;
            let doomed = select
                .query_map([now], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            c.prepare_cached("DELETE FROM web_attachments WHERE expires_at <= ?")?
                .execute([now])?;
            Ok(doomed)
        })?;
        for path in doomed {
            discard_copy(&path);
        }
        Ok(())
    }

    fn delete_row(&self, token: String) -> Result<(), DbError> {
        self.with(move |c| {
            c.prepare_cached("DELETE FROM web_attachments WHERE token = ?")?
                .execute([token])?;
            Ok(())
        })
    }

    /// Drops the `count` oldest rows (the entry bound), and the copies they owned.
    fn purge_oldest(&self, count: f64) -> Result<(), DbError> {
        let doomed = self.with(move |c| {
            let mut select = c.prepare_cached(
                "SELECT token, path, retained FROM web_attachments ORDER BY created_at ASC LIMIT ?",
            )?;
            Ok(select
                .query_map([count], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<f64>>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?)
        })?;
        for (token, path, retained) in doomed {
            self.delete_row(token)?;
            if retained == Some(1.0)
                && let Some(path) = path
            {
                discard_copy(&path);
            }
        }
        Ok(())
    }

    /// A copy whose row is gone is a leak. Swept once, at construction.
    fn sweep_orphaned_copies(&self) {
        let dir = &self.0.retain_dir;
        if !node_fs::exists(dir) {
            // `existsSync`: nothing to sweep, and no staging directory either.
            return;
        }
        let live = self.with(|c| {
            Ok(c.prepare_cached(
                "SELECT token FROM web_attachments WHERE retained = 1 AND path IS NOT NULL",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?)
        });
        // A spool we cannot read is not a reason to refuse every attachment.
        if let Ok(live) = live
            && let Ok(entries) = fs::read_dir(named(dir))
        {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != PENDING_ATTACHMENT_DIR && !live.contains(&name) {
                    discard_copy(&path::join(&[dir, &name]));
                }
            }
        }
        self.sweep_staged_copies();
    }

    /// Only age separates a crash from a copy in progress.
    fn sweep_staged_copies(&self) {
        let pending = path::join(&[&self.0.retain_dir, PENDING_ATTACHMENT_DIR]);
        let Ok(entries) = fs::read_dir(named(&pending)) else {
            return;
        };
        let abandoned = date_now() - PENDING_ATTACHMENT_GRACE_MS;
        for entry in entries.flatten() {
            let staged = path::join(&[&pending, &entry.file_name().to_string_lossy()]);
            if fs::metadata(named(&staged)).is_ok_and(|info| mtime_ms(&info) <= abandoned) {
                discard_copy(&staged);
            }
        }
    }

    /// The spool and its staging subdirectory, created (0700) the first time a copy needs them.
    fn ensure_retain_dir(&self) -> io::Result<&str> {
        if !self.0.retain_dir_ready.get() {
            let staging = path::join(&[&self.0.retain_dir, PENDING_ATTACHMENT_DIR]);
            node_fs::make_dirs_with_mode(std::path::Path::new(&staging), 0o700)?;
            self.0.retain_dir_ready.set(true);
        }
        Ok(&self.0.retain_dir)
    }

    /// The private copy of a file too large to inline, described by the copy itself.
    fn retain_copy(&self, real: &str, token: &str) -> io::Result<Snapshot> {
        let spool = self.ensure_retain_dir()?;
        let staged = path::join(&[spool, PENDING_ATTACHMENT_DIR, token]);
        fs::copy(named(real), named(&staged))?;
        sb_log::node_fs::set_mode(&staged, 0o600)?;
        let copied = fs::metadata(named(&staged))?;
        Ok(Snapshot {
            path: Some(path::join(&[spool, token])),
            retained: true,
            size_bytes: Some(copied.len() as f64),
            checksum: Some(hash_file(&staged)?),
            staged: Some(staged),
            data: None,
        })
    }

    /// The caller's own file, checksummed: the record where no private copy could be made.
    fn reference_snapshot(source: &str) -> Snapshot {
        let measured = || -> io::Result<Snapshot> {
            let real = real_path(source)?;
            let info = fs::metadata(named(&real))?;
            if !info.is_file() {
                return Ok(Snapshot::unmeasured(Some(real)));
            }
            Ok(Snapshot {
                size_bytes: Some(info.len() as f64),
                checksum: Some(hash_file(&real)?),
                path: Some(real),
                ..Snapshot::default()
            })
        };
        measured().unwrap_or_else(|_| Snapshot::unmeasured(Some(source.to_owned())))
    }

    /// What the token will own.
    fn snapshot(&self, token: &str, attachment: &AttachmentToStore) -> Snapshot {
        if let Some(data) = &attachment.data {
            return Snapshot::of_bytes(data.clone());
        }
        let Some(source) = attachment.path.as_deref().filter(|p| !p.is_empty()) else {
            return Snapshot::default();
        };
        let measured = || -> io::Result<Snapshot> {
            // Resolved once, here: a symlink swapped in later cannot redirect the token.
            let real = real_path(source)?;
            let info = fs::metadata(named(&real))?;
            if !info.is_file() {
                return Ok(Snapshot::unmeasured(Some(real)));
            }
            if info.len() as f64 <= self.0.max_inline_bytes {
                return Ok(Snapshot::of_bytes(fs::read(named(&real))?));
            }
            match self.retain_copy(&real, token) {
                Ok(snapshot) => Ok(snapshot),
                Err(_) => {
                    discard_copy(&path::join(&[
                        &self.0.retain_dir,
                        PENDING_ATTACHMENT_DIR,
                        token,
                    ]));
                    Ok(Snapshot {
                        size_bytes: Some(info.len() as f64),
                        checksum: Some(hash_file(&real)?),
                        path: Some(real),
                        ..Snapshot::default()
                    })
                }
            }
        };
        // Unreadable at registration: the path is kept, and never served.
        measured().unwrap_or_else(|_| Snapshot::unmeasured(Some(source.to_owned())))
    }

    fn insert_row(
        &self,
        token: &str,
        attachment: &AttachmentToStore,
        snapshot: &Snapshot,
        now: f64,
    ) -> Result<(), DbError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.0.before_insert.borrow().as_ref() {
            hook();
        }
        let params = vec![
            Sql::Text(token.to_owned()),
            Sql::Text(attachment.name.clone()),
            text(attachment.mime_type.as_deref()),
            text(snapshot.path.as_deref()),
            snapshot.data.clone().map_or(Sql::Null, Sql::Blob),
            text(attachment.chat_id.as_deref()),
            Sql::Real(now),
            Sql::Real(now + self.0.ttl_ms),
            number(snapshot.size_bytes),
            text(snapshot.checksum.as_deref()),
            Sql::Real(if snapshot.retained { 1.0 } else { 0.0 }),
            text(attachment.owner_profile_id.as_deref()),
        ];
        self.with(move |c| {
            c.prepare_cached(
                "INSERT INTO web_attachments (token, name, mime_type, path, data, chat_id, created_at, expires_at, byte_size, checksum, retained, owner_profile_id)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(rusqlite::params_from_iter(params))?;
            Ok(())
        })
    }

    fn count(&self) -> Result<f64, DbError> {
        self.with(|c| {
            Ok(
                c.prepare_cached("SELECT COUNT(*) AS n FROM web_attachments")?
                    .query_row([], |row| row.get::<_, f64>(0))?,
            )
        })
    }

    /// Registers a file or bytes and returns the token the link uses.
    pub fn register(&self, attachment: &AttachmentToStore) -> Result<String, DbError> {
        let now = date_now();
        self.purge_expired(now)?;
        let over = self.count()? - (self.0.max_entries - 1.0);
        if over > 0.0 {
            self.purge_oldest(over)?;
        }
        let token = base64url(&random_bytes::<18>());
        let snapshot = self.snapshot(&token, attachment);
        // Row first, then the file at the name it promises.
        self.insert_row(&token, attachment, &snapshot, now)?;
        if let (Some(staged), Some(published)) = (&snapshot.staged, &snapshot.path)
            && node_fs::rename(staged, published).is_err()
        {
            self.delete_row(token.clone())?;
            discard_copy(staged);
            let reference = match attachment.path.as_deref().filter(|p| !p.is_empty()) {
                Some(source) => Self::reference_snapshot(source),
                None => Snapshot::default(),
            };
            self.insert_row(&token, attachment, &reference, now)?;
        }
        Ok(token)
    }

    /// The identity a link is scoped to; `None` is unattributable.
    pub fn owner_profile_id_of(&self, token: &str) -> Result<Option<String>, DbError> {
        let token = token.to_owned();
        let row = self.with(move |c| {
            let mut select = c.prepare_cached(
                "SELECT owner_profile_id, expires_at FROM web_attachments WHERE token = ?",
            )?;
            let mut rows = select.query([token])?;
            Ok(match rows.next()? {
                Some(row) => Some((row.get::<_, Option<String>>(0)?, row.get::<_, f64>(1)?)),
                None => None,
            })
        })?;
        Ok(match row {
            Some((owner, expires_at)) if expires_at > date_now() => owner,
            _ => None,
        })
    }

    /// The key that scopes this store's attachment links. Created once per database.
    pub fn link_scope_key(&self) -> Result<Vec<u8>, DbError> {
        fn read(c: &Connection) -> Result<Option<Vec<u8>>, DbError> {
            let mut select =
                c.prepare_cached("SELECT value FROM web_attachment_meta WHERE key = ?")?;
            let mut rows = select.query([LINK_KEY])?;
            Ok(match rows.next()? {
                Some(row) => Some(row.get::<_, Vec<u8>>(0)?),
                None => None,
            })
        }
        if let Some(existing) = self.with(read)?
            && existing.len() >= 32
        {
            return Ok(existing);
        }
        let fresh = random_bytes::<32>().to_vec();
        let (key, now) = (fresh.clone(), date_now());
        self.with(move |c| {
            c.prepare_cached(
                "INSERT INTO web_attachment_meta (key, value, created_at) VALUES (?, ?, ?) ON CONFLICT(key) DO NOTHING",
            )?
            .execute(rusqlite::params![LINK_KEY, key, now])?;
            Ok(())
        })?;
        Ok(self.with(read)?.unwrap_or(fresh))
    }

    /// The record behind a token, or `None` when it is unknown or expired.
    pub fn get(&self, token: &str) -> Result<Option<StoredAttachment>, DbError> {
        let token = token.to_owned();
        let row = self.with(move |c| {
            let mut select = c.prepare_cached("SELECT * FROM web_attachments WHERE token = ?")?;
            let mut rows = select.query([token])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            // Text that is empty is left out, as `row.x ? … : {}` does.
            let text = |name: &str| -> Result<Option<String>, rusqlite::Error> {
                Ok(row
                    .get::<_, Option<String>>(name)?
                    .filter(|value| !value.is_empty()))
            };
            Ok(Some(StoredAttachment {
                token: row.get("token")?,
                name: row.get("name")?,
                mime_type: text("mime_type")?,
                path: text("path")?,
                retained: row.get::<_, Option<f64>>("retained")? == Some(1.0),
                data: row.get("data")?,
                chat_id: text("chat_id")?,
                owner_profile_id: text("owner_profile_id")?,
                size_bytes: row.get("byte_size")?,
                checksum: row.get("checksum")?,
                expires_at: row.get("expires_at")?,
            }))
        })?;
        let Some(row) = row else { return Ok(None) };
        if row.expires_at <= date_now() {
            self.purge_expired(date_now())?;
            return Ok(None);
        }
        Ok(Some(row))
    }

    /// Opens a by-reference record's file and verifies it through the very descriptor the caller
    /// will read: a regular file, never a symlink, of the recorded size and SHA-256.
    pub fn open_stored_file(&self, entry: &StoredAttachment) -> Option<OpenStoredFile> {
        let path = entry.path.as_deref().filter(|p| !p.is_empty())?;
        let (checksum, size_bytes) = (entry.checksum.as_deref()?, entry.size_bytes?);
        let examined = fs::symlink_metadata(named(path)).ok()?;
        if !examined.is_file() {
            return None;
        }
        let mut options = OpenOptions::new();
        options.read(true);
        // Windows has no `O_NOFOLLOW`; the identity below is what holds there.
        #[cfg(unix)]
        options.custom_flags(nofollow_flag());
        let file = options.open(named(path)).ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file()
            || sb_log::node_fs::file_identity(&file).ok()?
                != sb_log::node_fs::identity(&examined, path).ok()?
            || info.len() as f64 != size_bytes
            || hash_descriptor(&file).ok()? != checksum
        {
            return None;
        }
        // The original's test replaces the file once the store has vouched for it.
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.0.after_open.borrow().as_ref() {
            hook(path);
        }
        Some(OpenStoredFile { file, size_bytes })
    }

    /// Whether the file behind a by-reference record is still what was registered.
    pub fn verify_stored_file(&self, entry: &StoredAttachment) -> bool {
        self.open_stored_file(entry).is_some()
    }

    /// How many records are live.
    pub fn size(&self) -> Result<f64, DbError> {
        self.purge_expired(date_now())?;
        self.count()
    }

    pub fn close(&self) -> Result<(), DbError> {
        if self.0.closed.replace(true) {
            return Ok(());
        }
        if let Some(timer) = self.0.sweep_timer.borrow_mut().take() {
            timer.clear();
        }
        let connection = self.0.connection.borrow_mut().take();
        if let Some(handle) = connection {
            self.0.db.close(&handle)?;
        }
        // A spool this store made for itself dies with it.
        if let Some(root) = &self.0.owned_spool_root {
            let _ = fs::remove_dir_all(root);
        }
        Ok(())
    }
}

/// `realpathSync`.
fn real_path(source: &str) -> io::Result<String> {
    node_fs::realpath_js(source)
}

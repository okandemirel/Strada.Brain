//! Everything a run left behind, and where two runs differ.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use sb_js::json::Value;

use super::{Bench, Ran, ShadowError, database};
use crate::sink::Request;
use crate::temp::remove_tree;
use crate::{Difference, schema};

/// How a process left: its code, or the signal that ended it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

#[derive(Debug)]
pub enum Entry {
    Dir {
        mode: u32,
    },
    File {
        mode: u32,
        bytes: Vec<u8>,
        /// Why a file that starts as a database does was not read as one.
        unread: Option<String>,
    },
    Link {
        target: String,
    },
    Database {
        mode: u32,
        /// Which of `-journal`, `-shm` and `-wal` lie beside it.
        beside: Vec<&'static str>,
        dump: Value,
    },
    /// A socket or a pipe.
    Other,
}

#[derive(Debug)]
pub struct Effects {
    pub exit: Exit,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Every entry under the root, by its path.
    pub tree: BTreeMap<String, Entry>,
    /// Each name of a file that has several: how many, and the first of them under the root.
    pub links: BTreeMap<String, (u64, String)>,
    /// Something the program started was still running after it, and was killed.
    pub left_running: bool,
    pub requests: Vec<Request>,
    /// The name of the crash point the run was killed at. Not compared: a script of several
    /// statements is one point to the original and one per statement to the port.
    pub stopped_at: Option<String>,
}

const SIDECARS: [&str; 3] = ["-journal", "-shm", "-wal"];

/// The process id where a file or a message says it is one: `"pid":<pid>`, `pid <pid>`.
pub(super) fn without_pid(bytes: Vec<u8>, pid: u32) -> Vec<u8> {
    let prefixes = ["\"pid\":", "\"pid\": ", "pid "];
    // Bytes of the file, not text of the app.
    #[allow(clippy::disallowed_methods)]
    let needles = prefixes.map(|p| (p.len(), format!("{p}{pid}").into_bytes()));
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes.as_slice();
    'next: while let Some((first, tail)) = rest.split_first() {
        for (prefix, needle) in &needles {
            if let Some(after) = rest.strip_prefix(needle.as_slice())
                && !after.first().is_some_and(u8::is_ascii_digit)
            {
                out.extend(needle.iter().take(*prefix));
                out.extend_from_slice(b"<pid>");
                rest = after;
                continue 'next;
            }
        }
        out.push(*first);
        rest = tail;
    }
    out
}

/// Runs `read` on `path` with the permission `need` for its owner, which the program may have
/// taken away; the mode is as it was afterwards.
fn opened<T>(path: &str, need: u32, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mode = fs::symlink_metadata(path)?.permissions().mode() & 0o7777;
    if mode & need == need {
        return read();
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode | need))?;
    let out = read();
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    out
}

/// A file with several names, by what tells it from every other: (device, inode).
type Shared = BTreeMap<(u64, u64), (u64, Vec<String>)>;

fn walk(
    root: &str,
    under: &str,
    pid: u32,
    out: &mut BTreeMap<String, Entry>,
    shared: &mut Shared,
) -> io::Result<()> {
    for entry in fs::read_dir(format!("{root}/{under}"))? {
        let entry = entry?;
        let file = entry.file_name().to_string_lossy().into_owned();
        let name = if under.is_empty() {
            file
        } else {
            format!("{under}/{file}")
        };
        let full = format!("{root}/{name}");
        let found = fs::symlink_metadata(&full)?;
        let mode = found.permissions().mode() & 0o7777;
        let what = if found.is_symlink() {
            Entry::Link {
                target: fs::read_link(&full)?.to_string_lossy().into_owned(),
            }
        } else if found.is_dir() {
            opened(&full, 0o500, || walk(root, &name, pid, out, shared))?;
            Entry::Dir { mode }
        } else if found.is_file() {
            if found.nlink() > 1 {
                let file = shared.entry((found.dev(), found.ino())).or_default();
                file.0 = found.nlink();
                file.1.push(name.clone());
            }
            Entry::File {
                mode,
                bytes: without_pid(opened(&full, 0o400, || fs::read(&full))?, pid),
                unread: None,
            }
        } else {
            Entry::Other
        };
        out.insert(name, what);
    }
    Ok(())
}

/// The request with the process id of its body normalised, and the length it states with it.
fn request_without_pid(mut request: Request, pid: u32) -> Request {
    let before = request.body.as_slice().to_vec();
    request.body = without_pid(std::mem::take(&mut request.body), pid);
    if request.body != before {
        // A length in bytes is what the header states.
        #[allow(clippy::disallowed_methods)]
        let length = request.body.len().to_string();
        for (name, value) in &mut request.headers {
            if name == "content-length" {
                value.clone_from(&length);
            }
        }
    }
    request
}

impl Bench {
    pub(super) fn effects(&self, ran: Ran) -> Result<Effects, ShadowError> {
        let root = self.root();
        let mut tree = BTreeMap::new();
        let mut shared = Shared::new();
        walk(&root, "", ran.pid, &mut tree, &mut shared)?;
        self.read_databases(&mut tree, ran.pid)?;
        let mut links = BTreeMap::new();
        for (count, mut names) in shared.into_values() {
            names.sort();
            if let Some(first) = names.first().cloned() {
                links.extend(names.into_iter().map(|n| (n, (count, first.clone()))));
            }
        }
        Ok(Effects {
            exit: ran.exit,
            stdout: without_pid(ran.stdout, ran.pid),
            stderr: without_pid(ran.stderr, ran.pid),
            tree,
            links,
            left_running: ran.left_running,
            stopped_at: ran.stopped_at,
            requests: self
                .sink
                .as_ref()
                .map(|(s, _)| s.take())
                .unwrap_or_default()
                .into_iter()
                .map(|request| request_without_pid(request, ran.pid))
                .collect(),
        })
    }

    /// Replaces each database that can be read by its dump. It is a copy that is opened:
    /// opening a database after a crash repairs it, which is for the side that recovers.
    fn read_databases(&self, tree: &mut BTreeMap<String, Entry>, pid: u32) -> io::Result<()> {
        let Some(dump) = &self.databases else {
            return Ok(());
        };
        let names: Vec<String> = tree
            .iter()
            .filter(|(_, entry)| {
                matches!(entry, Entry::File { bytes, .. } if bytes.starts_with(b"SQLite format 3\0"))
            })
            .map(|(name, _)| name.clone())
            .collect();
        let copies = self.scratch.join("dump");
        for name in names {
            let _ = remove_tree(copies.as_ref());
            fs::create_dir_all(&copies)?;
            let original = format!("{}/{name}", self.root());
            let copy = format!("{copies}/db");
            // Written anew, so that the copy can be opened whatever the mode of the original.
            let take = |from: String, to: String| {
                let bytes = opened(&from, 0o400, || fs::read(&from))?;
                fs::write(to, bytes)
            };
            take(original.clone(), copy.clone())?;
            let beside: Vec<&'static str> = SIDECARS
                .into_iter()
                .filter(|s| tree.contains_key(&format!("{name}{s}")))
                .collect();
            // The shared memory file is rebuilt from the log.
            for sidecar in beside.iter().filter(|s| **s != "-shm") {
                take(format!("{original}{sidecar}"), format!("{copy}{sidecar}"))?;
            }
            match dump(&copy) {
                Ok(mut dump) => {
                    database::without_pid(&mut dump, pid);
                    for sidecar in &beside {
                        tree.remove(&format!("{name}{sidecar}"));
                    }
                    if let Some(Entry::File { mode, .. }) = tree.get(&name) {
                        let mode = *mode;
                        tree.insert(name, Entry::Database { mode, beside, dump });
                    }
                }
                // It stays a file, compared byte for byte, and says why.
                Err(why) => {
                    if let Some(Entry::File { unread, .. }) = tree.get_mut(&name) {
                        *unread = Some(why);
                    }
                }
            }
        }
        Ok(())
    }
}

fn found(path: &str, expected: String, actual: String) -> Difference {
    Difference {
        path: path.to_owned(),
        expected,
        actual,
    }
}

/// Where two byte strings part, with what follows on each side.
fn bytes(path: &str, expected: &[u8], actual: &[u8], out: &mut Vec<Difference>) {
    if expected == actual {
        return;
    }
    let at = expected
        .iter()
        .zip(actual)
        .take_while(|(a, b)| a == b)
        .count();
    let show = |all: &[u8]| {
        let from = at.saturating_sub(30);
        let near: Vec<u8> = all.iter().skip(from).take(90).copied().collect();
        format!(
            "{:?} ({} bytes, apart at byte {at})",
            String::from_utf8_lossy(&near),
            all.len()
        )
    };
    out.push(found(path, show(expected), show(actual)));
}

fn value<T: PartialEq + std::fmt::Debug>(
    path: &str,
    expected: &T,
    actual: &T,
    out: &mut Vec<Difference>,
) {
    if expected != actual {
        out.push(found(path, format!("{expected:?}"), format!("{actual:?}")));
    }
}

fn kind(entry: Option<&Entry>) -> String {
    match entry {
        None => "nothing",
        Some(Entry::Dir { .. }) => "a folder",
        Some(Entry::File {
            unread: Some(why), ..
        }) => return format!("a file not read as a database: {why}"),
        Some(Entry::File { .. }) => "a file",
        Some(Entry::Link { .. }) => "a link",
        Some(Entry::Database { .. }) => "a database",
        Some(Entry::Other) => "a socket or a pipe",
    }
    .to_owned()
}

fn entry(name: &str, expected: &Entry, actual: &Entry, out: &mut Vec<Difference>) {
    let mode = format!("mode of {name}");
    match (expected, actual) {
        (Entry::Dir { mode: a }, Entry::Dir { mode: b }) => {
            value(&mode, &format!("{a:o}"), &format!("{b:o}"), out);
        }
        (
            Entry::File {
                mode: a,
                bytes: x,
                unread: left,
            },
            Entry::File {
                mode: b,
                bytes: y,
                unread: right,
            },
        ) => {
            value(&mode, &format!("{a:o}"), &format!("{b:o}"), out);
            let path = match left.as_ref().or(right.as_ref()) {
                Some(why) => format!("file {name} (not read as a database: {why})"),
                None => format!("file {name}"),
            };
            bytes(&path, x, y, out);
        }
        (Entry::Link { target: a }, Entry::Link { target: b }) => {
            value(&format!("link {name}"), a, b, out);
        }
        (
            Entry::Database {
                mode: a,
                beside: left,
                dump: x,
            },
            Entry::Database {
                mode: b,
                beside: right,
                dump: y,
            },
        ) => {
            value(&mode, &format!("{a:o}"), &format!("{b:o}"), out);
            value(&format!("files beside {name}"), left, right, out);
            out.extend(schema::differences(x, y).into_iter().map(|mut d| {
                d.path = format!("database {name} {}", d.path);
                d
            }));
        }
        (Entry::Other, Entry::Other) => {}
        (a, b) => out.push(found(name, kind(Some(a)), kind(Some(b)))),
    }
}

/// Every effect in which `port` differs from `original`; empty when the two did the same.
pub fn differences(original: &Effects, port: &Effects) -> Vec<Difference> {
    let mut out = Vec::new();
    value("exit", &original.exit, &port.exit, &mut out);
    bytes("stdout", &original.stdout, &port.stdout, &mut out);
    bytes("stderr", &original.stderr, &port.stderr, &mut out);

    let mut names: Vec<&String> = original.tree.keys().chain(port.tree.keys()).collect();
    names.sort();
    names.dedup();
    for name in names {
        match (original.tree.get(name), port.tree.get(name)) {
            (Some(a), Some(b)) => entry(name, a, b, &mut out),
            (a, b) => out.push(found(name, kind(a), kind(b))),
        }
    }

    value("hard links", &original.links, &port.links, &mut out);
    value(
        "left running",
        &original.left_running,
        &port.left_running,
        &mut out,
    );

    value(
        "number of requests",
        &original.requests.len(),
        &port.requests.len(),
        &mut out,
    );
    for (i, (a, b)) in original.requests.iter().zip(&port.requests).enumerate() {
        value(
            &format!("request {i} method"),
            &a.method,
            &b.method,
            &mut out,
        );
        value(
            &format!("request {i} target"),
            &a.target,
            &b.target,
            &mut out,
        );
        // The order of different headers means nothing; the order of repeated ones does.
        let sorted = |request: &Request| {
            let mut headers = request.headers.clone();
            headers.sort_by(|a, b| a.0.cmp(&b.0));
            headers
        };
        value(
            &format!("request {i} headers"),
            &sorted(a),
            &sorted(b),
            &mut out,
        );
        bytes(&format!("request {i} body"), &a.body, &b.body, &mut out);
        value(
            &format!("request {i} rejected"),
            &a.rejected,
            &b.rejected,
            &mut out,
        );
    }
    out
}

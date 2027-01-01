//! `skills/project-files.ts`: project-confined, bounded file access for the bundled file skills.
//! Every path goes through the path guard of the built-in file tools, the walk checks every
//! entry it visits, and every read and walk is bounded.

use std::fs::ReadDir;
use std::future::ready;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::{JsString, Regex, path};
use sb_rt::{Task, set_timeout, start};
use sb_security::security::open_no_follow::open_no_follow;
use sb_security::security::path_guard::{ValidatePathOptions, is_sensitive_path, validate_path};

use super::skill_import_scan::cwd;
use crate::error::SkillError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectPathResult {
    Ok { full_path: String },
    Refused { error: String },
}

/// Resolves a tool's path argument inside the session's project, exactly as `file_read` does.
pub async fn resolve_project_path(
    context: ToolContext,
    input: String,
) -> Result<ProjectPathResult, SkillError> {
    let refused = |error: &str| {
        Ok(ProjectPathResult::Refused {
            error: error.to_owned(),
        })
    };
    let project_root = context.project_path;
    if project_root.is_empty() {
        return refused("No project directory is set for this session.");
    }
    let check = start(async move {
        validate_path(&project_root, &input, ValidatePathOptions::default()).await
    })
    .await?;
    if !check.valid {
        return refused(
            check
                .error
                .as_deref()
                .unwrap_or("Access to this path is not permitted."),
        );
    }
    // The blocklist names directories by what sits under them, so a directory argument is
    // checked in that form too.
    if is_sensitive_path(&format!("{}/", check.full_path))? {
        return refused("Access to sensitive files is not permitted");
    }
    Ok(ProjectPathResult::Ok {
        full_path: check.full_path,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectWalkLimits {
    /// Directory levels descended below the starting directory.
    pub max_depth: f64,
    /// Directory entries examined in total.
    pub max_entries: f64,
}

pub const DEFAULT_PROJECT_WALK_LIMITS: ProjectWalkLimits = ProjectWalkLimits {
    max_depth: 20.0,
    max_entries: 50_000.0,
};

/// Set when a walk stopped at a limit, so that its results are partial.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectWalk {
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    pub full_path: String,
    /// From the directory the walk started at.
    pub rel_path: String,
}

struct Level {
    dir: String,
    depth: f64,
    listing: ReadDir,
}

/// `walkProjectFiles`: every regular file under a directory accepted by
/// [`resolve_project_path`]. Links are never followed, and every entry is checked against the
/// sensitive-file blocklist.
pub struct ProjectFiles {
    root: String,
    limits: ProjectWalkLimits,
    examined: f64,
    levels: Vec<Level>,
    started: bool,
}

impl ProjectFiles {
    pub fn new(root: &str, limits: Option<ProjectWalkLimits>) -> Self {
        ProjectFiles {
            root: root.to_owned(),
            limits: limits.unwrap_or(DEFAULT_PROJECT_WALK_LIMITS),
            examined: 0.0,
            levels: Vec::new(),
            started: false,
        }
    }

    async fn open(&mut self, dir: String, depth: f64) {
        if let Ok(listing) = ready(std::fs::read_dir(sb_log::node_fs::named(&dir))).await {
            self.levels.push(Level {
                dir,
                depth,
                listing,
            });
        }
    }

    /// The next file, or `None` at the end.
    pub async fn next(
        &mut self,
        walk: &mut ProjectWalk,
    ) -> Result<Option<ProjectFile>, SkillError> {
        if !self.started {
            self.started = true;
            self.open(self.root.clone(), 0.0).await;
        }
        loop {
            let Some(level) = self.levels.last_mut() else {
                return Ok(None);
            };
            let entry = ready(level.listing.next()).await;
            let Some(entry) = entry else {
                self.levels.pop();
                continue;
            };
            let entry = entry.map_err(|e| SkillError::fs(&e, "scandir", Some(&level.dir)))?;
            if walk.truncated {
                self.levels.clear();
                return Ok(None);
            }
            self.examined += 1.0;
            if self.examined > self.limits.max_entries {
                walk.truncated = true;
                self.levels.clear();
                return Ok(None);
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let full_path = path::join(&[&level.dir, &name]);
            let depth = level.depth;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if is_sensitive_path(&format!("{full_path}/"))? {
                    continue;
                }
                if depth >= self.limits.max_depth {
                    walk.truncated = true;
                    continue;
                }
                self.open(full_path, depth + 1.0).await;
            } else if kind.is_file() && !is_sensitive_path(&full_path)? {
                return Ok(Some(ProjectFile {
                    rel_path: path::relative(&self.root, &full_path, cwd),
                    full_path,
                }));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegularFileRead {
    Text { text: String, size: u64 },
    TooLarge { size: u64 },
    NotAFile,
    Error { message: String },
}

/// Reads a regular file of at most `max_bytes` as UTF-8, opened without following a final link
/// and without blocking on a FIFO, and checked with fstat after opening.
pub async fn read_regular_file(full_path: String, max_bytes: f64) -> RegularFileRead {
    #[cfg(unix)]
    let flags = libc::O_RDONLY | libc::O_NONBLOCK;
    #[cfg(not(unix))]
    let flags = 0;
    let handle = match start(open_no_follow(full_path, flags, None)).await {
        Ok(handle) => handle,
        Err(e) => {
            return RegularFileRead::Error {
                message: e.to_string(),
            };
        }
    };
    let read = async {
        let failed = |e: &std::io::Error, call| RegularFileRead::Error {
            message: SkillError::fs(e, call, None).to_string(),
        };
        let found = match ready(handle.metadata()).await {
            Ok(found) => found,
            Err(e) => return failed(&e, "fstat"),
        };
        if !found.is_file() {
            return RegularFileRead::NotAFile;
        }
        let size = found.len();
        if size as f64 > max_bytes {
            return RegularFileRead::TooLarge { size };
        }
        let mut bytes = Vec::new();
        let mut file: &std::fs::File = &handle;
        if let Err(e) = ready(Read::by_ref(&mut file).take(size).read_to_end(&mut bytes)).await {
            return failed(&e, "read");
        }
        RegularFileRead::Text {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            size,
        }
    }
    .await;
    drop(handle);
    ready(()).await; // close
    read
}

/// Longest pattern accepted.
pub const MAX_SEARCH_PATTERN_LENGTH: usize = 500;
/// How long one search may run before it is abandoned.
pub const LINE_SEARCH_TIMEOUT_MS: f64 = 3_000.0;
/// Longest matching line returned.
const MAX_MATCH_TEXT_CHARS: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineMatch {
    pub file: String,
    pub line: usize,
    pub text: JsString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchableText {
    pub file: String,
    pub text: String,
}

fn search(
    source: &str,
    files: &[SearchableText],
    max_results: f64,
    stop: &AtomicBool,
) -> Result<Vec<LineMatch>, SkillError> {
    let mut regex = Regex::new(source, "")?;
    let mut matches = Vec::new();
    'files: for file in files {
        for (i, line) in file.text.split('\n').enumerate() {
            if stop.load(Ordering::Relaxed) {
                break 'files;
            }
            if !regex.test(line)? {
                continue;
            }
            let units: Vec<u16> = sb_js::trim(line).encode_utf16().collect();
            let text = match units.get(..MAX_MATCH_TEXT_CHARS) {
                Some(head) if units.len() > MAX_MATCH_TEXT_CHARS => {
                    let mut cut = head.to_vec();
                    cut.extend("...".encode_utf16());
                    JsString::from_units(cut)
                }
                _ => JsString::from_units(units),
            };
            matches.push(LineMatch {
                file: file.file.clone(),
                line: i + 1,
                text,
            });
            if matches.len() as f64 >= max_results {
                break 'files;
            }
        }
    }
    Ok(matches)
}

/// The matches of a search, `None` where it was abandoned.
pub type SearchOutcome = Result<Option<Vec<LineMatch>>, SkillError>;

/// Tests a caller-supplied regex against every line of `files` on a thread of its own, so that a
/// pattern that backtracks without end costs at most `timeout_ms`; the thread is then told to
/// stop and the answer is `None`.
pub fn search_lines_in_worker(
    source: String,
    files: Vec<SearchableText>,
    max_results: f64,
    timeout_ms: Option<f64>,
) -> Task<SearchOutcome> {
    let task: Task<SearchOutcome> = Task::pending();
    let stop = Arc::new(AtomicBool::new(false));
    let (send, receive) = tokio::sync::oneshot::channel();
    let flag = stop.clone();
    let spawned = std::thread::Builder::new()
        .name("sb-line-search".to_owned())
        .spawn(move || {
            sb_js::jsre::set_thread_interrupt(Some(flag.clone()));
            // Nobody is left to hear of an abandoned search.
            let _ = send.send(search(&source, &files, max_results, &flag));
        });
    if let Err(e) = spawned {
        task.settle(Err(SkillError::Refused(e.to_string())));
        return task;
    }
    let timer = {
        let task = task.clone();
        set_timeout(timeout_ms.unwrap_or(LINE_SEARCH_TIMEOUT_MS), move || {
            stop.store(true, Ordering::Relaxed);
            task.settle(Ok(None));
        })
    };
    let settle = task.clone();
    drop(start(async move {
        let outcome = receive.await;
        if settle.is_settled() {
            return;
        }
        timer.clear();
        settle.settle(match outcome {
            Ok(found) => found.map(Some),
            Err(_) => Err(SkillError::Refused(
                "search worker exited with code 1".to_owned(),
            )),
        });
    }));
    task
}

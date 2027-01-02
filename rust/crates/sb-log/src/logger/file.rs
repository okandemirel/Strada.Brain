//! winston's File transport as the app configures it: `maxsize` 10 MB, `maxFiles` 5,
//! `tailable`, `zippedArchive`. The file that reaches the size is gzipped to `<name>1<ext>.gz`
//! and the older archives move up; the live file keeps its name.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use sb_js::path;

use super::LoggerError;
use crate::node_fs;

const MAX_SIZE: u64 = 10 * 1024 * 1024;
const MAX_FILES: u32 = 5;

pub(super) struct RotatingFile {
    dir: PathBuf,
    stem: String,
    ext: String,
    size: u64,
    /// `None` once the file cannot be opened: the lines are then dropped.
    file: Option<File>,
}

impl RotatingFile {
    pub(super) fn open(full: PathBuf) -> Result<Self, LoggerError> {
        let full = full.to_string_lossy().into_owned();
        let name = path::basename(&full);
        let ext = path::extname(&full);
        let mut log = Self {
            // Node names the folder as it resolves it: `\` on Windows.
            dir: if cfg!(windows) {
                path::join(&[&path::dirname(&full)]).into()
            } else {
                path::dirname(&full).into()
            },
            stem: name.strip_suffix(ext).unwrap_or(name).to_owned(),
            ext: ext.to_owned(),
            size: 0,
            file: None,
        };
        if !log.dir.exists() {
            node_fs::make_dirs(&log.dir).map_err(failed("mkdir", &log.dir))?;
        }
        match fs::metadata(log.live()) {
            Ok(meta) => {
                log.size = meta.len();
                if log.size >= MAX_SIZE {
                    log.rotate()?;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed("stat", &log.live())(e)),
        }
        log.reopen();
        Ok(log)
    }

    fn live(&self) -> PathBuf {
        self.dir.join(format!("{}{}", self.stem, self.ext))
    }

    fn archive(&self, number: Option<u32>) -> PathBuf {
        let number = number.map(|n| n.to_string()).unwrap_or_default();
        self.dir
            .join(format!("{}{number}{}.gz", self.stem, self.ext))
    }

    fn reopen(&mut self) {
        self.file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.live())
            .ok();
    }

    /// The error is one that ends the process; no line reaches the file after it.
    pub(super) fn write(&mut self, line: &str) -> Option<LoggerError> {
        let file = self.file.as_mut()?;
        if file.write_all(line.as_bytes()).is_err() {
            return None;
        }
        #[allow(clippy::disallowed_methods)] // bytes on disk, as `Buffer.byteLength` counts them
        {
            self.size += line.len() as u64;
        }
        if self.size >= MAX_SIZE {
            self.file = None;
            if let Err(error) = self.rotate() {
                return Some(error);
            }
            self.reopen();
        }
        None
    }

    /// Compresses the live file away and moves the archives up. A live file that cannot be
    /// removed stays and keeps growing; the next line tries again.
    fn rotate(&mut self) -> Result<(), LoggerError> {
        let live = self.live();
        if live.exists() {
            compress(&live, &self.archive(None))?;
            if fs::remove_file(&live).is_err() {
                return Ok(());
            }
        }
        self.size = 0;
        // `<name>3.gz` to `<name>4.gz` and down; a rename that fails ends the shifting.
        for number in (2..MAX_FILES).rev() {
            let from = self.archive(Some(number - 1));
            if from.exists() && crate::node_fs::rename(from, self.archive(Some(number))).is_err() {
                break;
            }
        }
        let _ = crate::node_fs::rename(self.archive(None), self.archive(Some(1)));
        Ok(())
    }
}

fn compress(live: &Path, archive: &Path) -> Result<(), LoggerError> {
    let mut input = File::open(live).map_err(failed("open", live))?;
    let output = node_fs::create(archive).map_err(failed("open", archive))?;
    let mut zipped = GzEncoder::new(output, Compression::default());
    io::copy(&mut input, &mut zipped)
        .and_then(|_| zipped.finish())
        .map(|_| ())
        .map_err(|source| LoggerError::File {
            syscall: "write",
            path: None,
            source,
        })
}

fn failed<'a>(syscall: &'static str, path: &'a Path) -> impl Fn(io::Error) -> LoggerError + 'a {
    move |source| LoggerError::File {
        syscall,
        path: Some(path.to_owned()),
        source,
    }
}

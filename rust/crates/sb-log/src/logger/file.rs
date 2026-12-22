//! winston's File transport as the app configures it: `maxsize` 10 MB, `maxFiles` 5,
//! `tailable`, `zippedArchive`. The file that reaches the size is gzipped to `<name>1<ext>.gz`
//! and the older archives move up; the live file keeps its name.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

use flate2::Compression;
use flate2::write::GzEncoder;
use sb_js::path;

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
    pub(super) fn open(full: PathBuf) -> io::Result<Self> {
        let full = full.to_string_lossy().into_owned();
        let name = path::basename(&full);
        let ext = path::extname(&full);
        let mut log = Self {
            dir: path::dirname(&full).into(),
            stem: name.strip_suffix(ext).unwrap_or(name).to_owned(),
            ext: ext.to_owned(),
            size: 0,
            file: None,
        };
        fs::create_dir_all(&log.dir)?;
        match fs::metadata(log.live()) {
            Ok(meta) => {
                log.size = meta.len();
                if log.size >= MAX_SIZE {
                    log.rotate();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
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

    pub(super) fn write(&mut self, line: &str) {
        let Some(file) = &mut self.file else {
            return;
        };
        if file.write_all(line.as_bytes()).is_err() {
            return;
        }
        #[allow(clippy::disallowed_methods)] // bytes on disk, as `Buffer.byteLength` counts them
        {
            self.size += line.len() as u64;
        }
        if self.size >= MAX_SIZE {
            self.file = None;
            self.rotate();
            self.reopen();
        }
    }

    /// Compresses the live file away. When it cannot be, it stays and keeps growing.
    fn rotate(&mut self) {
        if self.compress().is_err() {
            return;
        }
        self.size = 0;
        // `<name>3.gz` to `<name>4.gz` and down; a rename that fails ends the shifting.
        for number in (2..MAX_FILES).rev() {
            let from = self.archive(Some(number - 1));
            if from.exists() && fs::rename(from, self.archive(Some(number))).is_err() {
                break;
            }
        }
        let _ = fs::rename(self.archive(None), self.archive(Some(1)));
    }

    fn compress(&self) -> io::Result<()> {
        let mut input = File::open(self.live())?;
        let output = File::create(self.archive(None))?;
        let mut zipped = GzEncoder::new(output, Compression::default());
        io::copy(&mut input, &mut zipped)?;
        zipped.finish()?;
        fs::remove_file(self.live())
    }
}

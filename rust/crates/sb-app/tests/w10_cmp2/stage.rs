//! One side's run as a script sees it: the daemon in one or more lives on a clock the script
//! moves, and after every step what the daemon did in it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sb_js::json::Value;
use sb_replay::TempDir;
use sb_replay::shadow::{Bench, Effects, Input, Running, ShadowError, Side};

use super::normal::Normalizer;
use super::script::{Web, settle};
use super::{times, world};

/// 2030-01-01T06:00:00Z, where every scenario starts.
pub const T0: u64 = 1_893_477_600_000;
pub const MINUTE: u64 = 60_000;
pub const HOUR: u64 = 60 * MINUTE;

/// How long of the moved clock the daemon says nothing before it is at rest.
const QUIET: Duration = Duration::from_secs(3);

/// How many times longer a thread takes here than one which has a processor to itself: what of
/// a short spin it was kept from running. At most 16.
fn slowness() -> f64 {
    let started = Instant::now();
    let mut last = started;
    let mut away = Duration::ZERO;
    while started.elapsed() < Duration::from_millis(200) {
        let now = Instant::now();
        if now - last > Duration::from_millis(1) {
            away += now - last;
        }
        last = now;
    }
    let whole = last - started;
    let slow = whole.as_secs_f64() / (whole - away).as_secs_f64().max(0.001);
    // An idle machine's clock runs at the real rate, to the millisecond.
    if slow < 1.25 { 1.0 } else { slow.min(16.0) }
}

/// A state is waited for up to 60 s at a time: on a loaded machine, several times.
fn patiently<T>(
    running: &mut Running<'_>,
    mut wait: impl FnMut(&mut Running<'_>) -> Result<T, ShadowError>,
) -> Result<T, ShadowError> {
    let mut left = 6;
    loop {
        match wait(running) {
            Err(_) if left > 0 && !running.crashed() => left -= 1,
            done => return done,
        }
    }
}

/// `T0` plus hours and minutes.
pub const fn at(hours: u64, minutes: u64) -> u64 {
    T0 + hours * HOUR + minutes * MINUTE
}

pub const CLOCK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/w10_cmp2/clock.mjs");

/// The original, run from the invented install so that its install root is the port's, with
/// the moved clock.
pub fn original(bench: &Bench) -> Side {
    let install = format!("{}/install", bench.root());
    let mut side = Side::original("src/index.ts");
    side.args.pop();
    side.args.extend(
        [
            "--preserve-symlinks",
            "--preserve-symlinks-main",
            "--import",
            CLOCK,
        ]
        .map(Into::into),
    );
    side.args.push(format!("{install}/src/index.ts").into());
    side
}

pub fn port_side() -> Side {
    world::port_side()
}

/// What one side did: a list of named sections, in the order of the steps.
pub type Steps = Vec<(String, Vec<String>)>;

pub struct Record {
    pub steps: Steps,
    /// What the last life left.
    pub effects: Effects,
}

/// The side of one scenario.
pub struct Stage<'a> {
    pub bench: &'a Bench,
    pub side: Side,
    pub input: Input,
    pub web: u16,
    ctl: TempDir,
    /// Where the virtual clock stands, as of the last answer.
    pub now: u64,
    normalizer: Normalizer,
    steps: Steps,
    rows: HashMap<String, usize>,
    life: usize,
}

pub fn places(bench: &Bench, web: u16) -> Vec<(String, &'static str)> {
    vec![
        (format!("{}/install/src", bench.root()), "<src>"),
        (format!("{}/src", world::repository()), "<src>"),
        (world::repository(), "<repo>"),
        (bench.root(), "<root>"),
        (bench.sink_origin().expect("a sink"), "<sink>"),
        (web.to_string(), "<web>"),
    ]
}

impl<'a> Stage<'a> {
    pub fn new(bench: &'a Bench, side: Side, input: Input, web: u16) -> Stage<'a> {
        Stage {
            normalizer: Normalizer::new(places(bench, web)),
            bench,
            side,
            input,
            web,
            ctl: TempDir::new().expect("a folder"),
            now: T0,
            steps: Vec::new(),
            rows: HashMap::new(),
            life: 0,
        }
    }

    /// One life of the daemon, from `self.now` on the clock: started, driven by `script`, and
    /// stopped with SIGTERM.
    pub fn life(
        &mut self,
        script: impl FnOnce(&mut Life<'_, '_, 'a>) -> Result<(), ShadowError>,
    ) -> Result<Effects, ShadowError> {
        self.life += 1;
        let file = self.ctl.join("clock");
        for suffix in ["", ".ack", ".tmp"] {
            let _ = std::fs::remove_file(format!("{file}{suffix}"));
        }
        let mut input = self.input.clone();
        input.env.retain(|(name, _)| !name.starts_with("SB_CLOCK_"));
        input.env.push(("SB_CLOCK_FILE".to_owned(), file.clone()));
        let slow = slowness();
        input
            .env
            .push(("SB_CLOCK_RATE".to_owned(), (1.0 / slow).to_string()));
        input
            .env
            .push(("SB_CLOCK_START".to_owned(), self.now.to_string()));
        let (bench, side) = (self.bench, self.side.clone());
        let start = self.now;
        let seeds = self.life == 1;
        let body = |running: &mut Running<'_>| {
            let mut life = Life {
                stage: self,
                running,
                web: None,
                file: PathBuf::from(file),
                start,
                started: Instant::now(),
                slow,
                jumped: 0,
                slept: 0,
                asked: 0,
                said: 0,
                sent: 0,
                heard: 0,
            };
            script(&mut life)?;
            // What the daemon still says on its way out belongs to the life, not to a step.
            life.stage.now = life.time();
            Ok(())
        };
        // The first life writes the files; the later ones find what was left.
        if seeds {
            bench.drive(&side, &input, body)
        } else {
            bench.drive_here(&side, &input, None, body)
        }
    }

    pub fn finish(self, effects: Effects) -> Record {
        Record {
            steps: self.steps,
            effects,
        }
    }
}

pub struct Life<'s, 'r, 'a> {
    pub stage: &'s mut Stage<'a>,
    pub running: &'s mut Running<'r>,
    pub web: Option<Web>,
    file: PathBuf,
    /// The virtual time this life began at, and when.
    start: u64,
    started: Instant,
    /// How many times slower than the machine's the moved clock of this life runs.
    slow: f64,
    jumped: u64,
    /// What the wall clock alone is ahead of the timers.
    slept: u64,
    asked: u64,
    /// How much of the output, the requests and the frames earlier steps took.
    said: usize,
    sent: usize,
    heard: usize,
}

impl Life<'_, '_, '_> {
    /// The virtual time now.
    pub fn time(&self) -> u64 {
        let run = self.started.elapsed().as_secs_f64() / self.slow;
        self.start + self.jumped + self.slept + (run * 1000.0) as u64
    }

    pub fn open(&mut self) -> Result<(), ShadowError> {
        let port = self.stage.web;
        self.web = Some(patiently(self.running, |running| Web::open(running, port))?);
        self.rest()
    }

    /// Moves the clock to `target` in one leap, if it is not there yet, and waits until the
    /// daemon is at rest.
    pub fn to(&mut self, target: u64) -> Result<(), ShadowError> {
        let now = self.time();
        assert!(
            target > now,
            "the clock only goes forward: {target} <= {now}"
        );
        self.jumped += target - now;
        self.tell()
    }

    /// Moves the wall clock alone to `target`, as a machine whose timers stood still while it
    /// slept, and waits until the daemon is at rest.
    pub fn sleep_to(&mut self, target: u64) -> Result<(), ShadowError> {
        let now = self.time();
        assert!(
            target > now,
            "the clock only goes forward: {target} <= {now}"
        );
        self.slept += target - now;
        self.tell()
    }

    /// Writes where the clock stands, and waits for the daemon's answer and its rest.
    fn tell(&mut self) -> Result<(), ShadowError> {
        self.asked += 1;
        let temporary = self.file.with_extension("tmp");
        let said = format!("{} {} {}", self.jumped, self.asked, self.slept);
        std::fs::write(&temporary, said)?;
        std::fs::rename(&temporary, &self.file)?;
        let ack = self.file.with_extension("ack");
        let wanted = format!("{} ", self.asked);
        self.running.wait_for("the moved clock", |_| {
            std::fs::read_to_string(&ack).is_ok_and(|said| said.starts_with(&wanted))
        })?;
        self.rest()
    }

    /// Writes into a database of the home, as a state of an earlier run would be there.
    pub fn sql(&self, database: &str, statement: &str) -> Result<(), ShadowError> {
        let file = format!("{}/home/memory/{database}", self.stage.bench.root());
        let connection = sb_sqlite::open_database(&file).map_err(std::io::Error::other)?;
        let statement = statement.replace("<root>", &self.stage.bench.root());
        sb_sqlite::exec(&connection, &statement).map_err(std::io::Error::other)?;
        Ok(())
    }

    /// The clock moved to `after` milliseconds past the start of this life.
    pub fn after(&mut self, after: u64) -> Result<(), ShadowError> {
        self.to(self.start + after)
    }

    /// Waits until the daemon is at rest. On a loaded machine it is silent for longer in the
    /// middle of its work, so there the silence has to last longer.
    pub fn rest(&mut self) -> Result<(), ShadowError> {
        let quiet = QUIET.mul_f64(self.slow);
        let web = &mut self.web;
        let mut seen = (0, 0, 0);
        let mut since = Instant::now();
        loop {
            // It reads the frames too, which also answers the portal's pings.
            patiently(self.running, |running| match web {
                Some(web) => web.rest(running),
                None => settle(running),
            })?;
            let now = (
                self.running.stdout().len(),
                self.running.requests().len(),
                web.as_ref().map_or(0, |w| w.frames.len()),
            );
            if now != seen {
                seen = now;
                since = Instant::now();
            }
            // One of those waits is a silence of `QUIET` already.
            if since.elapsed() + QUIET.mul_f64(1.2) >= quiet {
                return Ok(());
            }
        }
    }

    /// A chat message, and the wait for `answer` among the frames.
    pub fn say(&mut self, text: &str, id: &str, answer: &str) -> Result<(), ShadowError> {
        let web = self.web.as_mut().expect("opened");
        web.say(&text.into(), id, self.running)?;
        web.until(self.running, "the answer", |f| f.contains(answer))?;
        self.rest()
    }

    /// Ends a step: what was new in it, under its name.
    pub fn step(&mut self, name: &str) -> Result<(), ShadowError> {
        let head = format!("life {} {name}", self.stage.life);
        let stdout = self.running.stdout();
        // Only whole lines: the rest comes with the next step.
        let end = stdout.rfind('\n').map_or(0, |at| at + 1);
        let said = stdout.get(self.said.min(end)..end).unwrap_or_default();
        let mut times = times::of_log(said);
        let log: Vec<String> = said
            .lines()
            .map(|line| self.stage.normalizer.text(line))
            .collect();
        self.said = end;
        let requests = self.running.requests();
        let sent: Vec<String> = requests
            .iter()
            .skip(self.sent)
            .map(|r| {
                self.stage.normalizer.text(&format!(
                    "{} {} {}",
                    r.method,
                    r.target,
                    String::from_utf8_lossy(&r.body)
                ))
            })
            .collect();
        let bodies = requests.iter().skip(self.sent).map(|r| &r.body);
        times.extend(times::of_texts(
            "requests",
            bodies.map(|body| String::from_utf8_lossy(body)),
        ));
        self.sent = requests.len();
        let frames: Vec<String> = match &self.web {
            Some(web) => web
                .frames
                .iter()
                .skip(self.heard)
                .map(|f| self.stage.normalizer.text(f))
                .collect(),
            None => Vec::new(),
        };
        let heard = self.web.iter().flat_map(|web| web.frames.iter());
        times.extend(times::of_texts(
            "frames",
            heard.skip(self.heard).map(|f| f.as_str().into()),
        ));
        self.heard = self.web.as_ref().map_or(0, |w| w.frames.len());
        let (gone, new) = self.row_changes(&mut times)?;
        for (what, lines) in [
            ("lines of strada-brain.log", log),
            ("requests", sent),
            ("frames", frames),
            ("rows gone", gone),
            ("rows new", new),
            ("calls", self.calls()),
            (times::SECTION, times),
        ] {
            self.stage.steps.push((format!("{head}: {what}"), lines));
        }
        Ok(())
    }

    /// What the fake programs were asked since the last step.
    fn calls(&mut self) -> Vec<String> {
        let file = format!("{}/home/calls.log", self.stage.bench.root());
        let said = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        said.lines()
            .map(|line| self.stage.normalizer.text(line))
            .collect()
    }

    /// The rows of every database that went and came since the last step.
    fn row_changes(
        &mut self,
        times: &mut Vec<String>,
    ) -> Result<(Vec<String>, Vec<String>), ShadowError> {
        let folder = format!("{}/home", self.stage.bench.root());
        let mut now: HashMap<String, usize> = HashMap::new();
        for file in databases(Path::new(&folder)) {
            let name = file
                .strip_prefix(&folder)
                .unwrap_or(&file)
                .to_string_lossy()
                .into_owned();
            for row in rows(&file).map_err(std::io::Error::other)? {
                *now.entry(format!("{name} {row}")).or_default() += 1;
            }
        }
        let before = std::mem::replace(&mut self.stage.rows, now);
        let now = &self.stage.rows;
        let missing = |from: &HashMap<String, usize>, than: &HashMap<String, usize>| {
            let mut out = Vec::new();
            for (row, count) in from {
                for _ in than.get(row).copied().unwrap_or(0)..*count {
                    out.push(row.clone());
                }
            }
            out
        };
        let (gone, new) = (missing(&before, now), missing(now, &before));
        times.extend(times::of_rows(&new));
        let mut normal = |mut rows: Vec<String>| {
            // By their text with the random ids blotted out, so that an id decides no order.
            rows.sort_by_cached_key(|r| (blot(r), r.clone()));
            let mut out: Vec<String> = rows
                .iter()
                .map(|r| row(&mut self.stage.normalizer, r))
                .collect();
            out.sort();
            out
        };
        let gone = normal(gone);
        Ok((gone, normal(new)))
    }
}

/// One row, `database table | values`, normalised as the values alone are, so that the rules
/// of the first comparison that begin at a row's start hold.
fn row(normalizer: &mut Normalizer, row: &str) -> String {
    let Some((table, values)) = row.split_once(" | ") else {
        return row.to_owned();
    };
    let mut values: Vec<String> = values.split(" | ").map(str::to_owned).collect();
    // The process that holds the budget.
    if table.ends_with("budget_owners")
        && let Some(pid) = values.get_mut(1)
    {
        *pid = "<pid>".to_owned();
    }
    // A score decayed by the milliseconds that really passed: three places of it.
    if table.ends_with("memory_decay")
        && let Some(score) = values.get_mut(1)
        && let Ok(number) = score.parse::<f64>()
    {
        *score = format!("{number:.3}");
    }
    format!("{table} | {}", normalizer.text(&values.join(" | ")))
}

/// `text` with every random id written as one mark.
fn blot(text: &str) -> String {
    const ID: &str = r"hist_[a-z]+_[0-9a-z]{10}_[0-9a-f]{8}|goal_\d{13}_[0-9a-f]{8}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|task_[0-9a-f]{8}";
    let mut ids = sb_js::Regex::new(ID, "g").expect("a pattern");
    ids.replace_with(text, |_| "#".to_owned()).expect("ids")
}

fn databases(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(databases(&path));
        } else if path.extension().is_some_and(|e| e == "db") {
            out.push(path);
        }
    }
    out
}

/// `table | values` of every row. The text indexes' own tables are left to the final
/// comparison: their segments are binary and hang on the order of merges.
fn rows(file: &Path) -> Result<Vec<String>, String> {
    let name = file.to_string_lossy();
    let connection = sb_sqlite::open_database(&name).map_err(|e| e.to_string())?;
    let dump = sb_replay::schema::dump(|sql| {
        sb_sqlite::all(&connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect::<Vec<_>>())
            .map_err(|e| e.to_string())
    })?;
    let mut out = Vec::new();
    if let Some(Value::Object(tables)) = dump.get("tables") {
        for (table, held) in tables.iter() {
            let table = table.to_string_lossy();
            if table.contains("_fts") {
                continue;
            }
            for row in held
                .get("rows")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Value::Object(row) = row else { continue };
                let values: Vec<String> = (0usize..)
                    .map_while(|i| {
                        let shown = row.get(format!("q{i}").as_str())?.as_str()?;
                        Some(shown.to_string_lossy())
                    })
                    .collect();
                out.push(format!("{table} | {}", values.join(" | ")));
            }
        }
    }
    Ok(out)
}

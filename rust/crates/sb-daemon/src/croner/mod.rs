//! `croner` 10.0.1, as far as the daemon calls it: `new Cron(pattern, { timezone, paused: true })`,
//! `match`, `nextRun` and `msToNext`. What runs a job is with the digest reporter.

mod date;
mod pattern;

pub use date::Zoned;

use date::CronDate;
use pattern::Pattern;

/// What `croner` throws; `Display` is its message.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct CronError {
    /// `error.name`.
    pub name: &'static str,
    pub message: String,
}

impl CronError {
    fn new(name: &'static str, message: impl Into<String>) -> Self {
        CronError {
            name,
            message: message.into(),
        }
    }

    fn type_error(message: impl Into<String>) -> Self {
        Self::new("TypeError", message)
    }
}

/// A parsed expression in a time zone. Instants are a `Date`'s milliseconds.
pub struct Cron {
    zone: Zoned,
    pattern: Pattern,
    /// Set for a date and time in place of an expression: it falls once.
    once: Option<CronDate>,
}

impl Cron {
    /// `timezone` absent or empty is the process's zone. A zone the system does not know is
    /// refused at the first look, not here.
    pub fn new(expression: &str, timezone: Option<&str>) -> Result<Self, CronError> {
        let zone = Zoned::new(timezone.filter(|name| !name.is_empty()));
        // A `:` makes the text a date and time, when something stands before it.
        let (pattern, once) = if expression.find(':').is_some_and(|at| at > 0) {
            let once = CronDate::from_text(expression, &zone)?;
            (Pattern::parse("* * * * *")?, Some(once))
        } else {
            (Pattern::parse(expression)?, None)
        };
        Ok(Cron {
            zone,
            pattern,
            once,
        })
    }

    /// `match(date)`.
    pub fn matches(&self, at: f64) -> Result<bool, CronError> {
        let mut date = CronDate::from_time(at, &self.zone)?;
        date.ms = 0;
        if let Some(once) = &self.once {
            let mut once = once.clone();
            once.ms = 0;
            return Ok(date.time(&self.zone)? == once.time(&self.zone)?);
        }
        date.matches(&self.pattern)
    }

    /// `msToNext()`: from now to the occurrence after now. Now is read through the wall clock of
    /// the process, so in an hour that clock shows twice it is taken for the earlier one.
    pub fn ms_to_next(&self, now: f64) -> Result<Option<f64>, CronError> {
        let next = self.next_run(now)?;
        Ok(next.map(|next| next - date::read_locally(now)))
    }

    /// `nextRun(from)`: the first occurrence after `from`.
    pub fn next_run(&self, from: f64) -> Result<Option<f64>, CronError> {
        let after = CronDate::from_time(from, &self.zone)?;
        if let Some(once) = &self.once {
            let at = once.time(&self.zone)?;
            return Ok((at > after.time(&self.zone)?).then_some(at));
        }
        match after.increment(&self.pattern)? {
            Some(next) => Ok(Some(next.time(&self.zone)?)),
            None => Ok(None),
        }
    }
}

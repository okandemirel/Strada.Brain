//! The crash run: a side is stopped at a named point and killed there, and each side then takes
//! over what it left. It is a process that dies, not a machine that loses power: what was
//! written is in the files, flushed or not.
//!
//! Points (see `crate::crash` and `node/crash.mjs`): the statements of a database on both
//! sides (`before sql ...`, `after sql ...`), the file operations of the original, and any
//! name a program calls itself. A point the port is to stop at has to be one it raises.

use super::{Bench, Effects, Input, ShadowError, Side, differences};
use crate::Difference;

#[derive(Clone, Debug)]
pub struct Crash {
    /// The start of the point's name.
    pub at: String,
    /// Which time it is reached that stops, from 1.
    pub nth: u32,
}

impl Crash {
    pub fn at(point: &str, nth: u32) -> Crash {
        Crash {
            at: point.to_owned(),
            nth,
        }
    }
}

/// Both sides crashed and both recovering: four runs.
#[derive(Debug)]
pub struct Matrix {
    /// Where the port left something else than the original at the point.
    pub at_crash: Vec<Difference>,
    /// Where the three crashes after the first one stopped: the original once more, then the
    /// port twice. The first is `crashed.stopped_at`.
    pub stopped_at: Vec<String>,
    /// Where a recovery ended otherwise than the original recovering from the original.
    pub recovered: Vec<Difference>,
    /// What the original left at the point.
    pub crashed: Effects,
    /// The original recovering from the original.
    pub recovery: Effects,
}

impl Bench {
    /// Runs `side` from the files of `input` and kills it at the point: what is there then.
    pub fn crash(&self, side: &Side, input: &Input, crash: &Crash) -> Result<Effects, ShadowError> {
        self.seed(input)?;
        self.rewind_sink();
        let ran = self.process(side, input, Some(crash))?;
        self.effects(ran)
    }

    /// Crashes each side on `input` at the point and lets each side run `recovery` on what is
    /// left. Each pair gets a crash of its own, so that a recovery sees real remains, not a
    /// copy of them.
    pub fn matrix(
        &self,
        original: &Side,
        port: &Side,
        input: &Input,
        crash: &Crash,
        recovery: &Input,
    ) -> Result<Matrix, ShadowError> {
        let labelled = |label: String, found: Vec<Difference>| {
            found.into_iter().map(move |mut d| {
                d.path = format!("{label}: {}", d.path);
                d
            })
        };
        let crashed = self.crash(original, input, crash)?;
        let baseline = self.resume(original, recovery)?;
        let mut at_crash = Vec::new();
        let mut recovered = Vec::new();
        let mut stopped_at = Vec::new();
        let sides = [("the original", original), ("the port", port)];
        for (first, one) in sides {
            for (second, other) in sides {
                if first == sides[0].0 && second == sides[0].0 {
                    continue;
                }
                let left = self.crash(one, input, crash)?;
                stopped_at.extend(left.stopped_at.clone());
                at_crash.extend(labelled(
                    format!("crash of {first}"),
                    differences(&crashed, &left),
                ));
                let ended = self.resume(other, recovery)?;
                recovered.extend(labelled(
                    format!("{second} after a crash of {first}"),
                    differences(&baseline, &ended),
                ));
            }
        }
        Ok(Matrix {
            at_crash,
            stopped_at,
            recovered,
            crashed,
            recovery: baseline,
        })
    }
}

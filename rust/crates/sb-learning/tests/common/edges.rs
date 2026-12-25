//! The steps that only `record-edges.ts` has.

use std::path::Path;

use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::storage::json_records::strings;

use super::{Answer, World, failed, many, nothing};

/// `ids` and `count` ids of nothing.
pub fn and_none(mut ids: Vec<String>, count: f64) -> Vec<String> {
    ids.extend((0..count as usize).map(|i| format!("none{i}")));
    ids
}

impl World {
    /// `$T` is the case's folder and `$PID` this process.
    fn here(&self, text: &str) -> String {
        text.replace("$T", &self.root.path())
            .replace("$PID", &std::process::id().to_string())
    }

    pub fn edge_step(&mut self, op: &str, args: &[Value]) -> Option<Answer> {
        let word = |i: usize| {
            args.get(i)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };
        let s = &self.storage;
        Some(match op {
            "at" => {
                self.path = self.here(&word(0));
                self.storage = World::storage_at(&self.db, &self.root, &self.path);
                Ok(Value::Null)
            }
            "write" => {
                let to = self.here(&word(0));
                std::fs::create_dir_all(Path::new(&to).parent().unwrap()).unwrap();
                std::fs::write(&to, self.here(&word(1))).unwrap();
                Ok(Value::Null)
            }
            "exists" => Ok(Path::new(&self.here(&word(0))).exists().into()),
            "list" => {
                let names = sb_js::dir::read_dir_sorted(self.here(&word(0))).unwrap();
                Ok(many(names, |e| e.name.as_str().into()))
            }
            "prepare" => {
                let handle = self.db.open(&self.path).unwrap();
                let sql = word(0);
                self.db
                    .with(&handle, move |c| sb_sqlite::exec(c, &sql))
                    .unwrap();
                self.db.close(&handle).unwrap();
                Ok(Value::Null)
            }
            "markMany" => {
                let count = args[2].as_number().unwrap();
                let ids = and_none(strings(Some(&args[1])), count);
                nothing(match word(0).as_str() {
                    "markTrajectoriesProcessed" => s.mark_trajectories_processed(&ids),
                    _ => s.mark_observations_processed(&ids),
                })
                .map_err(failed)
            }
            "applyOutcome" => nothing(s.get_instinct(&word(0)).and_then(|found| {
                let Some(mut found) = found else {
                    return Ok(());
                };
                found.stats.times_applied = 7.0;
                found.stats.success_rate = 0.875;
                found.confidence = 0.625;
                s.update_instinct(&found)
            }))
            .map_err(failed),
            _ => return None,
        })
    }
}

//! What `strada status` of the original says of campaign rows nothing writes
//! (`fixtures/sb-web/W12-WEB1/status.ts`).
#![allow(clippy::unwrap_used)]

mod w10_set1_world;

use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_app::core::status_report::{GatherOptions, gather_status_report, render_status_report};
use sb_js::json::{self, Value};
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_replay::TempDir;
use sb_rt::Task;
use sb_sqlite::Db;
use w10_set1_world::settled;

/// No daemon answers: the read-out asks nothing of this machine.
struct Refused;

impl Fetch for Refused {
    fn fetch(&self, _url: &str, _init: RequestInit) -> Task<Result<Response, Thrown>> {
        settled(Err(Thrown::type_error("refused")))
    }
}

#[test]
fn odd_campaign_rows_are_read_as_the_original_reads_them() {
    let text = sb_replay::fixture_str!("sb-web/W12-WEB1/status.json");
    let recorded = json::parse(text).unwrap();
    let now = recorded.get("now").and_then(Value::as_number).unwrap();
    let mut wrong = Vec::new();
    for case in recorded.get("cases").and_then(Value::as_array).unwrap() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        let path = format!("{dir}/campaigns.db");
        let db = Db::spawn().unwrap();
        CampaignStorage::new(
            db.clone(),
            &path,
            CampaignStorageOptions { read_only: false },
        )
        .unwrap()
        .close()
        .unwrap();
        let handle = db.open(&path).unwrap();
        for statement in case.get("statements").and_then(Value::as_array).unwrap() {
            let statement = statement.as_str().unwrap().to_string_lossy();
            // A row the table refuses is not there on either side.
            let _ = db.with(&handle, move |c| sb_sqlite::exec(c, &statement));
        }
        db.close(&handle).unwrap();
        let options = GatherOptions {
            memory_db_path: dir.clone(),
            install_root: dir.clone(),
            now: Some(now),
            fetch: Some(Rc::new(Refused)),
            ..GatherOptions::default()
        };
        let report = sb_rt::run(async move { gather_status_report(&options).await }).unwrap();
        let got = render_status_report(&report).map(|lines| {
            let lines = lines.into_iter().filter(|line| {
                let line = line.to_string_lossy();
                line.starts_with("Campaign") || line.starts_with("Last campaign")
            });
            Value::Array(lines.map(Value::from).collect())
        });
        let got = match got {
            Ok(lines) => json::stringify(&lines).unwrap(),
            Err(error) => format!("threw {error}"),
        };
        let want = match case.get("lines") {
            Some(lines) => json::stringify(lines).unwrap(),
            None => format!(
                "threw {}",
                case.get("error")
                    .and_then(Value::as_str)
                    .unwrap()
                    .to_string_lossy()
            ),
        };
        let name = case.get("name").and_then(Value::as_str).unwrap();
        // The folder is this run's own.
        let got = got.replace(&dir, "<DIR>");
        if got != want {
            wrong.push(format!(
                "{}\n  want {want}\n  got  {got}",
                name.to_string_lossy()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

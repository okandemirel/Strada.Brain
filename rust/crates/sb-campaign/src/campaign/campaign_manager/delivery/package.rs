//! `report`: the durable delivery package kept beside the report.

use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::StorageError;
use sb_acceptance::campaign::delivery_package::{
    DeliveryCampaignFacts, DeliveryError, DeliveryFactSources, DeliveryPackageFacts,
    DeliveryPackageStore, DeliveryPackageView, DeliverySpendReading, SelectedFrame,
    assemble_delivery_package, gather_delivery_package_facts,
};
use sb_acceptance::campaign::model::Campaign;
use sb_acceptance::campaign::visual_conformance::select_gameplay_frame;
use sb_codeintel::intelligence::framework::process::exec_file_sync;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::path::join;
use sb_records::history::project_history::ProjectHistoryVersion;
use sb_records::history::project_history_recorder::{
    ProjectHistoryRecorderInput, ProjectHistoryRecorderOwner, safe_record_project_history,
};

use super::super::manager::warn;
use super::super::{CampaignCell, CampaignManager};
use super::history::HowToRun;
use crate::Error;

/// How many packages the portal's card is handed when it names no limit.
const DESCRIBE_LIMIT: f64 = 10.0;

impl CampaignManager {
    /// Opened once, beside the evidence ledger; a store that cannot open is nothing and says
    /// why.
    pub(crate) fn package_store(&self) -> Option<Rc<DeliveryPackageStore>> {
        if let Some(opened) = self.delivery_packages.borrow().as_ref() {
            return opened.clone();
        }
        let path = join(&[&self.project_root, ".strada", "delivery-packages.db"]);
        let opened = match DeliveryPackageStore::new(&self.db, &path) {
            Ok(store) => Some(Rc::new(store)),
            Err(error) => {
                let why = error.to_string();
                warn(
                    "The delivery-package store could not be opened",
                    [("error", why.as_str().into())],
                );
                *self.package_store_note.borrow_mut() = Some(format!(
                    "the delivery-package store could not be opened ({why})"
                ));
                None
            }
        };
        *self.delivery_packages.borrow_mut() = Some(opened.clone());
        opened
    }

    /// Assemble this campaign's delivery package and keep it. Returns the report line that
    /// names it.
    pub(crate) async fn store_delivery_package(
        &self,
        campaign: &CampaignCell,
        how_to_run: &HowToRun,
    ) -> JsString {
        let Some(store) = self.package_store() else {
            let note = self.package_store_note.borrow().clone();
            let note = note.unwrap_or_else(|| "no reason recorded".into());
            return format!(
                "⚠️ No delivery package was stored ({note}) — this report is the only copy."
            )
            .into();
        };
        let snapshot = campaign.with(|c| c.campaign.clone());
        match self.store_in(&store, &snapshot, how_to_run).await {
            Ok(line) => line,
            Err(error) => {
                let why = error.message();
                warn(
                    "The delivery package could not be stored",
                    [
                        ("id", snapshot.id.as_str().into()),
                        ("error", why.as_str().into()),
                    ],
                );
                format!(
                    "⚠️ The delivery package could NOT be stored ({why}) — this report is the only copy."
                )
                .into()
            }
        }
    }

    async fn store_in(
        &self,
        store: &DeliveryPackageStore,
        campaign: &Campaign,
        how_to_run: &HowToRun,
    ) -> Result<JsString, Error> {
        let facts = self.delivery_package_facts(campaign, how_to_run)?;
        let stored = store
            .put(&assemble_delivery_package(&facts).map_err(failed)?, None)
            .map_err(failed)?;
        let document = stored.package.document();
        let text = |key: &str| {
            document
                .get(key)
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default()
        };
        let completeness = document.get("completeness");
        let count = |key: &str| match completeness.and_then(|c| c.get(key)) {
            Some(Value::Number(n)) => *n,
            _ => f64::NAN,
        };
        let revision = number_to_string(stored.revision);
        // WHICH BUILD WAS THIS: the history records the revision and the commit the project
        // stood at when the package was assembled.
        let mut summary = text("title").units().to_vec();
        summary.extend(crate::units::units(&format!(
            " — delivery package revision {revision}"
        )));
        let version = ProjectHistoryVersion {
            campaign_revision: Some(format!("pkg-r{revision}").into()),
            commit_sha: Some(self.call_project_revision_async().await?.into()),
        };
        let mut completeness_payload = Object::new();
        for key in ["present", "of", "failed", "missing", "notMeasured"] {
            completeness_payload.insert(key, Value::Number(count(key)));
        }
        let mut payload = Object::new();
        payload.insert("campaignId", Value::from(campaign.id.as_str()));
        payload.insert("campaignState", Value::String(text("campaignState")));
        payload.insert("packageRevision", Value::Number(stored.revision));
        payload.insert(
            "documentSha256",
            Value::from(stored.document_sha256.as_str()),
        );
        payload.insert(
            "gddRevision",
            Value::Number(campaign.gdd_revision.unwrap_or(0.0)),
        );
        payload.insert("completeness", Value::Object(completeness_payload));
        if let Some(task_id) = stored.package.task_id().filter(|t| !t.is_empty()) {
            payload.insert("taskId", Value::String(task_id.clone()));
        }
        safe_record_project_history(
            self.project_history.borrow().as_ref(),
            &ProjectHistoryRecorderInput {
                kind: "delivery".to_owned(),
                summary: JsString::from_units(summary),
                owner: Some(ProjectHistoryRecorderOwner {
                    user_id: Some(campaign.user_id.as_str().into()),
                    ..ProjectHistoryRecorderOwner::default()
                }),
                version: Some(version),
                payload: Some(payload),
                project_id: None,
                dedupe_key: Some(
                    format!(
                        "{}:delivery:{revision}:{}",
                        campaign.id, stored.document_sha256
                    )
                    .into(),
                ),
            },
        )?;
        let n = |key: &str| number_to_string(count(key));
        Ok(format!(
            "**Delivery package** — revision {revision} for {}, on this machine and surviving a restart: \
             {} of {} pieces present, {} failed, {} missing, {} never measured. \
             The portal's campaign card serves it; a piece nobody measured is listed there as unmeasured.",
            campaign.id,
            n("present"),
            n("of"),
            n("failed"),
            n("missing"),
            n("notMeasured"),
        )
        .into())
    }

    /// Every fact the package is made of, read from the store that owns it.
    pub(crate) fn delivery_package_facts(
        &self,
        campaign: &Campaign,
        how_to_run: &HowToRun,
    ) -> Result<DeliveryPackageFacts, Error> {
        let milestone = campaign.milestones.last();
        let mut ledger_rows = None;
        let mut ledger_note = None;
        match (self.ledger(), milestone) {
            (None, _) => {
                ledger_note = Some(
                    "the evidence ledger could not be opened on this machine — no dispatch is recorded for this delivery."
                        .to_owned(),
                );
            }
            (Some(_), None) => {
                ledger_note =
                    Some("this campaign has no sprint to read dispatches for.".to_owned());
            }
            (Some(ledger), Some(milestone)) => {
                match ledger.for_milestone(&campaign.id, &milestone.spec.id) {
                    Ok(rows) => ledger_rows = Some(rows),
                    Err(error) => {
                        ledger_note =
                            Some(format!("the evidence ledger could not be read ({error})."));
                    }
                }
            }
        }
        // stderr is captured: a project that is not a git repository is a fact the package
        // records.
        let git = |args: &[String]| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            exec_file_sync("git", &args, Some(&self.project_root), 20_000, true, &[])
        };
        let stat_size = |path: &str| Ok(std::fs::metadata(path).ok().map(|m| m.len() as f64));
        let select_frame = |root: &str, since: f64| {
            let frame = select_gameplay_frame(root, since)?;
            Ok(SelectedFrame {
                path: frame.path,
                captured_at_ms: frame.captured_at_ms,
                reason: frame.reason,
            })
        };
        let spend = match self.campaign_spend.borrow().clone() {
            Some(read) => read(&campaign.id)
                .map_err(Error::from)?
                .map(|s| DeliverySpendReading {
                    total_usd: s.total_usd,
                    entries: s.entries,
                }),
            None => None,
        };
        gather_delivery_package_facts(
            DeliveryCampaignFacts::from(campaign),
            &DeliveryFactSources {
                project_root: self.project_root.clone(),
                git: Some(&git),
                stat_size: Some(&stat_size),
                select_frame: Some(&select_frame),
                artifact_sha256: None,
                how_to_run_path: how_to_run.path.clone(),
                how_to_run_note: how_to_run.note.clone(),
                ledger_rows,
                ledger_note,
                spend,
                // Every commit this campaign made, across every attempt and milestone.
                owned_commits: Some(
                    campaign
                        .milestones
                        .iter()
                        .flat_map(|m| m.evidence.commits.clone().unwrap_or_default())
                        .collect(),
                ),
                now: None,
            },
        )
        .map_err(failed)
    }

    /// The delivery packages this project holds — what the portal's campaign card renders.
    pub fn describe_delivery_packages(
        &self,
        limit: Option<f64>,
        chat_id: Option<&str>,
    ) -> DeliveryPackageView {
        let note_only = |note: String| DeliveryPackageView {
            note: Some(note),
            ..DeliveryPackageView::default()
        };
        let Some(store) = self.package_store() else {
            let note = self.package_store_note.borrow().clone();
            return note_only(
                note.unwrap_or_else(|| "no delivery-package store is open on this machine".into()),
            );
        };
        self.view_of(&store, limit.unwrap_or(DESCRIBE_LIMIT), chat_id)
            .unwrap_or_else(|error| {
                note_only(format!(
                    "the delivery-package store could not be read ({})",
                    error.message()
                ))
            })
    }

    fn view_of(
        &self,
        store: &DeliveryPackageStore,
        limit: f64,
        chat_id: Option<&str>,
    ) -> Result<DeliveryPackageView, Error> {
        let index = store.index(Some(limit)).map_err(failed)?;
        if index.is_empty() {
            return Ok(DeliveryPackageView {
                index,
                note: Some("no delivery has been packaged on this machine yet".into()),
                ..DeliveryPackageView::default()
            });
        }
        // THE CAMPAIGN THE CARD IS SHOWING, the same one `describeStatus` picks.
        let shown = self
            .find_for_status(chat_id)?
            .map(|c| c.campaign.id.clone());
        let chosen = match &shown {
            Some(id) => store.latest(id).map_err(failed)?,
            None => None,
        };
        let Some(chosen) = chosen else {
            let count = index.len();
            let note = match &shown {
                None => format!(
                    "this project has no campaign to show a package for; {count} package(s) are stored here"
                ),
                Some(id) => {
                    if store.history(id, Some(1.0)).map_err(failed)?.is_empty() {
                        format!(
                            "the campaign shown here ({id}) has no stored delivery package yet; {count} other package(s) are on this machine"
                        )
                    } else {
                        format!(
                            "the package stored for {id} is on disk but its document could not be read"
                        )
                    }
                }
            };
            return Ok(DeliveryPackageView {
                index,
                note: Some(note),
                ..DeliveryPackageView::default()
            });
        };
        Ok(DeliveryPackageView {
            latest: Some(chosen.package),
            latest_revision: Some(chosen.revision),
            latest_stored_at: Some(chosen.stored_at),
            index,
            note: None,
        })
    }
}

/// The store's errors read as the campaign's.
fn failed(error: DeliveryError) -> Error {
    match error {
        DeliveryError::Js(js) => Error::Js(js),
        DeliveryError::Db(db) => Error::from(StorageError::Db(db)),
    }
}

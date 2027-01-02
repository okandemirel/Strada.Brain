//! The campaigns table: saving and finding campaigns.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::StorageError;
use super::codec;
use super::records::StoredCampaign;
use super::row::row_to_campaign;
use super::schema::CampaignStorage;
use crate::campaign::model::{
    ACTIVE_CAMPAIGN_STATES, ArtifactPerf, CampaignState, IndependentReview, PlanCoverage,
    VerifiedSessions,
};

const SAVE_SQL: &str = include_str!("save.sql");

/// `followRequester`'s argument.
#[derive(Clone, Copy, Debug)]
pub struct Requester<'a> {
    pub chat_id: &'a str,
    pub channel_type: &'a str,
    pub user_id: &'a str,
    pub conversation_id: Option<&'a str>,
}

/// Which campaign of a chat a caller takes: the same project is a comparison of resolved paths
/// the caller owns.
pub type Belongs<'a> = Option<&'a dyn Fn(&StoredCampaign) -> bool>;

fn stringify(value: &Value) -> Result<Value, StorageError> {
    json::stringify(value)
        .map(Value::from)
        .map_err(|e| StorageError::Refused(e.to_string()))
}

fn optional<T>(value: Option<T>) -> Value
where
    Value: From<T>,
{
    value.map_or(Value::Null, Value::from)
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Object {
    entries
        .into_iter()
        .filter(|(_, v)| *v != Value::Undefined)
        .collect()
}

fn list<T: Clone + Into<Value>>(items: &[T]) -> Value {
    Value::Array(items.iter().cloned().map(Into::into).collect())
}

pub(crate) fn plan_coverage_value(p: &PlanCoverage) -> Value {
    Value::Object(object([
        ("covered", p.covered.into()),
        ("total", p.total.into()),
        ("uncovered", list(&p.uncovered)),
        ("excluded", list(&p.excluded)),
        ("minMilestones", p.min_milestones.into()),
        ("maxMilestones", p.max_milestones.into()),
    ]))
}

pub(crate) fn independent_review_value(r: &IndependentReview) -> Value {
    let gate = r.gate.as_ref().map(|g| {
        let mode = (
            "mode",
            g.mode.map_or(Value::Undefined, |m| m.as_str().into()),
        );
        let mut entries = [
            ("reopened", list(&g.reopened)),
            ("added", list(&g.added)),
            ("disclosed", list(&g.disclosed)),
            mode,
        ];
        if g.mode_first {
            entries.rotate_right(1);
        }
        Value::Object(object(entries))
    });
    Value::Object(object([
        ("ok", r.ok.into()),
        ("model", r.model.as_str().into()),
        ("text", r.text.clone().into()),
        ("ms", r.ms.into()),
        (
            "error",
            r.error.clone().map_or(Value::Undefined, Value::from),
        ),
        ("gate", gate.unwrap_or(Value::Undefined)),
    ]))
}

fn perf_value(p: &ArtifactPerf) -> Value {
    let number = |v: Option<f64>| v.map_or(Value::Undefined, Value::from);
    Value::Object(object([
        ("avgFps", number(p.avg_fps)),
        ("worstFrameMs", number(p.worst_frame_ms)),
        ("bootSeconds", number(p.boot_seconds)),
    ]))
}

fn by_digest<T>(entries: Option<&Vec<(String, T)>>, value: impl Fn(&T) -> Value) -> Value {
    entries.map_or(Value::Undefined, |entries| {
        Value::Object(
            entries
                .iter()
                .map(|(digest, v)| (digest.as_str(), value(v)))
                .collect(),
        )
    })
}

fn verified_sessions_value(v: &VerifiedSessions) -> Value {
    Value::Object(object([
        ("artifact", v.artifact.as_str().into()),
        ("indices", list(&v.indices)),
        (
            "byArtifact",
            by_digest(v.by_artifact.as_ref(), |indices| list(indices)),
        ),
        (
            "catalogueByArtifact",
            by_digest(v.catalogue_by_artifact.as_ref(), |n| (*n).into()),
        ),
        (
            "perfByArtifact",
            by_digest(v.perf_by_artifact.as_ref(), perf_value),
        ),
    ]))
}

/// The ladder as it is written: the stored JSON where the campaign has not changed what it says.
fn milestones_value(campaign: &StoredCampaign) -> Value {
    let mine = Value::Array(
        campaign
            .milestones
            .iter()
            .map(codec::encode_milestone)
            .collect(),
    );
    match campaign.raw.milestones.as_ref().and_then(Value::as_array) {
        Some(stored) => {
            let base = Value::Array(
                stored
                    .iter()
                    .map(|v| codec::encode_milestone(&codec::decode_milestone(v)))
                    .collect(),
            );
            codec::merge(&Value::Array(stored.to_vec()), &base, &mine)
        }
        None => mine,
    }
}

fn ledger_value(campaign: &StoredCampaign) -> Option<Value> {
    let mine = codec::encode_ledger(campaign.requirements.as_ref()?);
    Some(match campaign.raw.requirements.as_ref() {
        Some(stored) => {
            let base = codec::encode_ledger(&codec::decode_ledger(stored));
            let mut out = codec::merge(stored, &base, &mine);
            // Each row already is what the original would write, key order included, and the
            // merge above would put the stored order back.
            let rows = |v: &Value| v.get("rows").map(json::stringify);
            if let (Value::Object(out), Some(now)) = (&mut out, mine.get("rows"))
                && rows(&base) != rows(&mine)
            {
                out.insert("rows", now.clone());
            }
            out
        }
        None => mine,
    })
}

impl StoredCampaign {
    /// `JSON.stringify(campaign.requirements)`, as a save writes it.
    pub fn requirements_json(&self) -> Result<Option<Value>, StorageError> {
        ledger_value(self).map(|v| stringify(&v)).transpose()
    }
}

impl CampaignStorage {
    pub fn save(&self, campaign: &StoredCampaign) -> Result<(), StorageError> {
        // A ledger this process could not read is kept as stored, not overwritten with NULL; a
        // rebuilt ledger replaces it.
        let keep_stored_ledger =
            campaign.requirements.is_none() && campaign.requirements_unreadable == Some(true);
        let delivery = &campaign.delivery;
        // Text a number column held goes back while the campaign still says what reading it gave.
        let kept = |name: &str, value: Value| {
            let stored = campaign
                .raw
                .columns
                .iter()
                .find(|(column, _)| *column == name);
            match stored {
                Some((_, stored)) if value == Value::Null || value == Value::from(0.0) => {
                    stored.clone()
                }
                _ => value,
            }
        };
        let text = |v: &Option<JsString>| optional(v.clone());
        let string = |v: &Option<String>| optional(v.as_deref());
        let flag = |on: bool| if on { Value::from(1.0) } else { Value::Null };
        let params: Vec<Value> = vec![
            campaign.id.as_str().into(),
            campaign.chat_id.as_str().into(),
            campaign.channel_type.as_str().into(),
            campaign.user_id.as_str().into(),
            string(&campaign.conversation_id),
            campaign.project_root.as_str().into(),
            campaign.state.as_str().into(),
            text(&campaign.idea_text),
            string(&campaign.gdd_path),
            text(&campaign.gdd_text),
            string(&campaign.draft_task_id),
            kept("draft_attempts", campaign.draft_attempts.into()),
            stringify(&milestones_value(campaign))?,
            kept("current_milestone", campaign.current_milestone.into()),
            kept("created_at", campaign.created_at.into()),
            kept("updated_at", campaign.updated_at.into()),
            text(&campaign.last_error),
            kept("auto_revive_at", optional(campaign.auto_revive_at)),
            text(&delivery.coverage_audit_note),
            kept(
                "draft_deferred_since",
                optional(campaign.draft_deferred_since),
            ),
            f64::from(u8::from(delivery.delivery_reported == Some(true))).into(),
            match &campaign.plan_coverage {
                Some(p) => stringify(&plan_coverage_value(p))?,
                None => Value::Null,
            },
            match &delivery.independent_review {
                Some(r) => stringify(&independent_review_value(r))?,
                None => Value::Null,
            },
            flag(delivery.coverage_queue_unreadable == Some(true)),
            match delivery
                .verified_sessions
                .as_ref()
                .filter(|v| !v.indices.is_empty())
            {
                Some(v) => stringify(&verified_sessions_value(v))?,
                None => Value::Null,
            },
            kept(
                "unmeasurable_revives",
                optional(delivery.unmeasurable_revives),
            ),
            kept(
                "implementation_revives",
                optional(delivery.implementation_revives),
            ),
            match delivery
                .pending_coverage_gaps
                .as_ref()
                .filter(|g| !g.is_empty())
            {
                Some(gaps) => stringify(&list(gaps))?,
                None => Value::Null,
            },
            kept("delivery_revives", optional(delivery.delivery_revives)),
            text(&delivery.delivery_proofs_signature),
            kept(
                "delivery_rounds_total",
                optional(delivery.delivery_rounds_total),
            ),
            kept("stop_requested_at", optional(campaign.stop_requested_at)),
            kept("stop_generation", optional(campaign.stop_generation)),
            string(&campaign.gdd_sha256),
            kept("gdd_revision", optional(campaign.gdd_revision)),
            match ledger_value(campaign) {
                Some(ledger) => stringify(&ledger)?,
                None => Value::Null,
            },
            kept("scope_gate_since", optional(campaign.scope_gate_since)),
            flag(campaign.gdd_to_confirm == Some(true)),
            optional(campaign.started_from.map(|s| s.as_str())),
            // Binds the `?` in the CASE of the statement, which follows every VALUES one.
            f64::from(u8::from(keep_stored_ledger)).into(),
        ];
        self.with(move |c| sb_sqlite::run(c, SAVE_SQL, &params).map(|_| ()))
    }

    fn query(&self, sql: String, params: Vec<Value>) -> Result<Vec<Object>, StorageError> {
        self.with(move |c| sb_sqlite::all(c, &sql, &params))
    }

    fn campaigns(
        &self,
        sql: &str,
        params: Vec<Value>,
    ) -> Result<Vec<StoredCampaign>, StorageError> {
        Ok(self
            .query(sql.to_owned(), params)?
            .iter()
            .map(row_to_campaign)
            .collect())
    }

    pub fn get(&self, id: &str) -> Result<Option<StoredCampaign>, StorageError> {
        let params = vec![Value::from(id)];
        let row =
            self.with(move |c| sb_sqlite::get(c, "SELECT * FROM campaigns WHERE id = ?", &params))?;
        Ok(row.as_ref().map(row_to_campaign))
    }

    /// A campaign as read from one of the `*_rows` lists.
    pub fn campaign_of(row: &Object) -> StoredCampaign {
        row_to_campaign(row)
    }

    /// Campaigns that a fresh boot must re-attach to.
    pub fn list_active(&self) -> Result<Vec<StoredCampaign>, StorageError> {
        Ok(self.active_rows()?.iter().map(row_to_campaign).collect())
    }

    /// [`Self::list_active`] with the columns as they are stored, whatever a hand edit wrote.
    pub fn active_rows(&self) -> Result<Vec<Object>, StorageError> {
        let (placeholders, states) = active_states();
        self.query(
            format!(
                "SELECT * FROM campaigns WHERE state IN ({placeholders}) ORDER BY created_at ASC"
            ),
            states,
        )
    }

    /// Recently finished campaigns, for the boot sweep that stops their stragglers.
    pub fn list_recent_terminal(
        &self,
        limit: Option<f64>,
        include_failed: bool,
    ) -> Result<Vec<StoredCampaign>, StorageError> {
        let rows = self.recent_terminal_rows(limit, include_failed)?;
        Ok(rows.iter().map(row_to_campaign).collect())
    }

    /// [`Self::list_recent_terminal`] with the columns as they are stored.
    pub fn recent_terminal_rows(
        &self,
        limit: Option<f64>,
        include_failed: bool,
    ) -> Result<Vec<Object>, StorageError> {
        let failed = if include_failed { ", 'failed'" } else { "" };
        self.query(
            format!(
                "SELECT * FROM campaigns WHERE state IN ('done', 'cancelled'{failed}) ORDER BY updated_at DESC LIMIT ?"
            ),
            vec![limit.unwrap_or(10.0).into()],
        )
    }

    /// Delivered campaigns whose delivery report was never sent.
    pub fn list_unreported_deliveries(&self) -> Result<Vec<StoredCampaign>, StorageError> {
        self.campaigns(
            "SELECT * FROM campaigns WHERE (state = 'done' AND (delivery_reported IS NULL OR delivery_reported = 0)) \
             OR (state = 'failed' AND delivery_reported = 0 AND last_error LIKE 'NOT DELIVERED%') ORDER BY updated_at ASC",
            Vec::new(),
        )
    }

    /// Failed campaigns holding a self-revival appointment.
    pub fn list_awaiting_auto_revive(&self) -> Result<Vec<StoredCampaign>, StorageError> {
        let mut failed: Vec<StoredCampaign> =
            self.failed_rows()?.iter().map(row_to_campaign).collect();
        failed.retain(|c| c.auto_revive_at.is_some());
        Ok(failed)
    }

    /// Every failed campaign, as stored.
    pub fn failed_rows(&self) -> Result<Vec<Object>, StorageError> {
        self.query(
            "SELECT * FROM campaigns WHERE state = 'failed' ORDER BY updated_at DESC".to_owned(),
            Vec::new(),
        )
    }

    /// Moves one person's campaigns to the chat they are writing from.
    pub fn follow_requester(&self, from: Requester<'_>) -> Result<usize, StorageError> {
        let conversation = from.conversation_id.filter(|c| !c.is_empty());
        let Some(conversation) = conversation.filter(|_| !from.user_id.is_empty()) else {
            return Ok(0);
        };
        let params: Vec<Value> = [
            from.chat_id,
            from.chat_id,
            from.channel_type,
            from.user_id,
            conversation,
        ]
        .into_iter()
        .map(Value::from)
        .collect();
        self.with(move |c| {
            sb_sqlite::run(
                c,
                "UPDATE campaigns SET chat_id = ? WHERE chat_id <> ? AND channel_type = ? AND user_id = ? AND conversation_id = ?",
                &params,
            )
        })
    }

    /// The newest campaign on this chat that "kampanya devam" may revive.
    pub fn find_latest_revivable(
        &self,
        chat_id: &str,
        belongs: Belongs<'_>,
    ) -> Result<Option<StoredCampaign>, StorageError> {
        self.first_matching(
            "SELECT * FROM campaigns WHERE chat_id = ? AND (\
             state IN ('failed', 'cancelled') OR \
             (state = 'done' AND milestones_json LIKE '%\"structureRefused\":true%')\
             ) ORDER BY updated_at DESC",
            vec![chat_id.into()],
            belongs,
        )
    }

    /// The campaign parked with a self-revival appointment: a person's stop must reach it.
    pub fn find_parked_for_chat(
        &self,
        chat_id: &str,
        belongs: Belongs<'_>,
    ) -> Result<Option<StoredCampaign>, StorageError> {
        self.first_matching(
            "SELECT * FROM campaigns WHERE chat_id = ? AND state = 'failed' AND auto_revive_at IS NOT NULL ORDER BY updated_at DESC",
            vec![chat_id.into()],
            belongs,
        )
    }

    /// The campaign awaiting an approval reply on this conversation.
    pub fn find_awaiting_approval(
        &self,
        chat_id: &str,
        belongs: Belongs<'_>,
    ) -> Result<Option<StoredCampaign>, StorageError> {
        let state = CampaignState::AwaitingApproval.as_str();
        self.first_matching(
            &format!(
                "SELECT * FROM campaigns WHERE chat_id = ? AND state = '{state}' ORDER BY created_at DESC"
            ),
            vec![chat_id.into()],
            belongs,
        )
    }

    /// The non-terminal campaign this chat is running, the newest.
    pub fn find_active_for_chat(
        &self,
        chat_id: &str,
        belongs: Belongs<'_>,
    ) -> Result<Option<StoredCampaign>, StorageError> {
        let (placeholders, states) = active_states();
        let mut params = vec![Value::from(chat_id)];
        params.extend(states);
        self.first_matching(
            &format!(
                "SELECT * FROM campaigns WHERE chat_id = ? AND state IN ({placeholders}) ORDER BY updated_at DESC"
            ),
            params,
            belongs,
        )
    }

    /// Any active campaign of this project root?
    pub fn has_active_for_project(&self, project_root: &str) -> Result<bool, StorageError> {
        let (placeholders, states) = active_states();
        let mut params = vec![Value::from(project_root)];
        params.extend(states);
        Ok(!self
            .query(
                format!(
                    "SELECT 1 FROM campaigns WHERE project_root = ? AND state IN ({placeholders}) LIMIT 1"
                ),
                params,
            )?
            .is_empty())
    }

    pub fn has_active_for_chat(
        &self,
        chat_id: &str,
        belongs: Belongs<'_>,
    ) -> Result<bool, StorageError> {
        Ok(self.find_active_for_chat(chat_id, belongs)?.is_some())
    }

    /// The first row, in the query's order, that `belongs` accepts. One database can hold
    /// several projects' campaigns.
    fn first_matching(
        &self,
        sql: &str,
        params: Vec<Value>,
        belongs: Belongs<'_>,
    ) -> Result<Option<StoredCampaign>, StorageError> {
        Ok(self
            .query(sql.to_owned(), params)?
            .iter()
            .map(row_to_campaign)
            .find(|campaign| belongs.is_none_or(|accepts| accepts(campaign))))
    }
}

fn active_states() -> (String, Vec<Value>) {
    let placeholders = ACTIVE_CAMPAIGN_STATES.map(|_| "?").join(", ");
    let states = ACTIVE_CAMPAIGN_STATES
        .iter()
        .map(|s| Value::from(s.as_str()))
        .collect();
    (placeholders, states)
}

impl StoredCampaign {
    /// The original writes a milestone's keys in the order they were first assigned. Call this
    /// before assigning keys it may not have yet, and [`Self::order_milestone_keys`] after.
    pub fn freeze_milestone_order(&mut self) {
        self.raw.milestones = Some(milestones_value(self));
    }

    /// Put the keys the milestone at `index` gained since the freeze in the order of `assigned`.
    ///
    /// An assignment of `undefined` leaves the key where it is, or adds it: a key that was
    /// frozen, or is in `assigned`, and now holds nothing keeps its place for the next value.
    /// It is not written while it holds nothing.
    pub fn order_milestone_keys(&mut self, index: usize, assigned: &[&str]) {
        self.order_keys(assigned, |at| at == index);
    }

    /// [`Self::order_milestone_keys`] for every milestone, each against the one frozen ladder.
    pub fn order_ladder_keys(&mut self, assigned: &[&str]) {
        self.order_keys(assigned, |_| true);
    }

    fn order_keys(&mut self, assigned: &[&str], chosen: impl Fn(usize) -> bool) {
        let mut ladder = milestones_value(self);
        let frozen = self.raw.milestones.as_ref().and_then(Value::as_array);
        if let Value::Array(all) = &mut ladder {
            for (_, now) in all.iter_mut().enumerate().filter(|(at, _)| chosen(*at)) {
                let Value::Object(now) = now else { continue };
                // By id: a milestone put into the ladder moves the ones after it.
                let before = frozen
                    .and_then(|all| all.iter().find(|m| m.get("id") == now.get("id")))
                    .and_then(Value::as_object);
                let held = before.into_iter().flat_map(json::Object::iter);
                let held = held.map(|(key, _)| key.clone());
                let gained = now.iter().map(|(key, _)| key.clone());
                let unordered = gained.filter(|k| !assigned.contains(&&*k.to_string_lossy()));
                let assigned = assigned.iter().map(|key| JsString::from(*key));
                let mut out = json::Object::new();
                for key in held.chain(unordered).chain(assigned) {
                    if !out.contains_key(key.clone()) {
                        let value = now.get(key.clone()).cloned();
                        out.insert(key, value.unwrap_or(Value::Undefined));
                    }
                }
                *now = out;
            }
        }
        self.raw.milestones = Some(ladder);
    }
}

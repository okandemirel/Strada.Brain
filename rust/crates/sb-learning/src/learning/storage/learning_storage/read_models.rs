//! Counts and aggregates.

use sb_js::JsString;
use sb_js::json::Object;

use super::{LearningStorage, Result, rows};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LearningStats {
    pub instinct_count: f64,
    pub active_instinct_count: f64,
    pub trajectory_count: f64,
    pub error_pattern_count: f64,
    pub observation_count: f64,
    pub unprocessed_observation_count: f64,
    pub runtime_artifact_count: f64,
    pub active_runtime_artifact_count: f64,
}

/// The counts by status are `None` (SQL NULL) when there is no instinct.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InstinctSummary {
    pub total: f64,
    pub active: Option<f64>,
    pub deprecated: Option<f64>,
    pub permanent: Option<f64>,
    pub proposed: Option<f64>,
    pub avg_confidence: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstinctPerformance {
    pub id: String,
    pub name: JsString,
    pub confidence: f64,
    pub status: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FeedbackCounts {
    pub thumbs_up: f64,
    pub thumbs_down: f64,
    pub teaching: f64,
    pub correction: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecentFeedback {
    pub id: String,
    pub r#type: String,
    pub content: Option<JsString>,
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HealthAggregates {
    pub instinct_summary: InstinctSummary,
    pub top_performers: Vec<InstinctPerformance>,
    pub low_performers: Vec<InstinctPerformance>,
    pub feedback_counts: Option<FeedbackCounts>,
    pub recent_feedback: Vec<RecentFeedback>,
}

fn performance(row: &Object) -> InstinctPerformance {
    InstinctPerformance {
        id: rows::text(row, "id"),
        name: rows::jstext(row, "name"),
        confidence: rows::number(row, "confidence"),
        status: rows::text(row, "status"),
    }
}

impl LearningStorage {
    pub fn get_stats(&self) -> Result<LearningStats> {
        self.ensure_connection()?;
        let row = self
            .get(
                "
      SELECT
        (SELECT COUNT(*) FROM instincts) as instinct_count,
        (SELECT COUNT(*) FROM instincts WHERE status = 'active') as active_instinct_count,
        (SELECT COUNT(*) FROM trajectories) as trajectory_count,
        (SELECT COUNT(*) FROM error_patterns) as error_pattern_count,
        (SELECT COUNT(*) FROM observations) as observation_count,
        (SELECT COUNT(*) FROM observations WHERE processed = 0) as unprocessed_observation_count,
        (SELECT COUNT(*) FROM runtime_artifacts) as runtime_artifact_count,
        (SELECT COUNT(*) FROM runtime_artifacts WHERE state = 'active') as active_runtime_artifact_count
    ",
                Vec::new(),
            )?
            .unwrap_or_default();
        let n = |key| rows::number(&row, key);
        Ok(LearningStats {
            instinct_count: n("instinct_count"),
            active_instinct_count: n("active_instinct_count"),
            trajectory_count: n("trajectory_count"),
            error_pattern_count: n("error_pattern_count"),
            observation_count: n("observation_count"),
            unprocessed_observation_count: n("unprocessed_observation_count"),
            runtime_artifact_count: n("runtime_artifact_count"),
            active_runtime_artifact_count: n("active_runtime_artifact_count"),
        })
    }

    /// The health figures of `/api/learning/health`.
    pub fn get_health_aggregates(&self) -> Result<HealthAggregates> {
        self.ensure_connection()?;
        let summary = self
            .get(
                "
      SELECT
        COUNT(*) as total,
        SUM(CASE WHEN status = 'active' THEN 1 ELSE 0 END) as active,
        SUM(CASE WHEN status = 'deprecated' THEN 1 ELSE 0 END) as deprecated,
        SUM(CASE WHEN status = 'permanent' THEN 1 ELSE 0 END) as permanent,
        SUM(CASE WHEN status = 'proposed' THEN 1 ELSE 0 END) as proposed,
        AVG(confidence) as avg_confidence
      FROM instincts
    ",
                Vec::new(),
            )?
            .unwrap_or_default();
        let instinct_summary = InstinctSummary {
            total: rows::number(&summary, "total"),
            active: rows::optional_number(&summary, "active"),
            deprecated: rows::optional_number(&summary, "deprecated"),
            permanent: rows::optional_number(&summary, "permanent"),
            proposed: rows::optional_number(&summary, "proposed"),
            avg_confidence: rows::number(&summary, "avg_confidence"),
        };
        let top = self.all(
            "
      SELECT id, name, confidence, status FROM instincts
      WHERE status IN ('active', 'permanent')
      ORDER BY confidence DESC LIMIT 5
    ",
            Vec::new(),
        )?;
        let low = self.all(
            "
      SELECT id, name, confidence, status FROM instincts
      WHERE status IN ('proposed', 'active')
      ORDER BY confidence ASC LIMIT 5
    ",
            Vec::new(),
        )?;
        let mut health = HealthAggregates {
            instinct_summary,
            top_performers: top.iter().map(performance).collect(),
            low_performers: low.iter().map(performance).collect(),
            feedback_counts: None,
            recent_feedback: Vec::new(),
        };
        // A feedback table that cannot be read leaves what was found before it failed.
        let _ = self.add_feedback_health(&mut health);
        Ok(health)
    }

    fn add_feedback_health(&self, health: &mut HealthAggregates) -> Result<()> {
        let table = self.get(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='feedback'",
            Vec::new(),
        )?;
        if table.is_none() {
            return Ok(());
        }
        let row = self
            .get(
                "
          SELECT
            SUM(CASE WHEN type = 'thumbs_up' THEN 1 ELSE 0 END) as thumbs_up,
            SUM(CASE WHEN type = 'thumbs_down' THEN 1 ELSE 0 END) as thumbs_down,
            SUM(CASE WHEN type = 'teaching' THEN 1 ELSE 0 END) as teaching,
            SUM(CASE WHEN type = 'correction' THEN 1 ELSE 0 END) as correction
          FROM feedback
        ",
                Vec::new(),
            )?
            .unwrap_or_default();
        health.feedback_counts = Some(FeedbackCounts {
            thumbs_up: rows::number(&row, "thumbs_up"),
            thumbs_down: rows::number(&row, "thumbs_down"),
            teaching: rows::number(&row, "teaching"),
            correction: rows::number(&row, "correction"),
        });
        health.recent_feedback = self
            .all(
                "SELECT id, type, content, created_at FROM feedback ORDER BY created_at DESC LIMIT 10",
                Vec::new(),
            )?
            .iter()
            .map(|r| RecentFeedback {
                id: rows::text(r, "id"),
                r#type: rows::text(r, "type"),
                content: rows::optional_jstext(r, "content"),
                created_at: rows::number(r, "created_at"),
            })
            .collect();
        Ok(())
    }
}

//! Each fact from the store that owns it. The only probes are the commit history, the artifact's
//! presence on disk and the newest captured frame, and each one that fails is a named absence.

use std::collections::HashSet;

use sb_js::{JsError, JsString, slice16, trim};

use super::model::{
    DeliveryArtifactFacts, DeliveryCampaignFacts, DeliveryCommit, DeliveryDiffAttribution,
    DeliveryDiffFacts, DeliveryError, DeliveryHowToRunFacts, DeliveryPackageFacts,
    DeliveryRecordingFacts, DeliverySpendFacts,
};
use crate::campaign::artifact_run_command::artifact_run_command;
use crate::campaign::evidence_ledger::LedgerRow;
use crate::campaign::how_to_run::{suite_command, test_platform_from_verdict};
use crate::campaign::scope::iso;

/// Run git in the project root and return its stdout; the error is the thrown message.
pub type Git<'a> = &'a dyn Fn(&[String]) -> Result<String, String>;

/// Size of a file, or nothing when it is not there.
pub type StatSize<'a> = &'a dyn Fn(&str) -> Result<Option<f64>, JsError>;
/// The newest captured frame of a project since a moment.
pub type SelectFrame<'a> = &'a dyn Fn(&str, f64) -> Result<SelectedFrame, JsError>;

/// The newest captured frame of the running game, or why there is none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectedFrame {
    pub path: Option<String>,
    pub captured_at_ms: Option<f64>,
    pub reason: Option<String>,
}

/// The budget ledger's own per-campaign total.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeliverySpendReading {
    pub total_usd: f64,
    /// Zero entries means nothing was attributed to this work, which is not costing nothing.
    pub entries: f64,
}

/// The probes the gatherer may make, every one a seam.
#[derive(Default)]
pub struct DeliveryFactSources<'a> {
    pub project_root: String,
    pub git: Option<Git<'a>>,
    pub stat_size: Option<StatSize<'a>>,
    pub select_frame: Option<SelectFrame<'a>>,
    /// Off unless the caller already holds one: the digest hashes the whole player layout.
    pub artifact_sha256: Option<String>,
    pub how_to_run_path: Option<String>,
    pub how_to_run_note: Option<String>,
    pub ledger_rows: Option<Vec<LedgerRow>>,
    pub ledger_note: Option<String>,
    pub spend: Option<DeliverySpendReading>,
    /// The full shas the campaign itself committed, oldest first, across every attempt.
    pub owned_commits: Option<Vec<String>>,
    pub now: Option<f64>,
}

/// `text.slice(0, units)`.
fn head(text: &str, units: i64) -> String {
    slice16(text, 0, Some(units)).into_owned()
}

fn args(fixed: &[&str]) -> Vec<String> {
    fixed.iter().map(|&s| s.to_owned()).collect()
}

fn commit_of(line: &str, without: &str) -> DeliveryCommit {
    match line.split_once('\t') {
        Some((sha, subject)) => DeliveryCommit {
            sha: sha.into(),
            subject: subject.into(),
        },
        None => DeliveryCommit {
            sha: without.into(),
            subject: "(no subject)".into(),
        },
    }
}

/// How many different paths a `--name-only` listing names.
fn distinct(names: &str) -> f64 {
    let set: HashSet<&str> = names
        .split('\n')
        .map(trim)
        .filter(|l| !l.is_empty())
        .collect();
    #[allow(clippy::cast_precision_loss)] // paths of one history
    let size = set.len() as f64;
    size
}

/// The history of the commits the campaign itself made, oldest first. No clock is asked.
fn owned_diff_facts(git: Git<'_>, owned: &[&String]) -> DeliveryDiffFacts {
    let mut commits: Vec<(String, String)> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for &sha in owned {
        let asked = args(&["show", "-s", "--no-patch", "--pretty=format:%H%x09%s", sha]);
        match git(&asked) {
            Ok(out) => {
                let line = trim(&out);
                commits.push(match line.split_once('\t') {
                    Some((found, subject)) => (found.to_owned(), subject.to_owned()),
                    None => (
                        if line.is_empty() { sha.as_str() } else { line }.to_owned(),
                        "(no subject)".to_owned(),
                    ),
                });
            }
            Err(_) => unreadable.push(head(sha, 12)),
        }
    }
    let unread = unreadable.join(", ");
    let (Some((oldest, _)), Some((newest, _))) = (commits.first(), commits.last()) else {
        let which = if unreadable.is_empty() {
            String::new()
        } else {
            format!(" ({unread})")
        };
        return DeliveryDiffFacts {
            attribution: Some(DeliveryDiffAttribution::Campaign),
            note: Some(
                format!(
                    "the campaign recorded {} commit(s), and this repository could not read any of them{which}",
                    owned.len()
                )
                .into(),
            ),
            ..DeliveryDiffFacts::default()
        };
    };
    let range = git(&args(&["rev-parse", &format!("{oldest}^")]))
        .ok()
        .map(|_| format!("{oldest}^..{newest}"));
    let mut names = args(&["show", "--name-only", "--pretty=format:"]);
    names.extend(commits.iter().map(|(sha, _)| sha.clone()));
    let files_changed = git(&names).ok().map(|names| distinct(&names));
    DeliveryDiffFacts {
        attribution: Some(DeliveryDiffAttribution::Campaign),
        command: range
            .as_ref()
            .map(|range| format!("git diff --stat --patch {range}").into()),
        range: range.map(JsString::from),
        files_changed,
        note: (!unreadable.is_empty()).then(|| {
            format!(
                "{} recorded commit(s) are not in this repository ({unread})",
                unreadable.len()
            )
            .into()
        }),
        commits: commits
            .into_iter()
            .map(|(sha, subject)| DeliveryCommit {
                sha: sha.into(),
                subject: subject.into(),
            })
            .collect(),
        ..DeliveryDiffFacts::default()
    }
}

/// When the delivered work began, by the clock the sprint itself kept.
fn sprint_start(campaign: &DeliveryCampaignFacts) -> f64 {
    let e = campaign.final_milestone().map(|m| &m.evidence);
    e.and_then(|e| e.attempt_started_at_ms)
        .or_else(|| e.and_then(|e| e.started_at_ms))
        .unwrap_or(campaign.created_at)
}

fn unreadable(note: String) -> DeliveryDiffFacts {
    DeliveryDiffFacts {
        unreadable: Some(true),
        note: Some(note.into()),
        ..DeliveryDiffFacts::default()
    }
}

/// The commits the delivered work is, read from the project's own history.
pub fn gather_diff_facts(
    sources: &DeliveryFactSources<'_>,
    since_ms: f64,
) -> Result<DeliveryDiffFacts, DeliveryError> {
    let Some(git) = sources.git else {
        return Ok(unreadable(
            "no git probe was available to this process".to_owned(),
        ));
    };
    let mut owned = Vec::new();
    for sha in sources.owned_commits.iter().flatten() {
        if re!(r"^[0-9a-f]{7,40}$", "iu").test(sha)? {
            owned.push(sha);
        }
    }
    if !owned.is_empty() {
        return Ok(owned_diff_facts(git, &owned));
    }
    // `new Date(sinceMs).toISOString()`, which drops a fraction and throws for no date.
    let since = iso(sb_js::date::time_clip(since_ms))?;
    let window = format!("--since={since}");
    let raw = match git(&args(&[
        "log",
        &window,
        "--no-merges",
        "--pretty=format:%H%x09%s",
    ])) {
        Ok(raw) => raw,
        Err(message) => return Ok(unreadable(message)),
    };
    // Oldest first: a reviewer reads a change forwards.
    let lines: Vec<&str> = raw
        .split('\n')
        .map(trim)
        .filter(|l| !l.is_empty())
        .rev()
        .collect();
    let (Some(&first), Some(&last)) = (lines.first(), lines.last()) else {
        return Ok(DeliveryDiffFacts {
            attribution: Some(DeliveryDiffAttribution::TimeWindow),
            note: Some(format!("No commit since {since} — the sprint's own clock.").into()),
            ..DeliveryDiffFacts::default()
        });
    };
    let sha_of = |line: &str| {
        line.split_once('\t')
            .map_or(line, |(sha, _)| sha)
            .to_owned()
    };
    let (oldest, newest) = (sha_of(first), sha_of(last));
    let files_changed = git(&args(&[
        "log",
        &window,
        "--no-merges",
        "--name-only",
        "--pretty=format:",
    ]))
    .ok()
    .map(|names| distinct(&names));
    // The range only exists when the oldest commit has a parent.
    let range = git(&args(&["rev-parse", "--verify", &format!("{oldest}~1")]))
        .ok()
        .map(|_| format!("{oldest}~1..{newest}"));
    let root = &sources.project_root;
    let (note, command) = match &range {
        None => (
            Some(JsString::from(format!(
                "The oldest commit in this range has no parent, so there is no {}~1 to diff against; read the commits themselves.",
                head(&oldest, 8)
            ))),
            format!("git -C {root} show {oldest}"),
        ),
        Some(range) => (None, format!("git -C {root} diff --stat --patch {range}")),
    };
    Ok(DeliveryDiffFacts {
        commits: lines.iter().map(|line| commit_of(line, line)).collect(),
        // Chosen by the clock, and said so.
        attribution: Some(DeliveryDiffAttribution::TimeWindow),
        files_changed,
        range: range.map(JsString::from),
        note,
        command: Some(command.into()),
        ..DeliveryDiffFacts::default()
    })
}

pub fn gather_delivery_package_facts(
    campaign: DeliveryCampaignFacts,
    sources: &DeliveryFactSources<'_>,
) -> Result<DeliveryPackageFacts, DeliveryError> {
    let now = sources.now.unwrap_or_else(sb_rt::date_now);
    let since = sprint_start(&campaign);
    let m = campaign.final_milestone();
    let verdict = m.and_then(|m| m.evidence.build_verdict.clone());
    let artifact_path = verdict
        .as_ref()
        .and_then(|v| v.artifact_path.as_ref())
        .map(JsString::to_string_lossy);
    let test_verdict = m
        .and_then(|m| m.evidence.test_verdict.as_ref())
        .map(JsString::to_string_lossy);
    let on_disk = match (&artifact_path, sources.stat_size) {
        (Some(path), Some(stat)) => Some(stat(path)?.is_some()),
        _ => None,
    };
    let run = artifact_run_command(artifact_path.as_deref());
    let frame = match sources.select_frame {
        Some(select) => Some(select(&sources.project_root, since)?),
        None => None,
    };
    let frame_path = frame.as_ref().and_then(|f| f.path.clone());
    let frame_size = match (&frame_path, sources.stat_size) {
        (Some(path), Some(stat)) => stat(path)?,
        _ => None,
    };
    let diff = gather_diff_facts(sources, since)?;
    let platform = test_platform_from_verdict(test_verdict.as_deref())?;
    let text = |s: &Option<String>| s.as_deref().map(JsString::from);
    // A total with no entries behind it is unattributed, never zero dollars.
    let attributed = sources.spend.filter(|s| s.entries > 0.0);
    let recording = DeliveryRecordingFacts {
        kind: frame_path.is_some().then(|| "captured frame".into()),
        path: frame_path.as_deref().map(JsString::from),
        size_bytes: frame_size,
        note: frame_path.is_none().then(|| {
            frame
                .as_ref()
                .and_then(|f| f.reason.clone())
                .unwrap_or_else(|| "nothing looked for a captured frame".to_owned())
                .into()
        }),
        href: None,
    };
    let clock = campaign.updated_at - campaign.created_at;
    let spend = DeliverySpendFacts {
        usd: attributed.map(|s| s.total_usd),
        usd_note: attributed.is_none().then(|| {
            if sources.spend.is_none() {
                "nobody read the budget ledger for this campaign".into()
            } else {
                "the budget ledger holds no row for this campaign — work done before costs were attributed, or spend nobody recorded".into()
            }
        }),
        // `Math.max(0, …)` keeps a NaN.
        duration_ms: Some(if clock.is_nan() { clock } else { clock.max(0.0) }),
        duration_note: None,
        source: Some(match attributed {
            Some(s) => format!(
                "the budget ledger ({} entr{} keyed to this campaign) and the campaign's own clock",
                sb_js::number::number_to_string(s.entries),
                if s.entries == 1.0 { "y" } else { "ies" }
            )
            .into(),
            None => "the campaign's own createdAt→updatedAt clock; no ledger row names this campaign"
                .into(),
        }),
    };
    let how_to_run = DeliveryHowToRunFacts {
        path: text(&sources.how_to_run_path),
        written_at: None,
        note: text(&sources.how_to_run_note),
        suite_command: Some(suite_command(&campaign.project_root, platform).into()),
    };
    let artifact = DeliveryArtifactFacts {
        verdict,
        on_disk,
        sha256: text(&sources.artifact_sha256),
        run_command: run.command.map(JsString::from),
        note: run.note.map(JsString::from),
    };
    Ok(DeliveryPackageFacts {
        campaign,
        now: Some(now),
        diff: Some(diff),
        artifact: Some(artifact),
        how_to_run: Some(how_to_run),
        recording: Some(recording),
        spend: Some(spend),
        receipts: sources.ledger_rows.clone(),
        receipts_note: text(&sources.ledger_note),
    })
}

//! Rendering: one markdown shape for Telegram and the web chat.

use sb_contracts::daemon::real_tree_guardian::{
    PlayVerdict, RealTreeGuardianSnapshot, TreeVerdict,
};
use sb_contracts::tasks::types::ACTIVE_STATUSES;
use sb_js::number::number_to_string as n;
use sb_js::{JsError, JsString, trim_units};
use sb_verify::agents::autonomy::built_as_specified::BuiltAsSpecifiedReport;

use super::snapshot::{CampaignStatusSnapshot, MilestoneStatusSnapshot, TaskStatusSnapshot};
use crate::campaign::model::{CampaignState, MilestoneStatus};
use crate::campaign::scope::{cat, iso, join};
use crate::campaign::scope_report::describe_row_counts;
use crate::campaign::scope_types::JudgementBasis;

/// `toISOString`'s argument where the original has `now = Date.now()`.
fn or_now(now: Option<f64>) -> f64 {
    now.unwrap_or_else(sb_rt::date_now)
}

pub fn format_duration(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "0m".to_owned();
    }
    let total_minutes = (ms / 60_000.0).floor();
    let hours = (total_minutes / 60.0).floor();
    let minutes = total_minutes % 60.0;
    if hours >= 24.0 {
        let days = (hours / 24.0).floor();
        return format!("{}d {}h", n(days), n(hours % 24.0));
    }
    if hours > 0.0 {
        format!("{}h {}m", n(hours), n(minutes))
    } else {
        format!("{}m", n(minutes))
    }
}

fn state_icon(state: CampaignState) -> &'static str {
    match state {
        CampaignState::DraftingGdd => "📝",
        CampaignState::AwaitingApproval => "⏸️",
        CampaignState::Planning => "🗺️",
        CampaignState::Executing => "🏗️",
        CampaignState::Done => "✅",
        CampaignState::Failed => "❌",
        CampaignState::Cancelled => "🚫",
    }
}

fn milestone_icon(status: MilestoneStatus) -> &'static str {
    match status {
        MilestoneStatus::Pending => "⬜",
        MilestoneStatus::Running => "🔄",
        MilestoneStatus::Green => "🟢",
        MilestoneStatus::Failed => "🔴",
    }
}

/// One line of at most `max` units; nothing for no text.
fn shorten(text: Option<&JsString>, max: usize) -> Option<JsString> {
    let text = text.filter(|t| !t.is_empty())?;
    // Failing to run the pattern (V8's stack) cannot happen for a run of one class.
    let spaced = re!(r"\s+", "g")
        .replace_u(text.units(), " ")
        .unwrap_or_else(|_| text.units().to_vec());
    let one_line = trim_units(&spaced);
    Some(if one_line.len() > max {
        let mut cut = one_line[..max - 1].to_vec();
        cut.extend("…".encode_utf16());
        JsString::from_units(cut)
    } else {
        JsString::from_units(one_line.to_vec())
    })
}

/// What a template literal shows of `shorten`'s answer.
fn short(text: &JsString, max: usize) -> JsString {
    shorten(Some(text), max).unwrap_or_else(|| "undefined".into())
}

fn filled(text: Option<&JsString>) -> Option<&JsString> {
    text.filter(|t| !t.is_empty())
}

fn milestone_lines(
    snapshot: &CampaignStatusSnapshot,
    m: &MilestoneStatusSnapshot,
    current: bool,
    now: f64,
) -> Vec<JsString> {
    let marker = if current && snapshot.state == CampaignState::Executing {
        " ◀"
    } else {
        ""
    };
    // A park is not a status: the line says it.
    let parked = if m.parked.is_some() { " (PARKED)" } else { "" };
    let mut parts = vec![cat!(
        milestone_icon(m.status),
        " ",
        m.id,
        " ",
        m.title,
        " — ",
        m.status.as_str(),
        parked,
        ", attempt ",
        n(m.attempts),
        "/",
        n(m.max_attempts),
        marker
    )];
    if m.status == MilestoneStatus::Running
        && let Some(started) = m.started_at_ms
    {
        let elapsed = now - started;
        let left = snapshot.milestone_time_box_ms - elapsed;
        let left = if left > 0.0 {
            format!("{} left", format_duration(left))
        } else {
            "time box exceeded".to_owned()
        };
        let narrowed = if m.time_box_escalations > 0.0 {
            format!(", {} scope narrowing(s)", n(m.time_box_escalations))
        } else {
            String::new()
        };
        parts.push(cat!(
            "   ⏱ ",
            format_duration(elapsed),
            " elapsed, ",
            left,
            narrowed
        ));
    }
    if let Some(compile) = &m.compile_verdict {
        parts.push(if compile.ran {
            let verdict = if compile.ok {
                "ok".to_owned()
            } else {
                let errors = compile
                    .errors
                    .map_or_else(String::new, |e| format!(" ({} errors)", n(e)));
                format!("RED{errors}")
            };
            cat!("   🔧 compile ", verdict)
        } else {
            "   🔧 compile NOT MEASURED (verifier did not run)".into()
        });
    }
    if let Some(art) = &m.placeholder_art_at_start {
        parts.push(cat!(
            "   🎨 placeholder sprites at start: ",
            n(art.placeholders),
            "/",
            n(art.sprites)
        ));
    }
    if m.structure_refused {
        let finding = filled(m.last_structure_finding.as_ref())
            .map_or_else(JsString::new, |f| cat!(": ", short(f, 160)));
        parts.push(cat!(
            "   🚧 delivery refused by the structural gate",
            finding
        ));
    }
    if let Some(playthrough) = filled(m.playthrough.as_ref()) {
        parts.push(cat!("   🎮 ", short(playthrough, 220)));
    }
    if let Some(build) = filled(m.build.as_ref()) {
        parts.push(cat!("   📦 ", short(build, 160)));
    }
    if let Some(claims) = &m.gdd_claims {
        let first = filled(claims.first_not_met.as_ref())
            .map_or_else(JsString::new, |f| cat!(" — ", short(f, 120)));
        parts.push(cat!(
            format!(
                "   📐 GDD numbers: {} met, {} NOT met, {} not measured",
                claims.met, claims.not_met, claims.unmeasured
            ),
            first
        ));
    }
    if let Some(missing) = m.proofs_missing.as_ref().filter(|p| !p.is_empty()) {
        parts.push(cat!(
            "   ⛔ proofs still missing: ",
            short(&join(missing, "; "), 240)
        ));
    }
    if let Some(rows) = &m.rows {
        let owned = if rows.total > 0 {
            describe_row_counts(rows)
        } else {
            "owns none".to_owned()
        };
        parts.push(cat!("   📋 GDD rows: ", owned));
    }
    if let Some(parked) = &m.parked {
        let reasons = join(&parked.reasons[..parked.reasons.len().min(2)], "; ");
        let why = shorten(Some(&reasons), 200).unwrap_or_else(|| "no reason recorded".into());
        parts.push(cat!(
            "   🅿️ parked: ",
            why,
            format!(" — {} row(s) queued", parked.queued)
        ));
    }
    if m.judgement_basis == Some(JudgementBasis::Legacy) {
        parts.push("   ⚖️ went green before the scope gate existed (basis: legacy)".into());
    }
    if let Some(verdict) = filled(m.scope_verdict.as_ref()) {
        parts.push(cat!("   ⚖️ ", short(verdict, 240)));
    }
    parts
}

fn task_lines(task: &TaskStatusSnapshot, now: f64, lines: &mut Vec<JsString>) {
    // A settled task is not "running": say how long it lasted.
    let active = ACTIVE_STATUSES.iter().any(|s| s.as_str() == task.status);
    let span = if active {
        format!("running {}", format_duration(now - task.created_at))
    } else {
        format!(
            "lasted {}",
            format_duration(task.updated_at - task.created_at)
        )
    };
    lines.push(JsString::new());
    lines.push(cat!(
        "*Current task* `",
        task.id,
        "` — ",
        task.status,
        ", ",
        span
    ));
    if let Some(progress) = filled(task.last_progress.as_ref()) {
        let age = task.last_progress_at.map_or_else(String::new, |at| {
            format!(" ({} ago)", format_duration(now - at))
        });
        lines.push(cat!("Last progress", age, ": ", short(progress, 200)));
    }
}

pub fn format_campaign_status(snapshot: &CampaignStatusSnapshot, now: Option<f64>) -> JsString {
    let now = or_now(now);
    let mut lines: Vec<JsString> = Vec::new();
    lines.push(cat!(
        state_icon(snapshot.state),
        " *Campaign* `",
        snapshot.id,
        "` — ",
        snapshot.state.as_str()
    ));
    if let Some(gdd) = snapshot.gdd_path.as_ref().filter(|p| !p.is_empty()) {
        lines.push(cat!("GDD: `", gdd, "`"));
    }
    lines.push(cat!(
        "Started ",
        format_duration(now - snapshot.created_at),
        " ago · updated ",
        format_duration(now - snapshot.updated_at),
        " ago"
    ));

    let green = snapshot
        .milestones
        .iter()
        .filter(|m| m.status == MilestoneStatus::Green)
        .count();
    if let Some(c) = &snapshot.plan_coverage {
        let unplanned = if c.uncovered.is_empty() {
            JsString::new()
        } else {
            let six = join(&c.uncovered[..c.uncovered.len().min(6)], ", ");
            cat!(" — UNPLANNED: ", short(&six, 200))
        };
        let excluded = if c.excluded.is_empty() {
            JsString::new()
        } else {
            let three = join(&c.excluded[..c.excluded.len().min(3)], "; ");
            cat!(" — excluded by the GDD: ", short(&three, 160))
        };
        lines.push(cat!(
            format!(
                "Plan covers {}/{} GDD sections (ladder sized {}–{} from the measured scope)",
                n(c.covered),
                n(c.total),
                n(c.min_milestones),
                n(c.max_milestones)
            ),
            unplanned,
            excluded
        ));
    }
    if let Some(g) = &snapshot.scope_gate {
        let runner = if g.runner { "wired" } else { "NOT wired" };
        lines.push(cat!(
            "Scope gate: ",
            g.mode.as_str(),
            " — writer ",
            g.writer.as_deref().unwrap_or("NOT wired"),
            ", acceptance runner ",
            runner
        ));
    }
    if snapshot.requirements_unreadable == Some(true) {
        lines.push("⚠️ GDD rows: the requirement ledger could not be read — no row is reported, and none was proven.".into());
    } else if let Some(r) = &snapshot.requirements {
        lines.push(cat!(
            "GDD rows: ",
            describe_row_counts(&r.rows),
            format!(
                "; queued with no owner: {} — `/campaign rows` lists them",
                r.queued
            )
        ));
    }
    lines.push(JsString::new());
    lines.push(cat!(
        format!(
            "*Milestones* {green}/{} green · time box ",
            snapshot.milestones.len()
        ),
        format_duration(snapshot.milestone_time_box_ms),
        " each"
    ));
    for (i, m) in snapshot.milestones.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)] // an index into a ladder
        let current = i as f64 == snapshot.current_milestone;
        lines.extend(milestone_lines(snapshot, m, current, now));
    }

    let task = snapshot.current_task.as_ref();
    if let Some(task) = task {
        task_lines(task, now, &mut lines);
    }
    let others: Vec<&TaskStatusSnapshot> = snapshot
        .active_tasks
        .iter()
        .filter(|t| task.is_none_or(|current| current.id != t.id))
        .collect();
    if !others.is_empty() {
        lines.push(JsString::new());
        lines.push(cat!(format!(
            "*Other active tasks on this chat* ({})",
            others.len()
        )));
        for t in others.iter().take(5) {
            let progress = filled(t.last_progress.as_ref())
                .map_or_else(JsString::new, |p| cat!(" — ", short(p, 120)));
            lines.push(cat!(
                "• `",
                t.id,
                "` ",
                t.status,
                ", ",
                format_duration(now - t.created_at),
                progress
            ));
        }
        if others.len() > 5 {
            lines.push(cat!(format!("• …and {} more", others.len() - 5)));
        }
    }

    if let Some(r) = &snapshot.independent_review {
        let outcome = match filled(r.error.as_ref()) {
            Some(error) => cat!("not obtained — ", short(error, 120)),
            None if r.ok => "agreed".into(),
            None => "disagreed".into(),
        };
        lines.push(JsString::new());
        lines.push(cat!("*Independent review* (", r.model, "): ", outcome));
    }
    if snapshot.state == CampaignState::Done {
        lines.push(JsString::new());
        lines.push(if snapshot.delivery_reported {
            "📦 Delivery report was sent.".into()
        } else {
            "📦 Delivery report is pending (not yet handed to the channel).".into()
        });
    }
    if snapshot.state != CampaignState::Executing
        && let Some(error) = filled(snapshot.last_error.as_ref())
    {
        lines.push(cat!("Last error: ", short(error, 200)));
    }
    if let Some(at) = snapshot.auto_revive_at {
        let in_ms = at - now;
        lines.push(if in_ms > 0.0 {
            cat!("⏰ Self-revival armed in ", format_duration(in_ms), ".")
        } else {
            "⏰ Self-revival is due.".into()
        });
    }
    if snapshot.revivable {
        lines.push(JsString::new());
        lines.push(
            "↩️ Revivable — send `/campaign revive` (or `kampanya devam`) to continue it.".into(),
        );
    }
    join(&lines, "\n")
}

pub fn format_guardian_status(g: &RealTreeGuardianSnapshot, now: Option<f64>) -> JsString {
    let now = or_now(now);
    let icon = match g.last_verdict {
        TreeVerdict::Unknown => "❔",
        TreeVerdict::Green => "🟢",
        TreeVerdict::Red => "🔴",
        TreeVerdict::Blind => "🙈",
    };
    let ago = |at: f64| {
        if at > 0.0 {
            format!("{} ago", format_duration(now - at))
        } else {
            "never".to_owned()
        }
    };
    let mut lines = vec![cat!(
        icon,
        " *Real-tree guardian* — tree ",
        g.last_verdict.as_str(),
        ", last verified ",
        ago(g.last_checked_at)
    )];
    let red = g.last_verdict == TreeVerdict::Red;
    if red {
        let errors = g
            .last_error_count
            .map_or_else(|| "not counted".to_owned(), n);
        let best = g
            .best_error_count
            .map_or_else(String::new, |b| format!(" (best this episode {})", n(b)));
        lines.push(cat!("Errors: ", errors, best));
    }
    let attempts = format!("{}/{}", n(g.fix_attempts), n(g.max_fix_attempts));
    match g.fix_task_id.as_ref().filter(|id| !id.is_empty()) {
        Some(id) => lines.push(cat!(
            "Fix task `",
            id,
            "` running ",
            format_duration(now - g.fix_task_started_at),
            " (attempt ",
            attempts,
            ")"
        )),
        None if red => lines.push(cat!(
            "Fix attempts on these errors: ",
            attempts,
            ", ",
            n(g.attempts_without_progress),
            " without progress"
        )),
        None => {}
    }
    if g.escalated {
        lines.push("❌ Escalated — autonomous repair stopped; a person must look.".into());
    }
    if g.last_verdict == TreeVerdict::Blind {
        lines.push(cat!(
            "Verifier could not run for ",
            n(g.blind_streak),
            " consecutive check(s): ",
            short(&g.last_detail, 200)
        ));
    }
    if g.next_verify_at > now {
        lines.push(cat!(
            "Next verification in ",
            format_duration(g.next_verify_at - now),
            "."
        ));
    }
    if red && !g.last_detail.is_empty() {
        lines.extend([
            "```".into(),
            g.last_detail.slice(0, Some(300)),
            "```".into(),
        ]);
    }
    let play_icon = match g.last_play_verdict {
        PlayVerdict::Unknown => "❔",
        PlayVerdict::Ok => "🎮",
        PlayVerdict::Failed => "🛑",
        PlayVerdict::Blind => "🙈",
    };
    let fixes = if g.play_fix_attempts > 0.0 {
        format!(" (fix attempts {})", n(g.play_fix_attempts))
    } else {
        String::new()
    };
    lines.push(cat!(
        play_icon,
        " Play-through: ",
        g.last_play_verdict.as_str(),
        ", last played ",
        ago(g.last_played_at),
        fixes
    ));
    if g.last_play_verdict == PlayVerdict::Failed && !g.last_play_detail.is_empty() {
        lines.extend([
            "```".into(),
            g.last_play_detail.slice(0, Some(300)),
            "```".into(),
        ]);
    }
    join(&lines, "\n")
}

pub fn format_measurement(
    report: &BuiltAsSpecifiedReport,
    project_root: &str,
    now: Option<f64>,
) -> Result<JsString, JsError> {
    let now = or_now(now);
    if !report.measured {
        return Ok(cat!(
            "⚠️ *Not measured* — `",
            project_root,
            "` has no readable Assets/ or the walk did not complete. Nothing here is a count."
        ));
    }
    let inv = &report.art_inventory;
    let refusal = match report.refusal.as_deref().filter(|r| !r.is_empty()) {
        Some(refusal) => cat!("🚧 Structural refusal: ", short(&refusal.into(), 240)),
        None => "🟢 No structural refusal".into(),
    };
    let scenes: Vec<&str> = report
        .shipped_scenes
        .iter()
        .map(|s| s.scene.as_str())
        .collect();
    let mut shipped = scenes.join(", ");
    if shipped.is_empty() {
        shipped = "none".to_owned();
    }
    let mut lines: Vec<JsString> = vec![
        cat!("📏 *Delivery measurement* — ", iso(now)?),
        cat!("Project: `", project_root, "`"),
        refusal,
        JsString::new(),
        cat!(
            format!("*Shipped scenes* ({}): ", report.shipped_scenes.len()),
            shipped
        ),
        cat!(format!(
            "Renderers in shipped scenes: {} ({} world, {} sprite, {} mesh)",
            report.shipped_renderers,
            report.shipped_world_renderers,
            report.shipped_sprite_renderers,
            report.shipped_mesh_renderers
        )),
        cat!(format!(
            "Project vs built-in references: {} / {}",
            report.shipped_project_refs, report.shipped_built_in_refs
        )),
        JsString::new(),
        "*Art inventory*".into(),
        cat!(format!(
            "Prefabs {} · models {} · sprites {}",
            inv.prefabs, inv.models, inv.sprites
        )),
        cat!(format!(
            "Placeholder-grade sprites: {} ({} bound in shipped scenes)",
            inv.placeholder_sprites, report.bound_placeholder_sprites
        )),
        cat!(format!(
            "Audio {} ({} short, {} duplicate)",
            inv.audio, inv.short_audio, inv.duplicate_audio
        )),
        cat!(format!(
            "Unbound: {} prefabs, {} models, {} sprites",
            report.unbound_prefabs.len(),
            report.unbound_models.len(),
            report.unbound_sprites.len()
        )),
    ];
    if !report.primitive_scripts.is_empty() {
        lines.push(cat!(format!(
            "Geometry built in code: {} call site(s) in {} script(s)",
            report.primitive_call_sites,
            report.primitive_scripts.len()
        )));
    }
    if !report.incomplete.is_empty() {
        // `join` shows nothing where `shorten` answered nothing.
        let shortened: Vec<JsString> = report
            .incomplete
            .iter()
            .map(|i| shorten(Some(&i.as_str().into()), 120).unwrap_or_default())
            .collect();
        lines.push(JsString::new());
        lines.push(cat!("⚠️ Incomplete: ", join(&shortened, "; ")));
    }
    Ok(join(&lines, "\n"))
}

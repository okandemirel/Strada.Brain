//! `goals/goal-feedback.ts`: the narrative and the plan a chat reads about a goal tree.

use std::collections::{HashMap, HashSet};

use sb_contracts::goals::types::{GoalNode, GoalNodeId, GoalStatus, GoalTree};
use sb_js::{DepthGuard, JsError, JsString, number, sort_by};
pub use sb_values::supervisor::supervisor_feedback::SupervisorFeedbackLanguage as FeedbackLanguage;

use crate::goals::goal_progress::{calculate_progress, scaffolding_node_ids};
use crate::goals::goal_renderer::{RECURSION_LIMIT, get_children};
use crate::tasks::progress_signals::has_turkish_hint;
use crate::text::{self, js};

#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackMilestone {
    pub current: f64,
    pub total: f64,
    pub label: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GoalNarrativeFeedback {
    pub language: FeedbackLanguage,
    pub narrative: JsString,
    pub milestone: FeedbackMilestone,
    pub focus_tasks: Vec<JsString>,
}

fn truncate_task(task: &JsString, max: usize) -> JsString {
    let spaced = JsString::from_units(text::replace(task.units(), r"\s+", "g", " "));
    text::ellipsize(&text::trimmed(&spaced), max)
}

fn quote(task: &JsString) -> JsString {
    js!("\"", task, "\"")
}

/// Completed nodes, plus the root and every scaffolding parent whose leaves are all done.
fn completed_node_ids(
    tree: &GoalTree,
    scaffolding: &HashSet<GoalNodeId>,
) -> Result<HashSet<GoalNodeId>, JsError> {
    fn is_done(
        guard: &mut DepthGuard,
        tree: &GoalTree,
        scaffolding: &HashSet<GoalNodeId>,
        memo: &mut HashMap<GoalNodeId, bool>,
        id: &str,
    ) -> Result<bool, JsError> {
        if let Some(&known) = memo.get(id) {
            return Ok(known);
        }
        memo.insert(id.to_owned(), false); // a malformed cycle is not done
        let done = if scaffolding.contains(id) {
            let mut all = true;
            for child in get_children(tree, id) {
                if !guard.enter(|g| is_done(g, tree, scaffolding, memo, &child.id))?? {
                    all = false;
                    break;
                }
            }
            all
        } else {
            tree.nodes
                .get(id)
                .is_some_and(|n| n.status == GoalStatus::Completed)
        };
        memo.insert(id.to_owned(), done);
        Ok(done)
    }

    let mut memo = HashMap::new();
    let mut guard = DepthGuard::new(RECURSION_LIMIT);
    let mut completed = HashSet::from([tree.root_id.clone()]);
    for (id, _) in tree.nodes.iter() {
        if is_done(&mut guard, tree, scaffolding, &mut memo, id)? {
            completed.insert(id.clone());
        }
    }
    Ok(completed)
}

fn oldest_first(mut nodes: Vec<&GoalNode>) -> Vec<&GoalNode> {
    sort_by(&mut nodes, |a, b| a.created_at - b.created_at);
    nodes
}

/// Only leaves are work: what runs, else what is ready, else what is pending.
fn focus_nodes(tree: &GoalTree) -> Result<Vec<&GoalNode>, JsError> {
    let scaffolding = scaffolding_node_ids(tree);
    let work = |wanted: GoalStatus| {
        oldest_first(
            tree.nodes
                .iter()
                .map(|(_, node)| node)
                .filter(|n| {
                    n.id != tree.root_id && !scaffolding.contains(&n.id) && n.status == wanted
                })
                .collect(),
        )
    };
    let executing = work(GoalStatus::Executing);
    if !executing.is_empty() {
        return Ok(executing);
    }

    let completed = completed_node_ids(tree, &scaffolding)?;
    let ready = oldest_first(
        tree.nodes
            .iter()
            .filter(|(id, node)| {
                **id != tree.root_id
                    && !scaffolding.contains(*id)
                    && node.status == GoalStatus::Pending
                    && node.depends_on.iter().all(|d| completed.contains(d))
            })
            .map(|(_, node)| node)
            .collect(),
    );
    if !ready.is_empty() {
        return Ok(ready);
    }

    Ok(work(GoalStatus::Pending))
}

/// `buildGoalNarrativeFeedback(tree, seedText)`; no seed is the tree's task.
pub fn build_goal_narrative_feedback(
    tree: &GoalTree,
    seed_text: Option<&JsString>,
) -> Result<GoalNarrativeFeedback, JsError> {
    let language = if has_turkish_hint(seed_text.unwrap_or(&tree.task_description)) {
        FeedbackLanguage::Tr
    } else {
        FeedbackLanguage::En
    };
    let tr = language == FeedbackLanguage::Tr;
    let progress = calculate_progress(tree);
    let focus_tasks: Vec<JsString> = focus_nodes(tree)?
        .iter()
        .take(2)
        .map(|node| truncate_task(&node.task, 84))
        .collect();
    // An empty task is no task, as in `currentFocus ? …`.
    let focus = |i: usize| focus_tasks.get(i).filter(|t| !t.is_empty());
    let current = match focus(0) {
        Some(task) => quote(task),
        None if tr => "\"uygun sonraki adım\"".into(),
        None => "\"the next ready step\"".into(),
    };
    let next = match focus(1) {
        Some(task) => quote(task),
        None if tr => "bu adımı tamamlayıp bağımlı sonraki adıma geçeceğim".into(),
        None => "I'll finish this step and unlock the next dependency".into(),
    };
    let (done, total) = (progress.completed, progress.total);

    let narrative = if total == 0.0 {
        let task = quote(&truncate_task(&tree.task_description, 100));
        if tr {
            js!(
                "Aşama: tek adımlı yürütme. Durum: ayrıştırılmış alt adım yok. Şu an odak ",
                task,
                ". Sıradaki adım: görevi doğrudan çalıştıracağım."
            )
        } else {
            js!(
                "Stage: single-path execution. Status: no decomposed sub-steps. Current focus: ",
                task,
                ". Next: I'll execute the task directly."
            )
        }
    } else if done >= total {
        if tr {
            js!(
                "Aşama: kapanış. Durum: ",
                done,
                "/",
                total,
                " adım tamamlandı. Son aksiyon: son doğrulama turunu kapatıyorum. Sıradaki adım: sonucu net şekilde paylaşacağım."
            )
        } else {
            js!(
                "Stage: closeout. Status: ",
                done,
                "/",
                total,
                " steps complete. Last action: closing the final verification pass. Next: I'll package the result clearly for you."
            )
        }
    } else if tr {
        js!(
            "Aşama: plan yürütme. Durum: ",
            done,
            "/",
            total,
            " adım tamamlandı. Şu an odak ",
            current,
            ". Sıradaki adım: ",
            next,
            "."
        )
    } else {
        js!(
            "Stage: plan execution. Status: ",
            done,
            "/",
            total,
            " steps complete. Current focus: ",
            current,
            ". Next: ",
            next,
            "."
        )
    };

    Ok(GoalNarrativeFeedback {
        language,
        narrative,
        milestone: FeedbackMilestone {
            current: done,
            total,
            label: if tr { "adım" } else { "steps" },
        },
        focus_tasks,
    })
}

#[derive(Clone, Debug, Default)]
pub struct PlanMarkdownOptions {
    pub seed_text: Option<JsString>,
    pub updated: bool,
    /// Five when not given.
    pub max_steps: Option<f64>,
}

/// `array.slice(0, end).length`.
fn slice_len(length: usize, end: f64) -> usize {
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let end = if end < 0.0 {
        (length as f64 + end).max(0.0)
    } else {
        end.min(length as f64)
    };
    end as usize
}

pub fn format_goal_plan_markdown(
    tree: &GoalTree,
    options: &PlanMarkdownOptions,
) -> Result<JsString, JsError> {
    let feedback = build_goal_narrative_feedback(tree, options.seed_text.as_ref())?;
    let tr = feedback.language == FeedbackLanguage::Tr;
    let children = get_children(tree, &tree.root_id);
    let visible = slice_len(children.len(), options.max_steps.unwrap_or(5.0));
    let remaining = children.len() - visible;
    let heading = match (options.updated, tr) {
        (true, true) => "**Plan Güncellendi**",
        (true, false) => "**Plan Updated**",
        (false, true) => "**Çalışma Planı**",
        (false, false) => "**Execution Plan**",
    };
    let total = feedback.milestone.total;

    let mut lines = vec![
        JsString::from(heading),
        JsString::new(),
        if tr {
            js!("Bu işi ", total, " adıma ayırdım.")
        } else {
            js!("I broke this work into ", total, " steps.")
        },
        JsString::new(),
        js!("- ", feedback.narrative),
        js!(
            "- ",
            if tr { "Hedef" } else { "Goal" },
            ": ",
            truncate_task(&tree.task_description, 120)
        ),
    ];

    if visible > 0 {
        lines.push(JsString::new());
        lines.push(
            if tr {
                "Sıradaki adımlar:"
            } else {
                "Next steps:"
            }
            .into(),
        );
        for (index, node) in children.iter().take(visible).enumerate() {
            lines.push(js!(index + 1, ". ", truncate_task(&node.task, 110)));
        }
        if remaining > 0 {
            let count = number::number_to_string(remaining as f64);
            lines.push(if tr {
                js!("... ve ", count, " adım daha")
            } else {
                js!(
                    "... and ",
                    count,
                    " more step",
                    if remaining == 1 { "" } else { "s" }
                )
            });
        }
    }

    lines.push(JsString::new());
    lines.push(
        if tr {
            "İlerledikçe kısa durum güncellemeleri paylaşacağım."
        } else {
            "I'll keep sharing short progress updates as I move through these steps."
        }
        .into(),
    );

    Ok(text::join(&lines, "\n"))
}

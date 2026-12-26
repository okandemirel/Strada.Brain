//! `goals/goal-renderer.ts`: a goal tree as a monospace tree for any channel.

use std::collections::HashSet;

use sb_contracts::goals::types::{GoalNode, GoalNodeId, GoalStatus, GoalTree};
use sb_js::{DepthGuard, JsError, JsString, number, sort_by};

use crate::goals::goal_progress::{BAR_WIDTH, calculate_progress, render_progress_bar};
use crate::text::{self, js};
use crate::visualization::mermaid_renderer::{
    get_mermaid_ink_url, render_goal_tree_mermaid, wrap_mermaid_for_web,
};

fn icon(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Pending => "[ ]",
        GoalStatus::Executing => "[~]",
        GoalStatus::Completed => "[x]",
        GoalStatus::Failed => "[!]",
        GoalStatus::Skipped => "[-]",
    }
}

/// Past this many UTF-16 units the tree is cut.
const MAX_RENDER_LENGTH: usize = 3000;

const SPINNER_CHARS: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// As deep as Node's stack takes a recursion of this shape.
pub(crate) const RECURSION_LIMIT: usize = 4_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderFormat {
    #[default]
    Ascii,
    Mermaid,
}

#[derive(Clone, Debug, Default)]
pub struct GoalRendererOptions {
    /// Annotates the nodes that could run side by side.
    pub annotate_parallelizable: bool,
    pub format: RenderFormat,
    /// `"web"` takes the diagram inline.
    pub channel_type: Option<String>,
}

fn escape_html(value: &JsString) -> JsString {
    let mut out = text::replace(value.units(), "&", "g", "&amp;");
    out = text::replace(&out, "<", "g", "&lt;");
    out = text::replace(&out, ">", "g", "&gt;");
    JsString::from_units(out)
}

/// The tree with status icons, under a progress bar when it has sub-goals.
pub fn render_goal_tree(
    tree: &GoalTree,
    options: Option<&GoalRendererOptions>,
) -> Result<JsString, JsError> {
    if let Some(options) = options.filter(|o| o.format == RenderFormat::Mermaid) {
        let mermaid = render_goal_tree_mermaid(tree);
        return Ok(if options.channel_type.as_deref() == Some("web") {
            wrap_mermaid_for_web(&mermaid)
        } else {
            get_mermaid_ink_url(&mermaid).into()
        });
    }

    let Some(root) = tree.nodes.get(&tree.root_id) else {
        return Ok(JsString::from("(empty tree)"));
    };

    let mut lines = vec![js!(icon(root.status), " ", escape_html(&root.task))];
    let children = get_children(tree, &tree.root_id);

    if !children.is_empty() {
        let progress = calculate_progress(tree);
        lines.push(render_progress_bar(progress.completed, progress.total, BAR_WIDTH)?.into());
    }

    let parallelizable = options
        .filter(|o| o.annotate_parallelizable)
        .and_then(|_| parallelizable_ids(tree));

    let mut guard = DepthGuard::new(RECURSION_LIMIT);
    for (i, child) in children.iter().enumerate() {
        render_node(
            &mut guard,
            tree,
            &child.id,
            "",
            i + 1 == children.len(),
            &mut lines,
            parallelizable.as_ref(),
        )?;
    }

    let output = text::join(&lines, "\n");
    if output.len() <= MAX_RENDER_LENGTH {
        return Ok(output);
    }
    let summary = summarize_tree(tree);
    let mut output = text::head(&output, MAX_RENDER_LENGTH - 100);
    // Cut to the last complete line.
    if let Some(newline) = output.last_index_of(&JsString::from("\n"), None)
        && newline > 0
    {
        output = text::head(&output, newline);
    }
    Ok(js!(
        output,
        "\n...\n",
        summary,
        "\n(Full tree available via /api/goals)"
    ))
}

/// The pending nodes whose dependencies are all done, when there are two or more.
fn parallelizable_ids(tree: &GoalTree) -> Option<HashSet<GoalNodeId>> {
    let completed: HashSet<&GoalNodeId> = tree
        .nodes
        .iter()
        .filter(|(id, node)| node.status == GoalStatus::Completed || **id == tree.root_id)
        .map(|(id, _)| id)
        .collect();
    let ready: HashSet<GoalNodeId> = tree
        .nodes
        .iter()
        .filter(|(id, node)| {
            **id != tree.root_id
                && node.status == GoalStatus::Pending
                && node.depends_on.iter().all(|dep| completed.contains(dep))
        })
        .map(|(id, _)| id.clone())
        .collect();
    (ready.len() >= 2).then_some(ready)
}

/// One line of the counts by status, the root left out.
pub fn summarize_tree(tree: &GoalTree) -> String {
    let count = |status: GoalStatus| {
        tree.nodes
            .iter()
            .filter(|(id, node)| **id != tree.root_id && node.status == status)
            .count()
    };
    let total = tree
        .nodes
        .iter()
        .filter(|(id, _)| **id != tree.root_id)
        .count();
    let parts: Vec<String> = [
        (GoalStatus::Completed, "complete"),
        (GoalStatus::Executing, "running"),
        (GoalStatus::Pending, "pending"),
        (GoalStatus::Failed, "failed"),
        (GoalStatus::Skipped, "skipped"),
    ]
    .into_iter()
    .filter_map(|(status, word)| {
        let n = count(status);
        (n > 0).then(|| format!("{n} {word}"))
    })
    .collect();
    format!("{total} sub-goals: {}", parts.join(", "))
}

/// The children of a node, oldest first.
pub(crate) fn get_children<'a>(tree: &'a GoalTree, parent_id: &str) -> Vec<&'a GoalNode> {
    let mut children: Vec<&GoalNode> = tree
        .nodes
        .iter()
        .map(|(_, node)| node)
        .filter(|node| node.parent_id.as_deref() == Some(parent_id))
        .collect();
    sort_by(&mut children, |a, b| a.created_at - b.created_at);
    children
}

fn render_node(
    guard: &mut DepthGuard,
    tree: &GoalTree,
    node_id: &str,
    prefix: &str,
    is_last: bool,
    lines: &mut Vec<JsString>,
    parallelizable: Option<&HashSet<GoalNodeId>>,
) -> Result<(), JsError> {
    let Some(node) = tree.nodes.get(node_id) else {
        return Ok(());
    };

    let connector = if is_last { "\\-- " } else { "+-- " };
    let mut line = js!(
        prefix,
        connector,
        icon(node.status),
        " ",
        escape_html(&node.task)
    );

    let truthy = |time: Option<f64>| time.filter(|t| *t != 0.0 && !t.is_nan());
    if node.status == GoalStatus::Completed
        && let (Some(started), Some(completed)) =
            (truthy(node.started_at), truthy(node.completed_at))
    {
        let ms = completed - started;
        let duration = if ms < 1000.0 {
            format!("{}ms", number::number_to_string(ms))
        } else {
            format!("{}s", number::to_fixed(ms / 1000.0, 1)?)
        };
        line.push_str(&format!(" ({duration})"));
    }

    if node.status == GoalStatus::Executing {
        let index = (sb_rt::date_now() / 100.0).floor() % 10.0;
        // The clock is past 1970, so the index is one of the ten.
        let spinner = SPINNER_CHARS.get(index as usize).copied();
        line.push_str(" ");
        line.push_str(spinner.unwrap_or("undefined"));
    }

    if parallelizable.is_some_and(|ids| ids.contains(node_id)) {
        line.push_str(" (parallelizable)");
    }

    lines.push(line);

    let child_prefix = format!("{prefix}{}", if is_last { "    " } else { "|   " });
    let children = get_children(tree, node_id);
    for (i, child) in children.iter().enumerate() {
        guard.enter(|guard| {
            render_node(
                guard,
                tree,
                &child.id,
                &child_prefix,
                i + 1 == children.len(),
                lines,
                parallelizable,
            )
        })??;
    }
    Ok(())
}

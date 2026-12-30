//! The prompt a GDD draft is asked with.

use sb_js::JsString;

/// `GDD_DRAFT_PROMPT(idea, revisionNote?, currentDraftPath?)`.
pub(crate) fn gdd_draft_prompt(
    idea: &JsString,
    revision_note: Option<&JsString>,
    current_draft_path: Option<&str>,
) -> JsString {
    // An empty note is no note, and an empty path no path.
    let note = revision_note.filter(|n| !n.is_empty());
    let draft = current_draft_path.filter(|p| !p.is_empty());
    let mut out = JsString::from(
        "You are writing the game design document for a game that will then be built autonomously by this same system.\n\nGAME IDEA:\n",
    );
    out.push(idea);
    out.push_str("\n\n");
    if let Some(note) = note {
        out.push_str("REVISION REQUEST FROM THE DESIGNER (address it fully):\n");
        out.push(note);
        out.push_str("\n");
    }
    // A revision names the draft it revises.
    if note.is_some()
        && let Some(draft) = draft
    {
        out.push_str(&format!(
            "The current draft is `{draft}` — revise THAT file in place (same path); do not write a new one.\n"
        ));
    }
    out.push_str(
        "\nWrite a complete, buildable GDD and save it as a markdown file under docs/ in this project (e.g. docs/<GameName>_GDD.md). The document is the ONLY instruction the build will receive, so it must be concrete and exhaustive:\n- Pillars and fantasy, core loop, win/lose rules\n- Mechanics and game elements as an explicit schedule/table (each element: name, behaviour, rules) — the build reads this table literally\n- Level/progression structure and what happens between levels\n- Art/presentation direction concrete enough to build placeholder visuals from\n- Constraints: built WITH Strada.Core modules, verified by headless compile + PlayMode tests + captured frames\n\nDo not ask questions — make strong, coherent choices and write them down. End your result with the project-relative path of the file you wrote.",
    );
    out
}

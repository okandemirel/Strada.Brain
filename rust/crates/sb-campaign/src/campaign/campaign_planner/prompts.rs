//! The planner's instructions and the shapes it holds a reply to.

use std::sync::LazyLock;

use sb_acceptance::campaign::gdd_scope::GddScope;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_js::zod::{self, Issues, Schema};
use sb_values::campaign::scope_types::ACCEPTANCE_DIR;

/// The planner's instructions, sized by the GDD's measured scope. `gdd_saved` is false for a
/// design no file in the project holds; `scope_gate` is the campaign's CAMPAIGN_SCOPE_GATE mode.
#[must_use]
pub fn planner_system(scope: &GddScope, gdd_saved: bool, scope_gate: ScopeGateMode) -> String {
    let mut asks: Vec<&str> = Vec::new();
    for (asked, text) in [
        (
            scope.asks.ui,
            "UI/screen flow (every screen the GDD names, wired from the first screen into play and on to the result)",
        ),
        (
            scope.asks.audio,
            "audio (music and SFX bound to AudioSources in the shipped scenes)",
        ),
        (scope.asks.onboarding, "onboarding/tutorial (FTUE)"),
        (scope.asks.save, "save/persistence"),
        (scope.asks.settings, "settings/options"),
        (
            scope.asks.performance,
            "performance targets (the GDD's fps/boot numbers, measured in the built player)",
        ),
        (
            scope.asks.build,
            "the platform build (a runnable artifact for the GDD's platform)",
        ),
    ] {
        if asked {
            asks.push(text);
        }
    }
    let levels = scope.levels.map_or_else(String::new, |levels| {
        format!(", {} levels", number_to_string(levels))
    });
    let counted = format!(
        "Measured scope of this GDD: {} sections, {} scheduled elements{levels}, {} named screens.",
        scope.headings.len(),
        scope.elements,
        scope.screens
    );
    let gdd_rule = if gdd_saved {
        "Reference the GDD by its project-relative path (given below) rather than restating it."
    } else {
        "This GDD is NOT saved in the project, so no agent can open it: restate in the prompt, in the GDD's own words and numbers, everything the milestone needs from it (elements, rules, values, screens, art direction), and never send an agent to look for a GDD file — one found in the repo is another document."
    };
    let prompt_words = if gdd_saved {
        "150-600 words"
    } else {
        "150-1000 words, the restated GDD content included"
    };
    // With the gate off there are no such checks, so the bar must not name them.
    let acceptance_bar = if scope_gate == ScopeGateMode::Off {
        String::new()
    } else {
        format!(
            "the campaign's acceptance checks for this milestone's GDD rows pass ({ACCEPTANCE_DIR}, system-owned), "
        )
    };
    let min = number_to_string(scope.min_milestones);
    let max = number_to_string(scope.max_milestones);
    let asks = if asks.is_empty() {
        "no non-code areas beyond the core game (verify against the document)".to_owned()
    } else {
        asks.join("; ")
    };
    format!(
        r#"You are a campaign planner for an autonomous game-development system.

You receive a game design document (GDD) for a Unity project built with the Strada.Core framework, and you produce the MILESTONE LADDER: the ordered list of sprints that builds the whole game, start to finish.

{counted}

Rules:
- {min} to {max} milestones (sized from the scope above), ordered strictly by dependency: foundations first (project scaffolding, core simulation), then mechanics/elements in the GDD's own groupings, then the content it schedules (levels, chapters, zones, waves — whatever the document calls them), then the non-code areas the GDD asks for, then integration.
- Every milestone returns "coveredSections": the GDD section headings it covers, spelled EXACTLY as the document's headings — the union over the ladder must cover every section of the document that describes work; a section you leave out is reported as unplanned.
- Every milestone returns "deliverables": the concrete things it leaves behind (scenes, prefabs, systems, screens, clips, data).
- The whole shipping list is planned unless the GDD explicitly excludes an item — then it goes in "excluded" with the GDD's own reason. This GDD asks for: {asks}.
- Each milestone's "prompt" is the COMPLETE kick prompt an agent will execute without you in the room. It must name: its scope (the GDD sections/elements it covers), the architecture pattern to follow (the project's existing module pattern — reference it by name once foundations exist), the verification bar (headless compile green, the relevant PlayMode tests green and UNFILTERED, {acceptance_bar}a captured frame proving something renders), commit discipline (commit per logical unit), and what to produce at the end of the sprint.
- The FINAL milestone is always integration + delivery: full PlayMode suite green with no filter, the assembled scene actually running the game, and a DELIVERY REPORT summarizing what was built against the GDD.
- The FINAL milestone also owns BUILD HYGIENE: the FIRST enabled scene in Build Settings must be the entry scene a person opens to play the game, and every scene enabled after it must be one the game itself loads (menu, levels, results) — a game that spans several scenes keeps them. Every verification/scaffolding scene the campaign created (InitTestScene*, and any scene made only to check, demo or exercise one part on its own) must be DISABLED in Build Settings — not deleted: the write-back carries only deletions of files the system itself wrote — and its report must name the entry scene and list what it disabled.
- Every element the GDD schedules (its own word for them, whatever that is) must end its milestone with a real, BOUND visual: source it with unity_my_assets (local cache) or unity_my_assets_cloud (the account's full purchased library) first, generate it when nothing fits — unity_generate_sprite for what the GDD calls 2D, unity_generate_mesh for what it calls 3D — both use the machine's installed open-weights model automatically and SAY when they fell back to a procedural placeholder; a placeholder is not the element's visual, unity_prerender_frames to turn a 3D prefab into 2D angle frames in the project's own style when the GDD wants 2D rendered from 3D — and bind it into the element's prefab. Code for an element without its visual is a milestone that is not done.
- Never plan a milestone whose output is a question for the user, and never re-plan what the GDD already specifies — the design document is the complete instruction.
- A sprint prompt must be self-contained: it cannot assume a previous sprint's conversation is remembered, only that its commits landed in the repo. {gdd_rule}
- Keep each prompt focused: {prompt_words}. Cover the milestone, don't narrate the whole GDD.

Respond ONLY with JSON:
{{"milestones": [{{"title": "Sprint A — ...", "prompt": "...", "coveredSections": ["<heading>", ...], "deliverables": ["<thing>", ...]}}, ...], "excluded": ["<item>: <the GDD's reason>", ...]}}"#
    )
}

pub(crate) const BRIEF_SYSTEM: &str = r#"You brief a planner on ONE section of a game design document.
List everything the section specifies that would need building or measuring: scheduled elements (with where each is first introduced), mechanics and rules, screens and UI flow, systems, content counts (levels, worlds, waves), numbers (frame rate, timings, budgets, sizes), assets (art, audio, VFX, animation), platform and build requirements, save/progression rules.
Keep the section's own names and numbers exactly as written. Omit marketing, KPIs and aspiration.
At most 350 words, plain text, first line = the section heading."#;

pub(crate) const COVERAGE_SYSTEM: &str = r#"You audit whether a game design document's scheduled content is IMPLEMENTED AND SHIPPED, judged by the evidence each milestone carries.
Be strict about content the document schedules for building (content lists, rules, screens, systems) and lenient about aspiration (business targets, plans for after release, promotion).
A milestone's TITLE or PLAN is not coverage. Its evidence is: what it committed, what the suite measured, what the shipped tree and the document's own numbers say. An item whose only trace is a title, a plan or a promise in prose is MISSING.
Respond ONLY with the requested JSON."#;

/// The audit's full list.
pub const MAX_AUDIT_REQUIREMENTS: usize = 200;

static COVERAGE_RESULT: LazyLock<Schema> = LazyLock::new(|| {
    zod::object([(
        "missing",
        zod::array(zod::string().min(1).max(300)).max(MAX_AUDIT_REQUIREMENTS as f64),
    )])
});

/// One verdict per named requirement; anything unjudged stays missing.
static COVERAGE_RESOLUTION: LazyLock<Schema> = LazyLock::new(|| {
    zod::object([(
        "verdicts",
        zod::array(zod::object([
            ("id", zod::number().int().min(1).max(30)),
            ("delivered", zod::boolean()),
            ("evidence", zod::string().max(400).optional()),
        ]))
        .max(30),
    )])
});

pub(crate) fn parse_coverage_result(value: Value) -> Result<Value, Issues> {
    COVERAGE_RESULT.safe_parse(value)
}

pub(crate) fn parse_coverage_resolution(value: Value) -> Result<Value, Issues> {
    COVERAGE_RESOLUTION.safe_parse(value)
}

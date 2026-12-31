//! `agents/autonomy/strada-conformance.ts`: the framework's gates. This module holds the guard and
//! the order its gates are asked in; [`project_fs`] reads the project, [`run_facts`] what the run
//! did, and [`rules`] judges.

mod project_fs;
mod rules;
mod run_facts;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_js::JsError;
use sb_values::agents::context::strada_work_division::STRADA_WORK_DIVISION;

use super::run_design_doc::RunDesignDoc;
use crate::unity::rules::bypass::FrameworkBypass;
use crate::unity::rules::services::UnregisteredService;
use crate::unity::rules::view_layer::ViewLayerAssessment;
use crate::unity::rules::wiring::SceneWiringReport;

pub use project_fs::{conformance_project_path, is_test_source_path};
pub use rules::assets::{SceneRendererCensus, count_scene_renderers_impl};

/// Test seam for the original's `readFileSync` spy: start (or clear) this thread's record.
#[cfg(any(test, feature = "test-hooks"))]
pub fn record_reads() {
    crate::text::record_reads();
}

/// Test seam: the files read on this thread since [`record_reads`].
#[cfg(any(test, feature = "test-hooks"))]
pub fn recorded_reads() -> Vec<String> {
    crate::text::recorded_reads()
}

pub(crate) type Views = Option<Rc<ViewLayerAssessment>>;
pub(crate) type Wiring = Option<Rc<SceneWiringReport>>;
pub(crate) type Unregistered = Rc<Vec<UnregisteredService>>;
pub(crate) type Bypasses = Rc<Vec<FrameworkBypass>>;

/// What a gate can throw.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Node's file system message.
    #[error("{0}")]
    Fs(String),
    #[error("{}", .0.message)]
    Js(JsError),
}

impl From<JsError> for Error {
    fn from(error: JsError) -> Self {
        Error::Js(error)
    }
}

/// One `.cs` file and its line count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSize {
    pub path: String,
    pub lines: usize,
}

/// A directory listing the caller provides.
pub type Listing = Rc<dyn Fn(&str) -> Vec<String>>;
/// The sources with their lengths, from the caller.
pub type SourceSizes = Rc<dyn Fn(&str) -> Vec<SourceSize>>;

#[derive(Clone, Default)]
pub struct ConformanceGuardOptions {
    pub enabled: Option<bool>,
    pub framework_paths_only: Option<bool>,
    /// Absolute project root, needed to inspect a module directory on disk.
    pub project_path: Option<String>,
    /// Defaults to a real directory listing.
    pub list_dir: Option<Listing>,
    /// Every `.asmdef` under a module, relative to it. Defaults to a real walk.
    pub list_asmdefs: Option<Listing>,
    /// Every `.cs` under a directory with its line count.
    pub read_source_sizes: Option<SourceSizes>,
    /// Contents of the `.cs` files under a test assembly's directory.
    pub read_test_sources: Option<Listing>,
    /// The design document a campaign run is held to.
    pub design_doc: Option<RunDesignDoc>,
}

/// How many times a run is asked to start the game before the gate gives up.
const NEVER_RUN_GATE_LIMIT: u32 = 3;
const UNBOUND_PREFABS_GATE_LIMIT: u32 = 3;
const NOTHING_DRAWN_GATE_LIMIT: u32 = 3;
/// The budget of every gate that had none.
const GATE_ASK_LIMIT: u32 = 3;
const ASSETS_UNSOURCED_GATE_LIMIT: u32 = 2;
const ELEMENT_ASSET_COVERAGE_GATE_LIMIT: u32 = 2;
/// Where a class stops being one thing.
pub(crate) const MAX_SOURCE_LINES: usize = 200;

/// What a budgeted gate says when it asks for the last time.
fn last_ask_note(last: bool) -> &'static str {
    if last {
        " This is the last time this is asked. If it still holds when you finish, say so in \
         your report — name what is left and why — rather than reporting the work as done."
    } else {
        ""
    }
}

/// A `Set` of texts, in insertion order.
#[derive(Default)]
pub(crate) struct OrderedSet {
    order: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedSet {
    pub(crate) fn add(&mut self, item: String) {
        if self.seen.insert(item.clone()) {
            self.order.push(item);
        }
    }

    pub(crate) fn items(&self) -> &[String] {
        &self.order
    }
}

#[derive(Default)]
pub(crate) struct Asked {
    raised: u32,
    at_call: Option<u64>,
}

#[derive(Default)]
pub(crate) struct State {
    consulted_authoritative_source: bool,
    /// Framework code this run wrote by hand, and what Strada generators wrote.
    framework_writes: HashSet<String>,
    generated_files: HashSet<String>,
    /// A generator call failed and none has succeeded since.
    generator_failed: bool,
    attempted_playmode_verification: bool,
    searched_owned_assets: bool,
    authored_art_files: OrderedSet,
    /// How many times each gate was raised, and the tool-call count when it last was.
    asks: HashMap<&'static str, Asked>,
    written_sources: HashSet<String>,
    tool_calls_seen: u64,
    census: Option<project_fs::Taken>,
    /// Bumped by every `track_tool_call`: any tool may have written.
    generation: u64,
    touched_module_roots: OrderedSet,
    touched_renderable_files: OrderedSet,
    wrote_project_code: bool,
}

/// One guard is built per run. Its methods take `&self`: `prepare` reads while tool calls come in.
pub struct StradaConformanceGuard {
    pub(crate) deps: Option<StradaDepsStatus>,
    pub(crate) options: ConformanceGuardOptions,
    pub(crate) state: RefCell<State>,
    /// A frame older than this was captured by an earlier run.
    pub(crate) started_at_ms: f64,
}

impl StradaConformanceGuard {
    pub fn new(deps: Option<StradaDepsStatus>, options: ConformanceGuardOptions) -> Self {
        Self {
            deps,
            options,
            state: RefCell::default(),
            started_at_ms: sb_rt::date_now(),
        }
    }

    /// `opts?.projectPath`, where it holds something.
    pub(crate) fn project_path(&self) -> Option<&str> {
        self.options
            .project_path
            .as_deref()
            .filter(|p| !p.is_empty())
    }

    /// The `attemptedPlaymodeVerification` field.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn attempted_playmode_verification_for_tests(&self) -> bool {
        self.state.borrow().attempted_playmode_verification
    }

    /// The first gate that is open and may still be asked.
    pub fn get_prompt(&self) -> Result<Option<String>, Error> {
        // A disabled guard raises no gate at all.
        if !self.is_enabled() {
            return Ok(None);
        }
        if let Some(prompt) = self.module_prompt()? {
            return Ok(Some(prompt));
        }
        let views = self.cached(|c| &c.views, || self.assess_views())?;
        if let Some(prompt) = self.view_prompt(views.as_deref())? {
            return Ok(Some(prompt));
        }
        if let Some(prompt) = self.framework_prompt()? {
            return Ok(Some(prompt));
        }
        if let Some(prompt) = self.reference_prompt()? {
            return Ok(Some(prompt));
        }
        let wiring = self.cached(|c| &c.wiring, || self.assess_wiring())?;
        if let Some(prompt) = self.wiring_prompt(wiring.as_deref()) {
            return Ok(Some(prompt));
        }
        if let Some(prompt) = self.code_shape_prompt()? {
            return Ok(Some(prompt));
        }
        if let Some(prompt) = self.art_prompt()? {
            return Ok(Some(prompt));
        }
        if let Some(prompt) = self.nothing_drawn_prompt()? {
            return Ok(Some(prompt));
        }
        Ok(self.run_prompt(wiring.as_deref()))
    }

    fn module_prompt(&self) -> Result<Option<String>, Error> {
        let incomplete = self.cached(|c| &c.incomplete_modules, || self.incomplete_modules())?;
        if !incomplete.is_empty()
            && let Some(last) = self.ask("module-incomplete", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA MODULE INCOMPLETE] These module directories are missing what makes them a \
                 module: {}. A module without a *ModuleConfig.cs is never registered with the \
                 framework, and without an .asmdef it cannot compile against Strada.Core at all — \
                 the folder layout alone does nothing. Create them before declaring the task \
                 complete: strada_create_module with `path` set to that folder creates whichever \
                 is missing and keeps every file already there unchanged.{}",
                incomplete.join("; "),
                last_ask_note(last)
            )));
        }

        // Ahead of the coverage gate: a duplicate name means nothing compiles at all.
        let duplicates = self.cached(
            |c| &c.duplicate_assemblies,
            || self.duplicate_assembly_names(),
        )?;
        if !duplicates.is_empty()
            && let Some(last) = self.ask("duplicate-assembly", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA DUPLICATE ASSEMBLY] Two .asmdef files claim the same assembly name: {}. \
                 Unity requires assembly names to be unique across the project and refuses to \
                 compile ANY assembly while a duplicate exists. Delete the one that does not \
                 belong or rename it, and make sure each test file sits under the assembly meant \
                 to compile it — a .cs beside a Tests/ root .asmdef belongs to neither \
                 Tests/Runtime nor Tests/Editor.{}",
                duplicates.join("; "),
                last_ask_note(last)
            )));
        }
        Ok(None)
    }

    fn view_prompt(&self, views: Option<&ViewLayerAssessment>) -> Result<Option<String>, Error> {
        let Some(views) = views else {
            return Ok(None);
        };
        // Ahead of the view question: a scene with no camera draws nothing at all.
        if !views.camersless_scenes.is_empty()
            && let Some(last) = self.ask("no-camera", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA NO CAMERA] {} holds no Camera, so nothing in it is drawn — not the \
                 prefabs, whatever they carry, and not a view layer. Add a camera to the scene \
                 spec you pass to unity_scene_build.{}{}",
                views.camersless_scenes.join(", "),
                self.also_open()?,
                last_ask_note(last)
            )));
        }
        if !views.has_views
            && let Some(last) = self.ask("nothing-renders", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA NOTHING RENDERS] This project has {} prefab(s) and {} script(s), and not \
                 one of those scripts derives from MonoBehaviour or touches Strada.Core's view \
                 layer. Nothing can put a prefab on screen, so nothing is playable — passing \
                 tests do not change that, because they call services directly and never go \
                 through a scene. Strada.Core provides this bridge and it is the supported way: \
                 Strada.Core.Sync.EntityView (a MonoBehaviour on the prefab), EntityMediator and \
                 MediatorRegistry to bind an entity to its view, ViewRegistry and ViewPool for \
                 spawning, ViewSyncRunner to drive them, and Strada.Core.Patterns.View / IView \
                 for plain non-entity views. Services and systems are deliberately NOT \
                 MonoBehaviours — do not make them one; add views that observe them. Read the \
                 framework before writing this: the types above are in \
                 Packages/Submodules/Strada.Core/Runtime/Sync and Runtime/Patterns.{}{}",
                views.prefab_count,
                views.script_count,
                self.also_open()?,
                last_ask_note(last)
            )));
        }
        Ok(None)
    }

    /// A service registered nowhere, then what the project built that the framework ships.
    fn framework_prompt(&self) -> Result<Option<String>, Error> {
        let unregistered =
            self.cached(|c| &c.unregistered_services, || self.assess_unregistered())?;
        if let Some(first) = unregistered.first()
            && let Some(last) = self.ask("service-unregistered", GATE_ASK_LIMIT)
        {
            let named = unregistered
                .iter()
                .take(6)
                .map(|u| format!("{} ({})", u.name, u.file))
                .collect::<Vec<_>>()
                .join("; ");
            let more = match unregistered.len() {
                n if n > 6 => format!(", and {} more", n - 6),
                _ => String::new(),
            };
            let these = if unregistered.len() == 1 {
                "This service is"
            } else {
                "These services are"
            };
            let first = &first.name;
            return Ok(Some(format!(
                "[STRADA SERVICE UNREGISTERED] {these} declared and registered nowhere: \
                 {named}{more}. Strada.Core resolves a service from its container, so one that is \
                 never registered can only be reached with `new` or a hunt through the scene — \
                 the controllers, systems and views that should take it as a dependency cannot \
                 get it, and a green suite proves nothing here because a test constructs it \
                 directly. Register each one in the owning module's ModuleConfig.Configure: \
                 builder.RegisterService<I{first}, {first}>() when it has an interface, \
                 builder.RegisterService<{first}>() when it does not. A service that genuinely \
                 belongs to no module belongs nowhere — give it a module.{}{}",
                self.also_open()?,
                last_ask_note(last)
            )));
        }

        let bypasses = self.cached(|c| &c.bypass, || self.assess_bypass())?;
        if !bypasses.is_empty()
            && let Some(last) = self.ask("reimplemented", GATE_ASK_LIMIT)
        {
            let listed = bypasses
                .iter()
                .map(|b| format!("{} {} (use {})", b.count, b.what, b.instead))
                .collect::<Vec<_>>()
                .join("; ");
            return Ok(Some(format!(
                "[STRADA REIMPLEMENTED] This project built its own version of things Strada.Core \
                 already provides: {listed}. This is not a style note — a hand-rolled equivalent \
                 misses what the framework's version is wired into: its logging carries module \
                 categories and levels the editor tools read, its bus is what the module graph \
                 and the dependency views are built on. Read the subsystem before replacing it; \
                 if it genuinely does not fit, say why rather than working around it silently.{}",
                last_ask_note(last)
            )));
        }
        Ok(None)
    }

    /// References that reach nothing: the specific complaints before "not assembled".
    fn reference_prompt(&self) -> Result<Option<String>, Error> {
        let dangling = self.cached(|c| &c.dangling, || self.dangling_asset_references())?;
        if !dangling.is_empty()
            && let Some(last) = self.ask("reference-dangling", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA REFERENCE DANGLING] These assets reference a guid that no asset in this \
                 project has: {}. Unity resolves such a field to null, and a config written as \
                 `_field != null ? _field : CreateInstance<...>()` turns that null into an empty \
                 object silently — no error, no warning, and nothing spawned at run time. Point \
                 the field at the asset that exists, or create the asset the guid names. A \
                 passing suite does not catch this: tests that call services directly never load \
                 the asset.{}",
                dangling.join("; "),
                last_ask_note(last)
            )));
        }

        let unbound = self.cached(|c| &c.unbound_prefabs, || self.unbound_prefab_configs())?;
        if !unbound.is_empty()
            && let Some(last) = self.ask("prefabs-unbound", UNBOUND_PREFABS_GATE_LIMIT)
        {
            let note = if last {
                " This is the last time this is asked. If it is still unbound when you finish, the \
                 game does not render and must be reported that way rather than as delivered."
            } else {
                ""
            };
            return Ok(Some(format!(
                "[STRADA PREFABS UNBOUND] These configs declare prefab fields and no asset \
                 instance exists for them: {}. Unity resolves a config to its data through an \
                 .asset that points at the script's guid; with no such asset every field is null \
                 at run time and no prefab will ever be spawned, however many prefabs sit in the \
                 project. unity_scene_build creates it: its spec takes assets as {{id, type, path, \
                 fields}}, and a field of kind \"prefab\" resolves to a saved prefab asset rather \
                 than a scene instance. Create the asset, assign every prefab field, and give the \
                 scene something that reads it. A passing PlayMode suite does not show this.{note}",
                unbound.join(", ")
            )));
        }
        Ok(None)
    }

    fn wiring_prompt(&self, wiring: Option<&SceneWiringReport>) -> Option<String> {
        let wiring = wiring.filter(|w| !w.wired)?;
        let last = self.ask("not-assembled", GATE_ASK_LIMIT)?;
        let problems = wiring
            .problems
            .iter()
            .map(|p| p.detail.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        Some(format!(
            "[STRADA GAME NOT ASSEMBLED] This run wrote game code but the project is not a \
             runnable game: {problems}. A ModuleConfig class does nothing until a ModuleConfig \
             ASSET exists for it, and nothing runs until a scene holds a GameBootstrapper whose \
             _gameConfig points at a GameBootstrapperConfig listing those assets. Use \
             unity_scene_build with a scene spec; it needs no Unity Editor open. The spec must \
             carry three things or it assembles an empty scene: an asset of type \
             Strada.Core.Bootstrap.GameBootstrapperConfig, an object with a \
             Strada.Core.Bootstrap.GameBootstrapper component, and that component's _gameConfig \
             field with kind \"reference\" pointing at the asset id. A spec that names neither \
             assembles a scene with no bootstrapper at all, however many times the tool is \
             called. Anything the game spawns at runtime belongs in the same spec as an object \
             with a prefabPath and keepInScene: false. If that tool is not among the ones you \
             have, this project's Strada.MCP submodule predates it: say so plainly rather than \
             reporting the task complete, because the project still only compiles.{}",
            last_ask_note(last)
        ))
    }

    /// An empty test assembly, a file too long, an assembly with no tests.
    fn code_shape_prompt(&self) -> Result<Option<String>, Error> {
        let empty = self.cached(
            |c| &c.empty_test_assemblies,
            || self.empty_test_assemblies(),
        )?;
        if !empty.is_empty()
            && let Some(last) = self.ask("test-assembly-empty", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA TEST ASSEMBLY EMPTY] These test assemblies contain no test at all: {}. An \
                 .asmdef with no [Test] or [UnityTest] beside it compiles to an empty assembly, \
                 reports zero failures because it runs nothing, and makes the coverage rule pass \
                 while covering nothing. Write the tests, or delete the assembly and stop \
                 claiming it.{}",
                empty.join("; "),
                last_ask_note(last)
            )));
        }

        let oversized = self.cached(|c| &c.oversized, || self.oversized_sources())?;
        if !oversized.is_empty()
            && let Some(last) = self.ask("file-too-long", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA FILE TOO LONG] These files are past {MAX_SOURCE_LINES} lines: {}. Split \
                 them the way the framework already divides work: {STRADA_WORK_DIVISION}. A \
                 signal handler is usually the cheapest cut — it takes one action out whole, with \
                 its own test.{}",
                oversized.join("; "),
                last_ask_note(last)
            )));
        }

        let untested = self.cached(|c| &c.untested, || self.untested_assemblies())?;
        if !untested.is_empty()
            && let Some(last) = self.ask("module-tests-missing", GATE_ASK_LIMIT)
        {
            return Ok(Some(format!(
                "[STRADA MODULE TESTS MISSING] These assemblies have no test assembly of their \
                 own: {}. Each assembly is its own compilation unit, so each needs its own tests \
                 — `<Assembly>.Tests` for play-mode and `<Assembly>.Editor.Tests` for edit-mode, \
                 each referencing only the assembly it tests. Unity allows ONE .asmdef per \
                 folder, so give each its own directory (Tests/Runtime/<Assembly>/ and \
                 Tests/Editor/<Assembly>/); several .asmdef files in one folder makes the whole \
                 project fail to build. One shared test assembly referencing every layer defeats \
                 the split: no layer can be tested in isolation and a change anywhere rebuilds \
                 everything.{}",
                untested.join("; "),
                last_ask_note(last)
            )));
        }
        Ok(None)
    }

    /// Art: what the user owns, then what each scheduled element has.
    fn art_prompt(&self) -> Result<Option<String>, Error> {
        // Cheapest to clear, and its window closes once the art exists.
        if let Some(unsourced) = self.assets_unsourced_reason()?
            && let Some(last) = self.ask("assets-unsourced", ASSETS_UNSOURCED_GATE_LIMIT)
        {
            let note = if last {
                " This is the last time this is asked. If the tool is not among the ones you have, \
                 this project's Strada.MCP submodule predates it — say so rather than shipping a \
                 scene with nothing in it."
            } else {
                ""
            };
            return Ok(Some(format!(
                "[STRADA ASSETS UNSOURCED] {unsourced}. Run unity_my_assets_cloud — it searches \
                 the Asset Store packages already downloaded on this machine, needs no Editor, no \
                 login and no network, and reports what is inside each package rather than only \
                 its name. A model the user bought beats one that has to be made: art the user \
                 already owns costs nothing to use and is easy to miss, because nothing else asks \
                 for it.{note}"
            )));
        }

        let coverage = self.cached(
            |c| &c.element_coverage,
            || Ok(self.element_asset_coverage_reason()?.map(Rc::from)),
        )?;
        if let Some(coverage) = coverage
            && let Some(last) = self.ask("element-assets", ELEMENT_ASSET_COVERAGE_GATE_LIMIT)
        {
            let note = if last {
                " This is the last time this is asked. If elements still have no bound art when \
                 you finish, report the game as partially delivered and say which elements are \
                 invisible."
            } else {
                ""
            };
            return Ok(Some(format!(
                "[STRADA ELEMENT ASSETS MISSING] {coverage}. Every element the design document \
                 schedules must be VISIBLE, not only implemented. For each named element: first \
                 run unity_my_assets_cloud for art the user already owns; when nothing fits, \
                 generate it — unity_generate_sprite makes an image, unity_generate_mesh makes a \
                 model, and the design's own description of the element decides which it needs (a \
                 model is not a sprite) — then bind the asset into the element's prefab (a \
                 SpriteRenderer's sprite field, a MeshFilter's mesh, a config asset's reference). \
                 An asset on disk that nothing references is the same as no asset.{note}"
            )));
        }
        Ok(None)
    }

    /// Last of the content gates, because it is the least specific.
    fn nothing_drawn_prompt(&self) -> Result<Option<String>, Error> {
        let not_drawn = self.cached(
            |c| &c.nothing_drawn,
            || Ok(self.nothing_drawn_reason()?.map(Rc::from)),
        )?;
        let Some(not_drawn) = not_drawn else {
            return Ok(None);
        };
        let Some(last) = self.ask("nothing-drawn", NOTHING_DRAWN_GATE_LIMIT) else {
            return Ok(None);
        };
        let spec = self.cached(
            |c| &c.spec_scope,
            || Ok(self.spec_scope_prompt().map(Rc::from)),
        )?;
        if let Some(spec) = spec {
            return Ok(Some(spec.to_string()));
        }
        let note = if last {
            " This is the last time this is asked. If no frame has differed by the time you \
             finish, say the game does not render rather than reporting it as delivered."
        } else {
            ""
        };
        Ok(Some(format!(
            "[STRADA NOTHING DRAWN] This game has never been observed to render: {not_drawn}. A \
             passing suite proves the simulation, not the picture. Run unity_playmode_verify with \
             captureFrames set, then read what came back: frames that are all identical, or one \
             flat colour, mean nothing is being drawn however many tests pass. Drive the game \
             into the play its design describes, whatever the design calls that, then capture and \
             check the frames differ from each other.{note}"
        )))
    }

    /// Assembled, tested and never run, then the review of hand-written framework code.
    fn run_prompt(&self, wiring: Option<&SceneWiringReport>) -> Option<String> {
        let attempted = self.state.borrow().attempted_playmode_verification;
        if !attempted
            && wiring.is_some_and(|w| w.wired)
            && let Some(last) = self.ask("never-run", NEVER_RUN_GATE_LIMIT)
        {
            let note = if last {
                " This is the last time this is asked: if the tool is not among the ones you have, \
                 this project's Strada.MCP submodule predates it, and you should report the game \
                 as assembled but unverified rather than as done."
            } else {
                ""
            };
            return Some(format!(
                "[STRADA GAME NEVER RUN] The scene is assembled and wired, but this run never \
                 started the game. A wired scene is not a running one: a bootstrapper can \
                 initialize into a module that throws on its first frame, and the scene file \
                 reads identically either way. Run unity_playmode_verify — it enters play mode \
                 with no Editor open and fails on a failing test, an exception logged during \
                 play, or a run in which nothing executed.{note}"
            ));
        }

        if !self.needs_conformance_review() {
            return None;
        }
        let last = self.ask("conformance-review", GATE_ASK_LIMIT)?;
        Some(format!(
            "[STRADA CONFORMANCE REQUIRED] Before declaring the task complete, inspect the \
             installed Strada.Core/Strada.Modules/Strada.MCP authoritative sources for the \
             touched APIs or patterns, confirm the implementation matches their real \
             contracts/conventions, then continue.{}",
            last_ask_note(last)
        ))
    }
}

pub(crate) fn is_inside_framework_path(file_path: &str, deps: Option<&StradaDepsStatus>) -> bool {
    let normalized = sb_js::to_lower_case(file_path).replace('\\', "/");
    run_facts::framework_paths(deps)
        .iter()
        .any(|p| normalized.contains(&sb_js::to_lower_case(p).replace('\\', "/")))
}

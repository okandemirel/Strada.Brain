//! `intelligence/framework/framework-prompt-generator.ts`: the framework knowledge section of the
//! system prompt, from the store.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::LazyLock;

use sb_js::jsre::RegExp;
use sb_js::number::{number_to_string, round, to_number};
use sb_js::{JsError, JsString, locale_compare, sort_by};

use super::framework_drift::{concat, join, or_text};
use super::framework_store::{FrameworkKnowledgeStore, StoreError};
use super::framework_types::{FrameworkApiSnapshot, FrameworkSourceBinding};

/// Cap on the section, in UTF-16 units. Read once; floor 2 000, unset 12 000.
pub static FRAMEWORK_PROMPT_MAX_CHARS: LazyLock<f64> = LazyLock::new(|| {
    let raw = sb_log::runtime_paths::env_var_os("FRAMEWORK_PROMPT_MAX_CHARS")
        .map_or(f64::NAN, |v| to_number(&v.to_string_lossy()))
        .floor();
    if raw.is_finite() && raw >= 2_000.0 {
        raw
    } else {
        12_000.0
    }
});

const DENSITIES: [f64; 4] = [1.0, 0.5, 0.25, 0.125];

/// The trim applied to the cached section.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trim {
    pub density: f64,
    pub untrimmed_chars: usize,
    pub chars: usize,
}

#[derive(Default)]
struct Cache {
    section: Option<Option<JsString>>,
    last_trim: Option<Trim>,
}

/// A list length under a density, never below 3.
fn limit(density: f64, n: f64) -> usize {
    f64::max(3.0, round(n * density)) as usize
}

fn lines_of<T>(items: &[T], shown: usize) -> &[T] {
    items.get(..shown).unwrap_or(items)
}

pub struct FrameworkPromptGenerator {
    store: Rc<FrameworkKnowledgeStore>,
    max_chars: f64,
    source_binding: Option<FrameworkSourceBinding>,
    cache: RefCell<Cache>,
}

impl FrameworkPromptGenerator {
    /// `source_binding` names this project and the trees it resolved.
    pub fn new(
        store: Rc<FrameworkKnowledgeStore>,
        max_chars: Option<f64>,
        source_binding: Option<FrameworkSourceBinding>,
    ) -> Self {
        Self {
            store,
            max_chars: max_chars.unwrap_or_else(|| *FRAMEWORK_PROMPT_MAX_CHARS),
            source_binding,
            cache: RefCell::default(),
        }
    }

    fn snapshot_for(&self, package_id: &str) -> Result<Option<FrameworkApiSnapshot>, StoreError> {
        match &self.source_binding {
            Some(binding) => self.store.get_project_snapshot(package_id, binding),
            None => self.store.get_latest_snapshot(package_id, None),
        }
    }

    /// The trim applied to the cached section, or `None` when it fit untrimmed.
    pub fn get_last_trim(&self) -> Option<Trim> {
        self.cache.borrow().last_trim
    }

    /// Forgets the section. Call after a sync.
    pub fn invalidate_cache(&self) {
        self.cache.borrow_mut().section = None;
    }

    /// The whole section, or `None` when there is no live data. Kept until invalidated.
    ///
    /// # Errors
    ///
    /// What reading the store throws.
    pub fn build_framework_knowledge_section(&self) -> Result<Option<JsString>, StoreError> {
        if let Some(section) = &self.cache.borrow().section {
            return Ok(section.clone());
        }
        let mut untrimmed: Option<usize> = None;
        let mut chosen: Option<JsString> = None;
        let mut used = 1.0;
        for density in DENSITIES {
            used = density;
            chosen = self.build_at(density)?;
            if untrimmed.is_none() {
                untrimmed = chosen.as_ref().map(JsString::len);
            }
            if chosen
                .as_ref()
                .is_none_or(|c| c.len() as f64 <= self.max_chars)
            {
                break;
            }
        }
        let mut cache = self.cache.borrow_mut();
        cache.last_trim = match (&chosen, untrimmed) {
            (Some(chosen), Some(untrimmed_chars)) if used < 1.0 => Some(Trim {
                density: used,
                untrimmed_chars,
                chars: chosen.len(),
            }),
            _ => None,
        };
        cache.section = Some(chosen.clone());
        Ok(chosen)
    }

    fn build_at(&self, density: f64) -> Result<Option<JsString>, StoreError> {
        let mut sections = Vec::new();
        if let Some(core) = self.snapshot_for("core")? {
            sections.push(core_section(&core, density)?);
        }
        if let Some(modules) = self.snapshot_for("modules")? {
            sections.push(modules_section(&modules, density)?);
        }
        let mcp = self.snapshot_for("mcp")?;
        if let Some(mcp) = &mcp {
            sections.push(mcp_section(mcp, density)?);
        }
        if let Some(mcp) = &mcp
            && let Some(directive) = generator_preference(mcp)?
        {
            sections.push(directive);
        }
        Ok((!sections.is_empty()).then(|| join(&sections, "\n\n")))
    }
}

/// A list of lines being made.
#[derive(Default)]
struct Lines(Vec<JsString>);

impl Lines {
    fn text(&mut self, line: impl AsRef<str>) {
        self.0.push(line.as_ref().into());
    }

    /// A line of texts, the second, fourth, … of them taken from a snapshot.
    fn parts(&mut self, parts: &[&JsString]) {
        self.0.push(concat(parts));
    }
}

fn js(text: &str) -> JsString {
    text.into()
}

fn header(lines: &mut Lines, title: &str, snapshot: &FrameworkApiSnapshot) -> Result<(), JsError> {
    lines.parts(&[
        &js(&format!("## {title} ({} — v", describe_source(snapshot))),
        &or_text(&snapshot.version, "unknown")?,
        &js(&format!(
            ", {} files)",
            number_to_string(snapshot.file_count)
        )),
    ]);
    lines.text("");
    Ok(())
}

fn namespaces(lines: &mut Lines, snapshot: &FrameworkApiSnapshot, density: f64) {
    if snapshot.namespaces.is_empty() {
        return;
    }
    lines.text("### Namespaces");
    let listed = lines_of(&snapshot.namespaces, limit(density, 60.0));
    for ns in listed {
        lines.parts(&[&js("- `"), ns, &js("`")]);
    }
    if snapshot.namespaces.len() > listed.len() {
        lines.text(format!(
            "- ... and {} more",
            snapshot.namespaces.len() - listed.len()
        ));
    }
    lines.text("");
}

fn core_section(snapshot: &FrameworkApiSnapshot, density: f64) -> Result<JsString, JsError> {
    let mut lines = Lines::default();
    header(&mut lines, "Strada.Core Framework Knowledge", snapshot)?;
    namespaces(&mut lines, snapshot, density);

    let abstracts: Vec<_> = snapshot.classes.iter().filter(|c| c.is_abstract).collect();
    if !abstracts.is_empty() {
        lines.text("### Base Classes (abstract)");
        let listed = lines_of(&abstracts, limit(density, 40.0));
        for class in listed {
            lines.parts(&[
                &js("- `"),
                &class.name,
                &js("` ("),
                &class.namespace,
                &js(")"),
            ]);
        }
        if abstracts.len() > listed.len() {
            lines.text(format!("- ... and {} more", abstracts.len() - listed.len()));
        }
        lines.text("");
    }

    // The concrete classes too, by namespace: names and namespaces only.
    let mut buckets: Vec<(&JsString, Vec<JsString>)> = Vec::new();
    for class in snapshot.classes.iter().filter(|c| !c.is_abstract) {
        match buckets.iter_mut().find(|(ns, _)| **ns == class.namespace) {
            Some((_, names)) => names.push(class.name.clone()),
            None => buckets.push((&class.namespace, vec![class.name.clone()])),
        }
    }
    if !buckets.is_empty() {
        lines.text("### Classes by namespace");
        sort_by(&mut buckets, |a, b| {
            match locale_compare(&a.0.to_string_lossy(), &b.0.to_string_lossy()) {
                Ordering::Less => -1.0,
                Ordering::Equal => 0.0,
                Ordering::Greater => 1.0,
            }
        });
        let listed = lines_of(&buckets, limit(density, 30.0));
        for (ns, names) in listed {
            let shown_names = lines_of(names, limit(density, 40.0));
            let rest = names.len() - shown_names.len();
            let more = if rest > 0 {
                format!(" (+{rest} more)")
            } else {
                String::new()
            };
            lines.parts(&[
                &js("- `"),
                ns,
                &js("`: "),
                &join(shown_names, ", "),
                &js(&more),
            ]);
        }
        if buckets.len() > listed.len() {
            lines.text(format!(
                "- ... and {} more namespaces",
                buckets.len() - listed.len()
            ));
        }
        lines.text("");
    }

    if !snapshot.interfaces.is_empty() {
        lines.text("### Interfaces");
        for i in lines_of(&snapshot.interfaces, limit(density, 30.0)) {
            let methods = if i.methods.is_empty() {
                JsString::new()
            } else {
                concat(&[&js(" — "), &join(&i.methods, ", ")])
            };
            lines.parts(&[
                &js("- `"),
                &i.name,
                &js("` ("),
                &i.namespace,
                &js(")"),
                &methods,
            ]);
        }
        if snapshot.interfaces.len() > 30 {
            lines.text(format!("- ... and {} more", snapshot.interfaces.len() - 30));
        }
        lines.text("");
    }

    if !snapshot.enums.is_empty() {
        lines.text("### Enums");
        for e in lines_of(&snapshot.enums, limit(density, 20.0)) {
            lines.parts(&[
                &js("- `"),
                &e.name,
                &js("` ("),
                &e.namespace,
                &js("): "),
                &join(lines_of(&e.values, limit(density, 8.0)), ", "),
                &js(if e.values.len() > 8 { ", ..." } else { "" }),
            ]);
        }
        lines.text("");
    }

    if !snapshot.structs.is_empty() {
        lines.text("### Structs");
        for s in lines_of(&snapshot.structs, limit(density, 20.0)) {
            lines.parts(&[&js("- `"), &s.name, &js("` ("), &s.namespace, &js(")")]);
        }
        lines.text("");
    }
    Ok(join(&lines.0, "\n"))
}

fn modules_section(snapshot: &FrameworkApiSnapshot, density: f64) -> Result<JsString, JsError> {
    let mut lines = Lines::default();
    header(&mut lines, "Strada.Modules Knowledge", snapshot)?;
    namespaces(&mut lines, snapshot, density);

    if !snapshot.classes.is_empty() {
        lines.text("### Classes");
        for class in lines_of(&snapshot.classes, limit(density, 30.0)) {
            let base = class
                .base_types
                .first()
                .map_or_else(JsString::new, |b| concat(&[&js(" : "), b]));
            lines.parts(&[
                &js("- `"),
                &class.name,
                &js("`"),
                &base,
                &js(" ("),
                &class.namespace,
                &js(")"),
            ]);
        }
        if snapshot.classes.len() > 30 {
            lines.text(format!("- ... and {} more", snapshot.classes.len() - 30));
        }
        lines.text("");
    }

    if !snapshot.interfaces.is_empty() {
        lines.text("### Interfaces");
        for i in lines_of(&snapshot.interfaces, limit(density, 20.0)) {
            lines.parts(&[&js("- `"), &i.name, &js("` ("), &i.namespace, &js(")")]);
        }
        lines.text("");
    }
    Ok(join(&lines.0, "\n"))
}

fn mcp_section(snapshot: &FrameworkApiSnapshot, density: f64) -> Result<JsString, JsError> {
    let mut lines = Lines::default();
    header(&mut lines, "Strada.MCP Knowledge", snapshot)?;

    if !snapshot.tools.is_empty() {
        // Names only: the schemas are in the request.
        lines.text("### MCP Tools");
        let names: Vec<JsString> = snapshot.tools.iter().map(|t| t.name.clone()).collect();
        lines.parts(&[
            &js(&format!("{} tools known to the framework: ", snapshot.tools.len())),
            &join(&names, ", "),
            &js(
                ". Only the tools in THIS request's tool list can be called. A name here that is not in \
                 your tool list is not callable in this turn — it needs a live Unity Editor bridge; the \
                 file-based tools (unity_place_prefab, unity_bind_sprite, unity_scene_build) do the same \
                 jobs without a bridge.",
            ),
        ]);
        lines.text("");
    }

    if !snapshot.resources.is_empty() {
        lines.text("### MCP Resources");
        for r in &snapshot.resources {
            lines.parts(&[
                &js("- **"),
                &r.name,
                &js("** (`"),
                &r.uri,
                &js("`): "),
                &r.description,
            ]);
        }
        lines.text("");
    }

    if !snapshot.prompts.is_empty() {
        lines.text("### MCP Prompts");
        for p in &snapshot.prompts {
            lines.parts(&[&js("- **"), &p.name, &js("**: "), &p.description]);
        }
        lines.text("");
    }

    if !snapshot.classes.is_empty() {
        lines.text("### Classes");
        for class in lines_of(&snapshot.classes, limit(density, 20.0)) {
            lines.parts(&[&js("- `"), &class.name, &js("`")]);
        }
        lines.text("");
    }
    Ok(join(&lines.0, "\n"))
}

/// How a section may describe its source: "live" means a local one.
fn describe_source(snapshot: &FrameworkApiSnapshot) -> &'static str {
    match snapshot.source_origin.as_str() {
        "local" => "live",
        "git-clone" => "from a git clone, not installed here",
        "unattributed" => "recorded by another project, not verified here",
        "cached" => "from a cached clone, not installed here",
        _ => "undefined",
    }
}

/// States that the generators are the way to create Strada code, where the framework is
/// installed, naming only the generators the snapshot holds.
fn generator_preference(snapshot: &FrameworkApiSnapshot) -> Result<Option<JsString>, JsError> {
    if snapshot.source_origin != "local" {
        return Ok(None);
    }
    let mut generator = RegExp::from_str("^strada_(create|scaffold)_", "")?;
    let mut generators = Vec::new();
    for tool in &snapshot.tools {
        if generator.try_exec(tool.name.units())?.is_some() {
            generators.push(&tool.name);
        }
    }
    if generators.is_empty() {
        return Ok(None);
    }
    let mut lines = Lines::default();
    lines.text("## Creating Strada Code");
    lines.text("");
    lines.text("This project has Strada installed. To create a new module, component, mediator or system, call the generator rather than writing the files by hand:");
    for name in generators {
        lines.parts(&[&js("- `"), name, &js("`")]);
    }
    lines.text("");
    lines.text("They produce the layout, base classes and registration the framework expects; hand-written files reproduce the folder shape but not the contracts.");
    lines.text("Use their exact parameter names as listed above — a mismatched argument is rejected, and inside a batch the rejection is easy to miss.");
    lines.text(
        "Write files by hand only for code that is genuinely outside the framework's patterns.",
    );
    Ok(Some(join(&lines.0, "\n")))
}

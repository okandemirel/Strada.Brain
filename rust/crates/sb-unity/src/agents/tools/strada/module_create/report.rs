//! The text `strada_create_module` answers with.

use sb_js::{JsString, path};

use super::super::input::{join, js, text};
use super::super::module_templates::TEMPLATE_DECLARATION_FILE;
use super::placement::{Placed, Placement};

pub(super) struct Report<'a> {
    pub(super) name: &'a str,
    pub(super) module_path: &'a JsString,
    pub(super) place: &'a Placement,
    pub(super) placed: &'a Placed,
    pub(super) existing_config: Option<&'a str>,
    pub(super) created_dirs: &'a [String],
    pub(super) notes: &'a [JsString],
    pub(super) core_templates: bool,
    pub(super) include_system: bool,
}

fn indented(lines: &[JsString]) -> impl Iterator<Item = JsString> + '_ {
    lines.iter().map(|f| text(&[&js("  "), f]))
}

pub(super) fn text_of(r: &Report<'_>) -> JsString {
    let name = r.name;
    let created = &r.place.created_files;
    let kept = &r.place.kept_files;
    let headline = if kept.is_empty() {
        js(format!("Module '{name}' created successfully!"))
    } else if created.is_empty() {
        text(&[
            &js(format!("Module '{name}' already exists at ")),
            r.module_path,
            &js(
                ": every file it would create is there and was kept as it was. Nothing was \
                 overwritten.",
            ),
        ])
    } else {
        text(&[
            &js(format!("Module '{name}' completed at ")),
            r.module_path,
            &js(format!(
                ": created what was missing and kept {} existing file(s) as they were. Nothing \
                 was overwritten.",
                kept.len()
            )),
        ])
    };

    let mut lines = vec![headline, js(""), js("Created files:")];
    if created.is_empty() {
        lines.push(js("  (none)"));
    } else {
        lines.extend(indented(created));
    }
    if !kept.is_empty() {
        lines.push(js(""));
        lines.push(js("Kept (already existed, left unchanged):"));
        lines.extend(indented(kept));
    }
    let placed = r.placed;
    if let Some(config) = r.existing_config
        && (placed.service_created || placed.controller_created)
    {
        let mut register = Vec::new();
        if placed.service_created {
            let patterns = if r.core_templates {
                format!(
                    ", and patterns.RegisterService(services.Get<I{name}Service>()) in Initialize"
                )
            } else {
                String::new()
            };
            register.push(format!(
                "builder.RegisterService<I{name}Service, {name}Service>() in Configure{patterns}"
            ));
        }
        if placed.controller_created {
            register.push(format!(
                "builder.RegisterController<{name}Controller>() in Configure, and \
                 patterns.RegisterController(services.Get<{name}Controller>()) in Initialize"
            ));
        }
        let end = if r.core_templates {
            " (patterns = services.Get<PatternManager>(): the PatternManager initializes, ticks \
             and disposes them)."
        } else {
            "."
        };
        lines.push(js(""));
        lines.push(text(&[
            &js("The kept "),
            &js(config),
            &js(format!(
                " was not changed: register what this call made there yourself — {}{end}",
                register.join("; ")
            )),
        ]));
    }
    if !placed.kept_service_halves.is_empty() {
        let halves: Vec<JsString> = placed
            .kept_service_halves
            .iter()
            .map(|f| text(&[r.module_path, &js("/"), &js(f)]))
            .collect();
        let patterns = if r.core_templates {
            format!(
                " and its Initialize hands it to the PatternManager: \
                 patterns.RegisterService(services.Get<I{name}Service>())."
            )
        } else {
            ".".to_owned()
        };
        lines.push(js(""));
        lines.push(text(&[
            &js("Service: "),
            &join(&halves, ", "),
            &js(format!(
                " already declare(s) part of the I{name}Service/{name}Service pair, so neither \
                 half was generated — a stub beside a hand-written half would not compile against \
                 it. The pair was not registered by this call: once {name}Service implements \
                 I{name}Service, make sure the module config's Configure calls \
                 builder.RegisterService<I{name}Service, {name}Service>(){patterns}"
            )),
        ]));
    }
    // The config registers only what this call made, so a kept controller was left out of it
    // in silence.
    if let Some(controller) = &placed.kept_controller {
        lines.push(js(""));
        lines.push(text(&[
            &js("Controller: "),
            r.module_path,
            &js("/"),
            &js(controller),
            &js(format!(
                " was already there and was kept, so no {name}Controller was generated and the \
                 module config does not register one. Once {name}Controller derives from \
                 Controller or TickableController, register it there: \
                 builder.RegisterController<{name}Controller>() in Configure, and \
                 patterns.RegisterController(services.Get<{name}Controller>()) in Initialize \
                 (patterns = services.Get<PatternManager>())."
            )),
        ]));
    }
    lines.push(js(""));
    lines.push(js("Folder structure:"));
    lines.push(text(&[&js("  "), r.module_path, &js("/")]));
    // Listed from what was actually created.
    lines.extend(r.created_dirs.iter().map(|rel| js(format!("  {rel}/"))));
    if !r.notes.is_empty() {
        lines.push(js(""));
        lines.push(js("Requested components:"));
        lines.extend(r.notes.iter().cloned());
    }
    lines.push(js(""));
    lines.push(js(if r.core_templates {
        format!("File contents: Strada.Core's module templates ({TEMPLATE_DECLARATION_FILE}).")
    } else {
        format!(
            "File contents: Brain's own templates — the installed Strada.Core declares no module \
             templates (no {}).",
            path::basename(TEMPLATE_DECLARATION_FILE)
        )
    }));
    lines.push(js(""));
    lines.push(js("Next steps:"));
    lines.push(js(format!(
        "  1. Create a {name}ModuleConfig ScriptableObject asset in Unity"
    )));
    lines.push(js("  2. Add it to GameBootstrapper's module list"));
    // Only folders that exist: without a system there is no Scripts/Components.
    lines.push(js(if r.include_system {
        format!("  3. Put ECS components in Scripts/Components/ and implement Scripts/Systems/{name}System.cs")
    } else {
        "  3. Add ECS components and systems (strada_create_component, strada_create_system) \
         when the module has per-entity logic"
            .to_owned()
    }));
    join(&lines, "\n")
}

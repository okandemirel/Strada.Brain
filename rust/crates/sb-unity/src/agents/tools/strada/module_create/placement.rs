//! Writing a module's files where nothing already declares what they hold.

use sb_contracts::AppError;
use sb_js::{JsString, path};
use sb_rt::start;

use super::super::generated_file::{Outcome, create_generated_file};
use super::super::input::{js, text};
use super::super::module_folders::{DeclaredLayout, folder_for_component};
use super::super::module_templates::{ModuleSourceTemplates, TemplateFile};
use super::sources::{ModuleSources, declaration_of, declared_type, folder_of};

/// What the call has written and what it has left alone.
pub(super) struct Placement {
    project: String,
    full_base: String,
    module_path: JsString,
    pub(super) created_files: Vec<JsString>,
    pub(super) kept_files: Vec<JsString>,
    pub(super) written_files: Vec<String>,
}

impl Placement {
    pub(super) fn new(project: String, full_base: String, module_path: JsString) -> Self {
        Placement {
            project,
            full_base,
            module_path,
            created_files: Vec::new(),
            kept_files: Vec::new(),
            written_files: Vec::new(),
        }
    }

    fn shown(&self, rel: &JsString) -> JsString {
        text(&[&self.module_path, &js("/"), rel])
    }

    pub(super) fn keep(&mut self, rel: &str) {
        let shown = self.shown(&js(rel));
        if !self.kept_files.contains(&shown) {
            self.kept_files.push(shown);
        }
    }

    /// Whether the file was created; a taken path is kept.
    pub(super) async fn place(&mut self, rel: JsString, content: String) -> Result<bool, AppError> {
        let spelled = rel.to_string_lossy();
        let mut parts = vec![self.full_base.as_str()];
        parts.extend(spelled.split('/'));
        let target = path::join(&parts);
        let outcome = start(create_generated_file(
            self.project.clone(),
            target.clone(),
            content,
        ))
        .await
        .map_err(|e| AppError::new(e.to_string()))?;
        let shown = self.shown(&rel);
        if outcome == Outcome::Created {
            self.created_files.push(shown);
            self.written_files.push(target);
        } else if !self.kept_files.contains(&shown) {
            self.kept_files.push(shown);
        }
        Ok(outcome == Outcome::Created)
    }

    /// Writes an assembly definition unless the folder already belongs to one, or the module
    /// already declares the name; returns the assembly the folder ends up in.
    pub(super) async fn place_assembly(
        &mut self,
        existing: &ModuleSources,
        folder: &str,
        file_name: &str,
        assembly_name: &str,
        content: String,
    ) -> Result<String, AppError> {
        let segments: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
        let owners: Vec<String> = if segments.is_empty() {
            vec![String::new()]
        } else {
            (1..=segments.len())
                .filter_map(|n| segments.get(..n).map(|head| head.join("/")))
                .collect()
        };
        let owning = existing
            .assemblies
            .iter()
            .find(|a| owners.iter().any(|o| o == folder_of(&a.rel)))
            .or_else(|| {
                existing
                    .assemblies
                    .iter()
                    .find(|a| a.name.as_deref() == Some(assembly_name))
            });
        if let Some(owning) = owning {
            self.keep(&owning.rel);
            return Ok(owning
                .name
                .clone()
                .unwrap_or_else(|| assembly_name.to_owned()));
        }
        let rel = if folder.is_empty() {
            file_name.to_owned()
        } else {
            format!("{folder}/{file_name}")
        };
        self.place(js(rel), content).await?;
        Ok(assembly_name.to_owned())
    }
}

// Template files that refer to each other: with either half there, neither is generated.
const TEMPLATE_UNITS: [[&str; 2]; 2] = [
    ["ServiceInterface", "Service"],
    ["ConfigData", "ValueObject"],
];

pub(super) struct CoreTemplatePlacement<'a> {
    pub(super) name: &'a str,
    pub(super) namespace: &'a str,
    /// `ModuleTemplateOptions` by field name, `ModuleConfig` aside.
    pub(super) selection: &'a [(&'static str, bool)],
    /// A `ModuleConfig` is already in the module: it is kept, and none is written.
    pub(super) config_kept: bool,
    pub(super) existing: &'a ModuleSources,
    pub(super) layout: &'a DeclaredLayout,
}

#[derive(Default)]
pub(super) struct Placed {
    pub(super) service_created: bool,
    pub(super) controller_created: bool,
    pub(super) kept_service_halves: Vec<String>,
    pub(super) kept_controller: Option<String>,
}

fn render(
    templates: &ModuleSourceTemplates,
    p: &CoreTemplatePlacement<'_>,
    selection: &[(String, bool)],
) -> Result<Vec<TemplateFile>, AppError> {
    let selection: Vec<(&str, bool)> = selection
        .iter()
        .map(|(key, on)| (key.as_str(), *on))
        .collect();
    templates
        .render(p.name, p.namespace, &selection)
        .map_err(|message| AppError::new(message.to_string_lossy()))
}

fn select(selection: &mut Vec<(String, bool)>, key: &str, on: bool) {
    match selection.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = on,
        None => selection.push((key.to_owned(), on)),
    }
}

/// `file.fileName.replace(/\.cs$/i, "")`.
fn without_extension(file_name: &str) -> &str {
    let stem = <[u8]>::len(file_name.as_bytes()).checked_sub(3);
    stem.filter(|&at| {
        file_name
            .as_bytes()
            .get(at..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(b".cs"))
    })
    .and_then(|at| file_name.get(..at))
    .unwrap_or(file_name)
}

/// Writes the files Core's templates give a selection, keeping every type the module already
/// declares, and then the `ModuleConfig`, rendered for what this call made.
pub(super) async fn place_core_templates(
    templates: &ModuleSourceTemplates,
    p: CoreTemplatePlacement<'_>,
    place: &mut Placement,
    notes: &mut Vec<JsString>,
) -> Result<Placed, AppError> {
    let mut selection: Vec<(String, bool)> = p
        .selection
        .iter()
        .map(|(key, on)| ((*key).to_owned(), *on))
        .collect();
    let mut placed = Placed::default();
    for file in render(templates, &p, &selection)? {
        if file.component == "ModuleConfig" {
            continue;
        }
        let source = file.source.to_string_lossy();
        let file_name = file.file_name.to_string_lossy();
        let type_name =
            declared_type(&source)?.unwrap_or_else(|| without_extension(&file_name).to_owned());
        let Some(declared) = declaration_of(p.existing, &type_name)? else {
            continue;
        };
        place.keep(declared);
        if file.component == "Controller" {
            placed.kept_controller = Some(declared.to_owned());
        }
        if (file.component == "ServiceInterface" || file.component == "Service")
            && !placed.kept_service_halves.iter().any(|h| h == declared)
        {
            placed.kept_service_halves.push(declared.to_owned());
        }
        match TEMPLATE_UNITS
            .iter()
            .find(|unit| unit.contains(&file.component.as_str()))
        {
            Some(unit) => {
                for component in unit {
                    select(&mut selection, component, false);
                }
            }
            None => select(&mut selection, &file.component, false),
        }
    }

    let mut created: Vec<String> = Vec::new();
    for file in render(templates, &p, &selection)? {
        if file.component == "ModuleConfig" {
            continue;
        }
        let Some(folder) =
            folder_for_component(&p.layout.folders, &p.layout.folder_owners, &file.component)
        else {
            notes.push(text(&[
                &js("  "),
                &file.file_name,
                &js(format!(
                    ": not generated — the installed layout declares no folder for {}",
                    file.component
                )),
            ]));
            continue;
        };
        let rel = text(&[&js(folder), &js("/"), &file.file_name]);
        if place.place(rel, file.source.to_string_lossy()).await? {
            created.push(file.component);
        }
    }

    let has = |component: &str| created.iter().any(|c| c == component);
    placed.service_created = has("Service") && has("ServiceInterface");
    placed.controller_created = has("Controller");
    if !p.config_kept {
        let selection = [
            ("ModuleConfig".to_owned(), true),
            ("ServiceInterface".to_owned(), placed.service_created),
            ("Service".to_owned(), placed.service_created),
            ("Controller".to_owned(), placed.controller_created),
        ];
        let config = render(templates, &p, &selection)?
            .into_iter()
            .find(|f| f.component == "ModuleConfig");
        if let Some(config) = config {
            let layout = p.layout;
            let folder =
                folder_for_component(&layout.folders, &layout.folder_owners, "ModuleConfig")
                    .or_else(|| {
                        let code_root = layout.folders.iter().find(|f| f.mandatory);
                        code_root.map(|f| f.path.as_str())
                    })
                    .unwrap_or("Scripts");
            let rel = text(&[&js(folder), &js("/"), &config.file_name]);
            place.place(rel, config.source.to_string_lossy()).await?;
        }
    }
    Ok(placed)
}

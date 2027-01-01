//! `ModuleCreateTool`.

use std::future::ready;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, path};
use sb_rt::start;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_workspace::agents::multi::lease_code_index::{
    FILE_TOOL_INDEX_WAIT_MS, index_run_file_changes,
};

use super::super::input::{
    failed, is_identifier, join, js, name_value, schema, string_of, string_or_empty, succeeded,
    text, thrown, truthy,
};
use super::super::module_folders::{
    folder_for_component, folders_for_module, optional_folder_paths,
};
use super::super::module_templates::TEMPLATE_DECLARATION_FILE;
use super::super::namespaces::assembly_reference;
use super::builtin_templates;
use super::framework::{self, Framework};
use super::placement::{CoreTemplatePlacement, Placed, Placement, place_core_templates};
use super::report::{Report, text_of};
use super::sources::{declaration_of, ends_with_ignoring_case, read_module_sources};

/// `strada_create_module`.
#[derive(Clone, Copy, Default)]
pub struct ModuleCreateTool;

/// What the input asked for, coerced as the original coerces it.
struct Request {
    name: String,
    module_path: JsString,
    namespace: String,
    include_system: bool,
    include_service: bool,
    input: Object,
}

impl Request {
    fn flag(&self, key: &str) -> bool {
        matches!(self.input.get(key), Some(Value::Bool(true)))
    }
}

/// `/.Module$/.test(raw) ? raw.replace(/Module$/, "") : raw`.
fn without_module_suffix(raw: &JsString) -> JsString {
    let suffix = js("Module");
    let units = raw.units();
    let stem = units.len().saturating_sub(suffix.len());
    let before = stem.checked_sub(1).and_then(|at| units.get(at));
    let line_end = |u: &u16| matches!(u, 0x0a | 0x0d | 0x2028 | 0x2029);
    if units.ends_with(suffix.units()) && before.is_some_and(|u| !line_end(u)) {
        JsString::from_units(units.get(..stem).unwrap_or_default().to_vec())
    } else {
        raw.clone()
    }
}

/// `String(input[key] || fallback)`.
fn chosen(input: &Object, key: &str, fallback: JsString) -> Result<JsString, AppError> {
    input
        .get(key)
        .filter(|v| truthy(v))
        .map_or(Ok(fallback), string_of)
}

const REFUSED_NAME: &str = "Error: module name must be a valid C# identifier starting with \
                            uppercase (e.g., 'Inventory', 'Combat')";

/// The request, or the refusal of its name or namespace.
fn request(input: Object) -> Result<Result<Request, ToolExecutionResult>, AppError> {
    let raw_name = string_or_empty(&input, "name")?;
    let name = without_module_suffix(&raw_name);
    let module_path = chosen(
        &input,
        "path",
        text(&[&js("Assets/Modules/"), &name, &js("Module")]),
    )?;
    let namespace = chosen(&input, "namespace", text(&[&js("Game.Modules."), &name]))?;
    let include_system = matches!(input.get("include_system"), Some(Value::Bool(true)));
    let include_service = !matches!(input.get("include_service"), Some(Value::Bool(false)));

    // An identifier is ASCII, so only a lowercase letter differs from its own upper case.
    let lower = name
        .units()
        .first()
        .is_some_and(|u| (u16::from(b'a')..=u16::from(b'z')).contains(u));
    if !is_identifier(&name_value(&name), false)? || lower {
        return Ok(Err(failed(REFUSED_NAME)));
    }
    // Validate the namespace to prevent code injection.
    if !is_identifier(&name_value(&namespace), true)? {
        return Ok(Err(failed("Error: invalid namespace")));
    }
    Ok(Ok(Request {
        name: name.to_string_lossy(),
        module_path,
        namespace: namespace.to_string_lossy(),
        include_system,
        include_service,
        input,
    }))
}

/// A `.asmdef` as `JSON.stringify(…, null, 2)` writes it.
fn asmdef(entries: Vec<(&str, Value)>) -> Result<String, AppError> {
    let object: Object = entries.into_iter().collect();
    json::stringify_pretty(&Value::Object(object), "  ").map_err(thrown)
}

fn strings(values: &[&str]) -> Value {
    Value::Array(values.iter().map(|v| Value::from(*v)).collect())
}

#[async_trait(?Send)]
impl IToolBase for ModuleCreateTool {
    fn name(&self) -> String {
        "strada_create_module".to_owned()
    }

    fn description(&self) -> String {
        include_str!("../texts/module.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("../texts/module.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed(
                "Error: module creation is disabled in read-only mode",
            ));
        }
        let request = match request(input)? {
            Ok(request) => request,
            Err(refusal) => return Ok(refusal),
        };

        // This tool lays down its own folder chain, so the module's parents may be missing;
        // containment is proven on the deepest existing ancestor.
        let project = context.project_path.clone();
        let asked = request.module_path.to_string_lossy();
        let path_check = {
            let project = project.clone();
            start(async move {
                let options = ValidatePathOptions {
                    write: true,
                    allow_missing_parents: true,
                };
                validate_path(&project, &asked, options).await
            })
            .await
            .map_err(thrown)?
        };
        if !path_check.valid {
            let error = path_check.error.unwrap_or_default();
            return Ok(failed(js(format!("Error: {error}"))));
        }

        let Ok(made) = create(&request, &project, path_check.full_path).await else {
            return Ok(failed("Error: could not create module"));
        };
        // The end of the original's `try`; a refusal wrote nothing and reports to nobody.
        if let Some(written) = made.written {
            start(index_run_file_changes(
                project,
                written,
                FILE_TOOL_INDEX_WAIT_MS,
            ))
            .await;
        }
        Ok(made.result)
    }
}

impl ITool for ModuleCreateTool {}

/// What the call answers, and the files to report to the code index once it has got that far.
struct Made {
    result: ToolExecutionResult,
    written: Option<Vec<String>>,
}

fn refused(message: impl Into<JsString>) -> Made {
    Made {
        result: failed(message),
        written: None,
    }
}

/// The body of the original's `try`, up to the report to the code index.
async fn create(request: &Request, project: &str, full_base: String) -> Result<Made, AppError> {
    let Framework { layout, templates } = match framework::read(project)? {
        Ok(framework) => framework,
        Err(refusal) => return Ok(refused(refusal)),
    };
    let name = request.name.as_str();
    let namespace = request.namespace.as_str();
    let include_system = request.include_system;
    let include_service = request.include_service;
    let include_controller = request.flag("include_controller");
    let include_events = request.flag("include_events");
    let include_signals = request.flag("include_signals");
    let include_model = request.flag("include_model");
    let include_view = request.flag("include_view");
    let include_data = request.flag("include_data");
    let include_commands = request.flag("include_commands");
    let include_editor = request.flag("include_editor");
    // Tests default on, unlike everything else here.
    let include_tests = !matches!(request.input.get("include_tests"), Some(Value::Bool(false)));

    // ComponentType names, as the framework spells them.
    let mut components: Vec<&str> = Vec::new();
    for (on, names) in [
        (include_service, &["Service", "ServiceInterface"][..]),
        (include_system, &["EcsSystem", "EcsComponent"]),
        (include_controller, &["Controller"]),
        (include_commands, &["Commands"]),
        (include_events, &["Events"]),
        (include_signals, &["Signals"]),
        (include_model, &["Model"]),
        (include_view, &["View"]),
        (include_data, &["ConfigData", "ValueObject"]),
        (include_editor, &["EditorScripts"]),
        (include_tests, &["RuntimeTests", "EditorTests"]),
    ] {
        if on {
            components.extend(names);
        }
    }

    // Core's RuntimeTests/EditorTests stay off: they are placeholders that pass.
    let core_selection: [(&str, bool); 10] = [
        ("ServiceInterface", include_service),
        ("Service", include_service),
        ("Controller", include_controller),
        ("Model", include_model),
        ("View", include_view),
        ("EcsSystem", include_system),
        ("ConfigData", include_data),
        ("ValueObject", include_data),
        ("Events", include_events),
        ("Signals", include_signals),
    ];
    // Asked here, before anything is written.
    if let Some(templates) = &templates {
        let undeclared: Vec<&str> = std::iter::once("ModuleConfig")
            .chain(core_selection.iter().filter(|(_, on)| *on).map(|(o, _)| *o))
            .filter(|o| !templates.options.iter().any(|d| d == o))
            .collect();
        if !undeclared.is_empty() {
            return Ok(refused(js(format!(
                "Error: the installed Strada.Core's module templates \
                 ({TEMPLATE_DECLARATION_FILE}) declare no {} option, so they cannot generate what \
                 was asked for. ModuleTemplateOptions declares: {}. No module was created — leave \
                 out the matching include_* flag, or write that part by hand from the installed \
                 Core.",
                undeclared.join(", "),
                templates.options.join(", ")
            ))));
        }
    }

    let declared_optional = optional_folder_paths(&layout.folders);
    // Omitted means all of them.
    let asset_folders: Vec<JsString> = match request.input.get("asset_folders") {
        Some(Value::Array(items)) => items.iter().map(string_of).collect::<Result<_, _>>()?,
        _ => declared_optional.iter().map(js).collect(),
    };
    let unknown: Vec<JsString> = asset_folders
        .iter()
        .filter(|f| {
            let units = f.units();
            let kept = units.iter().rposition(|&u| u != u16::from(b'/'));
            let f = units.get(..kept.map_or(0, |at| at + 1)).unwrap_or_default();
            !declared_optional.iter().any(|d| {
                let d: Vec<u16> = d.encode_utf16().collect();
                d == f
                    || d.strip_prefix(f)
                        .is_some_and(|rest| rest.first() == Some(&u16::from(b'/')))
            })
        })
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Ok(refused(text(&[
            &js("Error: not declared as module folders: "),
            &join(&unknown, ", "),
            &js(format!(
                ". Strada.Core declares these: {}.",
                declared_optional.join(", ")
            )),
        ])));
    }
    let asset_folders: Vec<String> = asset_folders
        .iter()
        .map(JsString::to_string_lossy)
        .collect();

    let created_dirs = folders_for_module(
        &layout.folders,
        &components,
        &asset_folders,
        &layout.folder_owners,
    );

    // A component the layout files with another, or no longer has, is said so here.
    let layout_file = path::basename(&layout.file);
    let mut notes: Vec<JsString> = Vec::new();
    for component in &components {
        match folder_for_component(&layout.folders, &layout.folder_owners, component) {
            None => notes.push(js(format!(
                "  {component}: the installed Strada.Core declares no folder for it \
                 ({layout_file}), so none was created"
            ))),
            Some(folder) if layout.folder_owners.iter().any(|(c, _)| c == component) => {
                notes.push(js(format!(
                    "  {component} → {folder}/ ({layout_file} files it there)"
                )));
            }
            Some(_) => {}
        }
    }

    let mut dirs = vec![full_base.clone()];
    dirs.extend(created_dirs.iter().map(|rel| {
        let mut parts = vec![full_base.as_str()];
        parts.extend(rel.split('/'));
        path::join(&parts)
    }));
    // `Promise.all`: every folder is asked for, whichever fails.
    let made: Vec<_> = dirs
        .iter()
        .map(|dir| std::fs::create_dir_all(sb_log::node_fs::named(dir)))
        .collect();
    ready(made.into_iter().collect::<Result<(), _>>())
        .await
        .map_err(|e| AppError::new(e.to_string()))?;

    // Nothing already in the module is replaced, and "already there" is judged by what the
    // module declares, not by the template's own path.
    let existing = start(read_module_sources(full_base.clone())).await?;
    let mut place = Placement::new(project.to_owned(), full_base, request.module_path.clone());

    // 1. Assembly definition.
    let assembly_name = js(format!("Game.Modules.{name}"));
    let content = asmdef(vec![
        ("name", Value::String(assembly_name.clone())),
        ("rootNamespace", Value::from(namespace)),
        (
            "references",
            Value::Array(
                ["core", "burst", "collections", "mathematics", "entities"]
                    .iter()
                    .map(|key| Ok(Value::from(assembly_reference(key)?.as_str())))
                    .collect::<Result<_, AppError>>()?,
            ),
        ),
        ("includePlatforms", strings(&[])),
        ("excludePlatforms", strings(&[])),
        ("allowUnsafeCode", Value::Bool(false)),
        ("overrideReferences", Value::Bool(false)),
    ])?;
    let module_assembly = place
        .place_assembly(
            &existing,
            "",
            &js(format!("{name}.asmdef")),
            &assembly_name,
            content,
        )
        .await?;

    // 1b. Test assemblies, one per test mode, referencing the assembly the module root has.
    if include_tests {
        for (dir, suffix, editor_only) in [
            ("Runtime", "Tests", false),
            ("Editor", "Editor.Tests", true),
        ] {
            let test_assembly = text(&[&module_assembly, &js("."), &js(suffix)]);
            let content = asmdef(vec![
                ("name", Value::String(test_assembly.clone())),
                (
                    "rootNamespace",
                    Value::from(format!("{namespace}.Tests").as_str()),
                ),
                (
                    "references",
                    Value::Array(vec![
                        Value::String(module_assembly.clone()),
                        Value::from(assembly_reference("core")?.as_str()),
                        Value::from("UnityEngine.TestRunner"),
                        Value::from("UnityEditor.TestRunner"),
                    ]),
                ),
                (
                    "includePlatforms",
                    strings(if editor_only { &["Editor"] } else { &[] }),
                ),
                ("excludePlatforms", strings(&[])),
                ("allowUnsafeCode", Value::Bool(false)),
                ("overrideReferences", Value::Bool(true)),
                ("precompiledReferences", strings(&["nunit.framework.dll"])),
                ("autoReferenced", Value::Bool(false)),
                ("defineConstraints", strings(&["UNITY_INCLUDE_TESTS"])),
            ])?;
            place
                .place_assembly(
                    &existing,
                    &format!("Tests/{dir}"),
                    &text(&[&test_assembly, &js(".asmdef")]),
                    &test_assembly,
                    content,
                )
                .await?;
        }
    }

    let mut placed = Placed::default();
    let existing_config = existing
        .files
        .iter()
        .find(|f| ends_with_ignoring_case(f, "ModuleConfig.cs"));
    let existing_config = existing_config.map(String::as_str);
    if let Some(templates) = &templates {
        let placement = CoreTemplatePlacement {
            name,
            namespace,
            selection: &core_selection,
            config_kept: existing_config.is_some(),
            existing: &existing,
            layout: &layout,
        };
        placed = place_core_templates(templates, placement, &mut place, &mut notes).await?;
        if let Some(config) = existing_config {
            place.keep(config);
        }
    } else {
        // 2. Optional system.
        if include_system {
            match declaration_of(&existing, &format!("{name}System"))? {
                Some(declared) => place.keep(declared),
                None => {
                    let rel = js(format!("Scripts/Systems/{name}System.cs"));
                    place
                        .place(rel, builtin_templates::system(name, namespace)?)
                        .await?;
                }
            }
        }

        // 3. Optional service: the interface and its implementation are one unit.
        if include_service {
            for type_name in [format!("I{name}Service"), format!("{name}Service")] {
                if let Some(declared) = declaration_of(&existing, &type_name)?
                    && !placed.kept_service_halves.iter().any(|h| h == declared)
                {
                    placed.kept_service_halves.push(declared.to_owned());
                }
            }
            for half in &placed.kept_service_halves {
                place.keep(half);
            }
            if placed.kept_service_halves.is_empty() {
                let interface_created = place
                    .place(
                        js(format!("Scripts/Services/I{name}Service.cs")),
                        builtin_templates::service_interface(name, namespace),
                    )
                    .await?;
                let impl_created = place
                    .place(
                        js(format!("Scripts/Services/{name}Service.cs")),
                        builtin_templates::service_impl(name, namespace)?,
                    )
                    .await?;
                placed.service_created = interface_created && impl_created;
            }
        }

        // 4. ModuleConfig: one per module, wherever in it the author put it.
        match existing_config {
            Some(config) => place.keep(config),
            None => {
                let rel = js(format!("Scripts/{name}ModuleConfig.cs"));
                let content =
                    builtin_templates::module_config(name, namespace, placed.service_created)?;
                place.place(rel, content).await?;
            }
        }
    }

    let result = text_of(&Report {
        name,
        module_path: &request.module_path,
        place: &place,
        placed: &placed,
        existing_config,
        created_dirs: &created_dirs,
        notes: &notes,
        core_templates: templates.is_some(),
        include_system,
    });

    let listed =
        |files: &[JsString]| Value::Array(files.iter().cloned().map(Value::String).collect());
    let mut extra = Object::new();
    extra.insert("createdFiles", listed(&place.created_files));
    extra.insert("keptFiles", listed(&place.kept_files));
    extra.insert(
        "templates",
        Value::from(if templates.is_some() {
            "core"
        } else {
            "builtin"
        }),
    );
    Ok(Made {
        result: ToolExecutionResult {
            metadata: Some(ToolResultMetadata {
                extra,
                ..ToolResultMetadata::default()
            }),
            ..succeeded(result)
        },
        written: Some(place.written_files),
    })
}

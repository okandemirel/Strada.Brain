//! `system-create.ts`.

use async_trait::async_trait;
use sb_codeintel::intelligence::framework::framework_schema_provider::get_framework_schema_provider;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_rt::start;
use sb_security::security::path_guard::{ValidatePathOptions, validate_path};
use sb_workspace::agents::multi::lease_code_index::{
    FILE_TOOL_INDEX_WAIT_MS, index_run_file_changes,
};

use super::component_create::with_suffix;
use super::generated_file::{Outcome, already_exists, create_generated_file, not_cs_file};
use super::input::{
    array, failed, given, is_identifier, iterate, join, js, length, name_value, schema, string_of,
    string_or_empty, succeeded, text, thrown, truthy, type_error,
};
use super::namespaces::{namespace_of, system_base_classes};

/// `strada_create_system`.
#[derive(Clone, Copy, Default)]
pub struct SystemCreateTool;

/// The options of `generateSystemCode`; the lists are what the input held.
struct Options {
    name: JsString,
    namespace: JsString,
    base_class: JsString,
    query_components: Value,
    inject_services: Value,
    burst_component_count: Option<f64>,
    system_order: f64,
    update_phase: JsString,
    run_before: Value,
    run_after: Value,
    requires_system: Value,
}

fn list(input: &Object, key: &str) -> Value {
    given(input, key)
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()))
}

/// `values.join(", ")` of values already checked.
fn joined(values: &Value, name: &str) -> Result<JsString, AppError> {
    let parts = array(values, name, "join")?
        .iter()
        .map(string_of)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(join(&parts, ", "))
}

fn lower_first(word: &JsString) -> JsString {
    let head = word.slice(0, Some(1)).to_string_lossy();
    text(&[&js(sb_js::to_lower_case(&head)), &word.slice(1, None)])
}

/// `ref X x` for each component, the variable of the original being `name`.
fn references(components: &Value, name: &str) -> Result<Vec<JsString>, AppError> {
    array(components, "queryComponents", "map")?
        .iter()
        .map(|c| match c {
            Value::String(s) => Ok(text(&[&js("ref "), s, &js(" "), &lower_first(s)])),
            _ => Err(type_error(format!("{name}.charAt is not a function"))),
        })
        .collect()
}

#[async_trait(?Send)]
impl IToolBase for SystemCreateTool {
    fn name(&self) -> String {
        "strada_create_system".to_owned()
    }

    fn description(&self) -> String {
        include_str!("texts/system.description.txt").to_owned()
    }

    fn input_schema(&self) -> Object {
        schema(include_str!("texts/system.schema.json"))
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        if context.read_only {
            return Ok(failed(
                "Error: system creation is disabled in read-only mode",
            ));
        }

        let raw_name = string_or_empty(&input, "name")?;
        let name = with_suffix(&raw_name, "System");
        let rel_path = string_or_empty(&input, "path")?;
        let namespace = string_or_empty(&input, "namespace")?;
        // An optional field the model fills with its zero value ("" or 0) means it was not
        // chosen.
        let base_class = match input.get("base_class").filter(|v| truthy(v)) {
            Some(v) => string_of(v)?,
            None => js("SystemBase"),
        };
        let query_components = list(&input, "query_components");
        let inject_services = list(&input, "inject_services");
        let burst_component_count = match input.get("burst_component_count") {
            Some(Value::Number(n)) if *n != 0.0 => Some(*n),
            _ => None,
        };
        let system_order = match input.get("system_order") {
            Some(Value::Number(n)) => *n,
            _ => 0.0,
        };
        let update_phase = string_or_empty(&input, "update_phase")?;
        let run_before = list(&input, "run_before");
        let run_after = list(&input, "run_after");
        let requires_system = list(&input, "requires_system");

        if rel_path.is_empty() || namespace.is_empty() {
            return Ok(failed("Error: name, path, and namespace are required"));
        }
        if let Some(not_cs) = not_cs_file("system", &rel_path, &name) {
            return Ok(failed(not_cs));
        }

        // Validate identifiers.
        if !is_identifier(&name_value(&name), false)? {
            return Ok(failed("Error: invalid system name"));
        }
        if !is_identifier(&name_value(&namespace), true)? {
            return Ok(failed("Error: invalid namespace"));
        }

        let valid_bases: Vec<JsString> = match get_framework_schema_provider() {
            Some(provider) => provider
                .get_system_base_classes()
                .map_err(|e| AppError::new(e.to_string()))?,
            None => system_base_classes()?.iter().map(js).collect(),
        };
        if !valid_bases.contains(&base_class) {
            return Ok(failed(text(&[
                &js("Error: base_class must be one of: "),
                &join(&valid_bases, ", "),
            ])));
        }

        if let Some(count) = burst_component_count {
            if count.fract() != 0.0 || !(1.0..=4.0).contains(&count) {
                return Ok(failed(
                    "Error: burst_component_count must be an integer between 1 and 4",
                ));
            }
            if !length(&query_components).is(count) {
                let count = number_to_string(count);
                return Ok(failed(js(format!(
                    "Error: query_components must have exactly {count} component(s) to match \
                     burst_component_count"
                ))));
            }
        }
        if base_class == js("JobSystemBase") && length(&query_components).exceeds(4.0)? {
            return Ok(failed(
                "Error: JobSystemBase scaffolding supports up to 4 query_components",
            ));
        }

        for (values, variable, what) in [
            (&query_components, "queryComponents", "component name"),
            (&inject_services, "injectServices", "service name"),
            (&run_before, "runBefore", "system name in run_before"),
            (&run_after, "runAfter", "system name in run_after"),
            (
                &requires_system,
                "requiresSystem",
                "system name in requires_system",
            ),
        ] {
            for value in iterate(values, variable)? {
                if !is_identifier(&value, false)? {
                    return Ok(failed(text(&[
                        &js(format!("Error: invalid {what} '")),
                        &string_of(&value)?,
                        &js("'"),
                    ])));
                }
            }
        }

        // With nothing to query, the only body there was to write was an empty update ticked
        // every frame. What makes it a system is asked for instead.
        if length(&query_components).is(0.0) {
            return Ok(failed(text(&[
                &js(
                    "Error: query_components is required. A system processes the entities that \
                     carry its components; without them the only body to write is an empty \
                     update ticked every frame. Name the components ",
                ),
                &name,
                &js(
                    " reads or writes (e.g. ['Health', 'Position']), making missing ones with \
                     strada_create_component first. Per-frame work that touches no entity \
                     belongs in a TickableController or a service, not a system.",
                ),
            ])));
        }

        // Missing parents are accepted: the write lays down its own folder chain.
        let project = context.project_path.clone();
        let asked = rel_path.to_string_lossy();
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

        let options = Options {
            name,
            namespace,
            base_class,
            query_components,
            inject_services,
            burst_component_count,
            system_order,
            update_phase,
            run_before,
            run_after,
            requires_system,
        };
        let code = generate_system_code(&options)?;

        let full_path = path_check.full_path;
        let written = start(create_generated_file(
            project.clone(),
            full_path.clone(),
            code.to_string_lossy(),
        ))
        .await;
        match written {
            Ok(Outcome::Kept) => Ok(failed(already_exists("system", &rel_path))),
            Err(_) => Ok(failed("Error: could not create system")),
            Ok(Outcome::Created) => {
                start(index_run_file_changes(
                    project,
                    vec![full_path],
                    FILE_TOOL_INDEX_WAIT_MS,
                ))
                .await;
                // Inside the original's `try`: what throws here is the generic refusal.
                Ok(report(&options, &rel_path)
                    .unwrap_or_else(|_| failed("Error: could not create system")))
            }
        }
    }
}

impl ITool for SystemCreateTool {}

fn report(o: &Options, rel_path: &JsString) -> Result<ToolExecutionResult, AppError> {
    let effective_base = match o.burst_component_count {
        Some(_) => text(&[
            &js("BurstSystem<"),
            &o.name,
            &js("Job, "),
            &joined(&o.query_components, "queryComponents")?,
            &js(">"),
        ]),
        None => o.base_class.clone(),
    };
    let mut lines = vec![
        text(&[&js("System '"), &o.name, &js("' created at: "), rel_path]),
        text(&[&js("  Base: "), &effective_base]),
    ];
    if length(&o.query_components).exceeds(0.0)? {
        lines.push(text(&[
            &js("  Query: <"),
            &joined(&o.query_components, "queryComponents")?,
            &js(">"),
        ]));
    }
    if length(&o.inject_services).exceeds(0.0)? {
        lines.push(text(&[
            &js("  Injected: "),
            &joined(&o.inject_services, "injectServices")?,
        ]));
    }
    lines.push(js(""));
    lines.push(js("Next: Register in your ModuleConfig."));
    Ok(succeeded(join(&lines, "\n")))
}

/// What the three kinds of system share: the head of the file.
struct Head {
    usings: Vec<String>,
    attributes: Vec<JsString>,
    fields: JsString,
}

impl Head {
    fn usings(&self) -> JsString {
        js(self.usings.join("\n"))
    }

    fn attributes(&self) -> JsString {
        let lines: Vec<JsString> = self
            .attributes
            .iter()
            .map(|a| text(&[&js("    "), a]))
            .collect();
        join(&lines, "\n")
    }

    /// `${fields ? fields + "\n" : ""}`.
    fn fields(&self) -> JsString {
        if self.fields.is_empty() {
            JsString::new()
        } else {
            text(&[&self.fields, &js("\n")])
        }
    }
}

fn head(o: &Options, is_job: bool, is_burst: bool) -> Result<Head, AppError> {
    let mut usings: Vec<String> = Vec::new();
    let mut using = |line: String| {
        if !usings.contains(&line) {
            usings.push(line);
        }
    };
    for key in ["ecs", "systems", "modules"] {
        using(format!("using {};", namespace_of(key)?));
    }
    if is_job || is_burst {
        using(format!("using {};", namespace_of("jobs")?));
        using("using Unity.Burst;".to_owned());
        using("using Unity.Jobs;".to_owned());
    }
    if !o.update_phase.is_empty() {
        using(format!("using {};", namespace_of("world")?));
    }
    // [Inject] field injection.
    if length(&o.inject_services).exceeds(0.0)? {
        using(format!("using {};", namespace_of("diAttributes")?));
    }

    let mut fields = Vec::new();
    for service in array(&o.inject_services, "injectServices", "map")? {
        let Value::String(service) = service else {
            return Err(type_error("svc.replace is not a function"));
        };
        let stripped = if service.units().first() == Some(&u16::from(b'I')) {
            service.slice(1, None)
        } else {
            service.clone()
        };
        fields.push(text(&[
            &js("        [Inject] private readonly "),
            service,
            &js(" _"),
            &lower_first(&stripped),
            &js(";"),
        ]));
    }

    let mut attributes = vec![
        js("[StradaSystem]"),
        js(format!(
            "[ExecutionOrder({})]",
            number_to_string(o.system_order)
        )),
    ];
    if !o.update_phase.is_empty() {
        attributes.push(text(&[
            &js("[UpdatePhase(UpdatePhase."),
            &o.update_phase,
            &js(")]"),
        ]));
    }
    for (values, variable, attribute) in [
        (&o.run_before, "runBefore", "RunBefore"),
        (&o.run_after, "runAfter", "RunAfter"),
        (&o.requires_system, "requiresSystem", "RequiresSystem"),
    ] {
        for system in iterate(values, variable)? {
            attributes.push(text(&[
                &js(format!("[{attribute}(typeof(")),
                &string_of(&system)?,
                &js("))]"),
            ]));
        }
    }
    Ok(Head {
        usings,
        attributes,
        fields: join(&fields, "\n"),
    })
}

fn generate_system_code(o: &Options) -> Result<JsString, AppError> {
    let is_burst = o
        .burst_component_count
        .is_some_and(|n| (1.0..=4.0).contains(&n));
    let is_job = o.base_class == js("JobSystemBase");
    let head = head(o, is_job, is_burst)?;
    if is_burst {
        return burst_system_code(o, &head);
    }
    if is_job {
        return job_system_code(o, &head);
    }

    // Query body using the ForEach pattern (a system with no components is refused).
    let type_args = joined(&o.query_components, "queryComponents")?;
    let params = join(&references(&o.query_components, "c")?, ", ");
    Ok(text(&[
        &head.usings(),
        &js("\n\nnamespace "),
        &o.namespace,
        &js("\n{\n"),
        &head.attributes(),
        &js("\n    public class "),
        &o.name,
        &js(" : "),
        &o.base_class,
        &js("\n    {\n"),
        &head.fields(),
        &js(
            "\n        protected override void OnInitialize() { }\n\n        \
             protected override void OnUpdate(float deltaTime)\n        {\n            \
             ForEach<",
        ),
        &type_args,
        &js(">((int entity, "),
        &params,
        &js(
            ") =>\n            {\n                // TODO: Process entity\n            \
             });\n        }\n\n        protected override void OnDispose() { }\n    }\n}\n",
        ),
    ]))
}

fn execute_signature(o: &Options) -> Result<JsString, AppError> {
    let mut parts = vec![js("int entity")];
    parts.extend(references(&o.query_components, "component")?);
    Ok(join(&parts, ", "))
}

fn burst_system_code(o: &Options, head: &Head) -> Result<JsString, AppError> {
    let job = text(&[&o.name, &js("Job")]);
    let type_args = joined(&o.query_components, "queryComponents")?;
    let signature = execute_signature(o)?;
    Ok(text(&[
        &head.usings(),
        &js("\n\nnamespace "),
        &o.namespace,
        &js("\n{\n    [BurstCompile]\n    public struct "),
        &job,
        &js(" : IJobComponent<"),
        &type_args,
        &js(">\n    {\n        public float DeltaTime;\n\n        public void Execute("),
        &signature,
        &js(")\n        {\n            // TODO: Process components\n        }\n    }\n\n"),
        &head.attributes(),
        &js("\n    public class "),
        &o.name,
        &js(" : BurstSystem<"),
        &job,
        &js(", "),
        &type_args,
        &js(">\n    {\n"),
        &head.fields(),
        &js("\n        protected override "),
        &job,
        &js(" CreateJob(float deltaTime)\n        {\n            return new "),
        &job,
        &js(
            "\n            {\n                DeltaTime = deltaTime,\n            };\n        \
             }\n    }\n}\n",
        ),
    ]))
}

fn job_system_code(o: &Options, head: &Head) -> Result<JsString, AppError> {
    let job = text(&[&o.name, &js("Job")]);
    let type_args = joined(&o.query_components, "queryComponents")?;
    let job_struct = text(&[
        &js("\n    [BurstCompile]\n    public struct "),
        &job,
        &js(" : IJobComponent<"),
        &type_args,
        &js(">\n    {\n        public float DeltaTime;\n\n        public void Execute("),
        &execute_signature(o)?,
        &js(")\n        {\n            // TODO: Process components\n        }\n    }\n"),
    ]);
    let schedule = text(&[
        &js("            return ScheduleParallel<"),
        &job,
        &js(", "),
        &type_args,
        &js(">(\n                new "),
        &job,
        &js(
            "\n                {\n                    DeltaTime = deltaTime,\n                \
             },\n                dependency: dependency);",
        ),
    ]);
    Ok(text(&[
        &head.usings(),
        &js("\n\nnamespace "),
        &o.namespace,
        &js("\n{\n"),
        &job_struct,
        &head.attributes(),
        &js("\n    public class "),
        &o.name,
        &js(" : JobSystemBase\n    {\n"),
        &head.fields(),
        &js(
            "\n        protected override void OnCreate() { }\n\n        protected override \
             JobHandle OnSchedule(float deltaTime, JobHandle dependency)\n        {\n",
        ),
        &schedule,
        &js("\n        }\n\n        protected override void OnDestroy() { }\n    }\n}\n"),
    ]))
}

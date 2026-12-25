//! `agents/tools/strada/system-create.test.ts`. The original mocks the path guard; here the real
//! guard and identifier checks answer, and they refuse every input the original made them refuse.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_replay::TempDir;
use sb_unity::agents::tools::strada::system_create::SystemCreateTool;

struct World {
    dir: TempDir,
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.join("Assets/Systems")).unwrap();
        World { dir }
    }

    fn context(&self) -> ToolContext {
        common::context(&self.dir.path())
    }

    fn run(&self, input: &str) -> ToolExecutionResult {
        common::execute(SystemCreateTool, input, self.context()).unwrap()
    }

    fn read(&self, rel: &str) -> String {
        common::read(&self.dir.path(), rel)
    }

    fn exists(&self, rel: &str) -> bool {
        Path::new(&self.dir.join(rel)).exists()
    }
}

fn has(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "missing {part:?} in:\n{text}");
    }
}

fn lacks(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(!text.contains(part), "unexpected {part:?} in:\n{text}");
    }
}

fn refused(result: &ToolExecutionResult, parts: &[&str]) {
    assert_eq!(result.is_error, Some(true), "{}", common::content(result));
    has(&common::content(result), parts);
}

#[test]
fn creates_a_valid_system_base_system() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"MovementSystem","path":"Assets/Systems/MovementSystem.cs","namespace":"Game.Systems","query_components":["Position"]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::content(&result),
        &["System 'MovementSystem' created"],
    );
    has(
        &world.read("Assets/Systems/MovementSystem.cs"),
        &[
            "public class MovementSystem : SystemBase",
            "namespace Game.Systems",
            "using Strada.Core.ECS;",
            "using Strada.Core.ECS.Systems;",
            "using Strada.Core.Modules;",
            "protected override void OnUpdate(float deltaTime)",
            "protected override void OnInitialize()",
            "protected override void OnDispose()",
            "[StradaSystem]",
            "[ExecutionOrder(0)]",
        ],
    );
}

#[test]
fn creates_a_compile_safe_job_system_base_scaffold() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"PhysicsJob","path":"Assets/Systems/PhysicsJob.cs","namespace":"Game.Physics","base_class":"JobSystemBase","query_components":["Velocity"]}"#,
    );
    assert_eq!(result.is_error, None);
    has(&common::content(&result), &["Base: JobSystemBase"]);
    let code = world.read("Assets/Systems/PhysicsJob.cs");
    has(
        &code,
        &[
            "public class PhysicsJobSystem : JobSystemBase",
            "protected override JobHandle OnSchedule(float deltaTime, JobHandle dependency)",
            "protected override void OnCreate()",
            "protected override void OnDestroy()",
            "using Unity.Burst;",
            "using Unity.Jobs;",
            "using Strada.Core.ECS.Jobs;",
        ],
    );
    lacks(
        &code,
        &["protected override void OnUpdate(float deltaTime)"],
    );
}

#[test]
fn creates_a_scheduled_job_scaffold_for_query_components() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"PhysicsJob","path":"Assets/Systems/PhysicsJob.cs","namespace":"Game.Physics","base_class":"JobSystemBase","query_components":["Position","Velocity"]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &world.read("Assets/Systems/PhysicsJob.cs"),
        &[
            "public struct PhysicsJobSystemJob : IJobComponent<Position, Velocity>",
            "ScheduleParallel<PhysicsJobSystemJob, Position, Velocity>",
            "public void Execute(int entity, ref Position position, ref Velocity velocity)",
        ],
    );
}

#[test]
fn creates_a_burst_system_with_generic_variants() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"ParticleSystem","path":"Assets/Systems/ParticleSystem.cs","namespace":"Game.Particles","burst_component_count":2,"query_components":["Position","Velocity"]}"#,
    );
    assert_eq!(result.is_error, None);
    let code = world.read("Assets/Systems/ParticleSystem.cs");
    has(
        &code,
        &[
            "public class ParticleSystem : BurstSystem<ParticleSystemJob, Position, Velocity>",
            "[BurstCompile]",
            "public struct ParticleSystemJob : IJobComponent<Position, Velocity>",
            "protected override ParticleSystemJob CreateJob(float deltaTime)",
        ],
    );
    lacks(&code, &["IJobParallelFor", "NativeArray"]);
}

#[test]
fn generates_a_query_with_the_for_each_delegate_pattern() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"DamageSystem","path":"Assets/Systems/DamageSystem.cs","namespace":"Game.Combat","query_components":["Health","Armor"]}"#,
    );
    assert_eq!(result.is_error, None);
    has(&common::content(&result), &["Query: <Health, Armor>"]);
    let code = world.read("Assets/Systems/DamageSystem.cs");
    has(
        &code,
        &["ForEach<Health, Armor>((int entity, ref Health health, ref Armor armor)"],
    );
    lacks(&code, &["World.Query", "World.GetComponentRef", "foreach"]);
}

#[test]
fn generates_inject_attribute_fields() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"SpawnSystem","path":"Assets/Systems/SpawnSystem.cs","namespace":"Game.Spawning","query_components":["SpawnPoint"],"inject_services":["ICombatService","IConfigService"]}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &common::content(&result),
        &["Injected: ICombatService, IConfigService"],
    );
    let code = world.read("Assets/Systems/SpawnSystem.cs");
    has(
        &code,
        &[
            "[Inject] private readonly ICombatService _combatService;",
            "[Inject] private readonly IConfigService _configService;",
            "using Strada.Core.DI.Attributes;",
        ],
    );
    lacks(&code, &["public SpawnSystem("]);
}

#[test]
fn supports_custom_system_order() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"LateSystem","path":"Assets/Systems/LateSystem.cs","namespace":"Game","query_components":["Lifetime"],"system_order":100}"#,
    );
    assert_eq!(result.is_error, None);
    has(
        &world.read("Assets/Systems/LateSystem.cs"),
        &["[ExecutionOrder(100)]"],
    );
}

fn refuses_without_query_components(base_class: &str) {
    let world = World::new();
    for query in ["", r#","query_components":[]"#] {
        let result = world.run(&format!(
            r#"{{"name":"Idle","path":"Assets/Systems/IdleSystem.cs","namespace":"Game.Systems","base_class":"{base_class}"{query}}}"#
        ));
        refused(&result, &["query_components", "strada_create_component"]);
        assert!(!world.exists("Assets/Systems/IdleSystem.cs"));
    }
}

#[test]
fn refuses_a_system_base_with_no_query_components() {
    refuses_without_query_components("SystemBase");
}

#[test]
fn refuses_a_job_system_base_with_no_query_components() {
    refuses_without_query_components("JobSystemBase");
}

#[test]
fn writes_no_commented_out_code() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"DamageSystem","path":"Assets/Systems/DamageSystem.cs","namespace":"Game.Combat","query_components":["Health"]}"#,
    );
    assert_eq!(result.is_error, None);
    // `/\/\/\s*ForEach/`
    let code = world.read("Assets/Systems/DamageSystem.cs");
    for comment in code.split("//").skip(1) {
        assert!(!comment.trim_start().starts_with("ForEach"), "{code}");
    }
}

#[test]
fn returns_error_for_invalid_system_name() {
    let world = World::new();
    let result =
        world.run(r#"{"name":"123Bad","path":"Assets/Systems/Bad.cs","namespace":"Game"}"#);
    refused(&result, &["invalid system name"]);
}

#[test]
fn returns_error_for_invalid_namespace() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"ValidSystem","path":"Assets/Systems/ValidSystem.cs","namespace":"123.Bad.Namespace"}"#,
    );
    refused(&result, &["invalid namespace"]);
}

#[test]
fn returns_error_for_invalid_base_class() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"ValidSystem","path":"Assets/Systems/ValidSystem.cs","namespace":"Game","base_class":"NotAValidBase"}"#,
    );
    refused(
        &result,
        &["base_class must be one of", "SystemBase", "JobSystemBase"],
    );
}

#[test]
fn returns_error_for_invalid_component_name() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"BadQuerySystem","path":"Assets/Systems/BadQuerySystem.cs","namespace":"Game","query_components":["ValidComponent","123Invalid"]}"#,
    );
    refused(&result, &["invalid component name", "123Invalid"]);
}

#[test]
fn returns_error_for_invalid_service_name() {
    let world = World::new();
    let result = world.run(
        r#"{"name":"BadServiceSystem","path":"Assets/Systems/BadServiceSystem.cs","namespace":"Game","inject_services":["IValid","not valid!"]}"#,
    );
    refused(&result, &["invalid service name", "not valid!"]);
}

#[test]
fn returns_error_in_read_only_mode() {
    let world = World::new();
    let context = ToolContext {
        read_only: true,
        ..world.context()
    };
    let result = common::execute(
        SystemCreateTool,
        r#"{"name":"SomeSystem","path":"Assets/Systems/SomeSystem.cs","namespace":"Game"}"#,
        context,
    )
    .unwrap();
    refused(&result, &["read-only"]);
}

#[test]
fn returns_error_when_required_fields_are_missing() {
    let world = World::new();
    let result = world.run(r#"{"name":"","path":"","namespace":""}"#);
    refused(&result, &["required"]);
}

#[test]
fn returns_error_for_path_traversal_attempts() {
    let world = World::new();
    let result = world.run(r#"{"name":"EvilSystem","path":"../../etc/passwd","namespace":"Game"}"#);
    assert_eq!(result.is_error, Some(true));
    let content = common::content(&result).to_lowercase();
    assert!(
        content.contains("path") || content.contains("directory"),
        "{content}"
    );
    // That path is refused for not being `.cs` first; this one reaches the guard.
    let result = world.run(
        r#"{"name":"EvilSystem","path":"../../etc/Evil.cs","namespace":"Game","query_components":["A"]}"#,
    );
    refused(&result, &["outside the project"]);
}

//! Brain's own module files, for a Core that declares no module templates.

use sb_contracts::AppError;

use super::super::namespaces::namespace_of;

pub(super) fn module_config(
    name: &str,
    namespace: &str,
    include_service: bool,
) -> Result<String, AppError> {
    let config_lines = if include_service {
        format!("        builder.RegisterService<I{name}Service, {name}Service>();")
    } else {
        String::new()
    };
    let modules = namespace_of("modules")?;
    let di = namespace_of("di")?;
    Ok(format!(
        r#"using {modules};
using {di};
using UnityEngine;

namespace {namespace}
{{
    [CreateAssetMenu(fileName = "{name}ModuleConfig", menuName = "Strada/Modules/{name}")]
    public class {name}ModuleConfig : ModuleConfig
    {{
        protected override void Configure(IModuleBuilder builder)
        {{
{config_lines}
        }}

        public override void Initialize(IServiceLocator services)
        {{
            // Called after DI container is built
        }}

        public override void Shutdown()
        {{
            // Called on application shutdown
        }}
    }}
}}
"#
    ))
}

// Core's own System template has the same empty update.
pub(super) fn system(name: &str, namespace: &str) -> Result<String, AppError> {
    let ecs = namespace_of("ecs")?;
    let systems = namespace_of("systems")?;
    let modules = namespace_of("modules")?;
    Ok(format!(
        r#"using {ecs};
using {systems};
using {modules};

namespace {namespace}
{{
    [StradaSystem]
    [ExecutionOrder(0)]
    public class {name}System : SystemBase
    {{
        protected override void OnInitialize() {{ }}

        protected override void OnUpdate(float deltaTime)
        {{
        }}

        protected override void OnDispose() {{ }}
    }}
}}
"#
    ))
}

pub(super) fn service_interface(name: &str, namespace: &str) -> String {
    format!(
        r#"namespace {namespace}
{{
    public interface I{name}Service
    {{
        // TODO: Define service contract
    }}
}}
"#
    )
}

pub(super) fn service_impl(name: &str, namespace: &str) -> Result<String, AppError> {
    let patterns = namespace_of("patterns")?;
    Ok(format!(
        r#"using {patterns};

namespace {namespace}
{{
    public class {name}Service : Service, I{name}Service
    {{
        // TODO: Implement service
    }}
}}
"#
    ))
}

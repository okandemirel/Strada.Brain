//! The analysis declarations of `intelligence/strada-analyzer.ts`.

use crate::str_union::str_union;

str_union!(EventAction {
    Publish = "publish",
    Subscribe = "subscribe",
});
str_union!(DependencyKind {
    Inherits = "inherits",
    Implements = "implements",
    Injects = "injects",
    UsesEvent = "uses_event",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ModuleInfo {
    pub name: String,
    pub class_name: String,
    pub file_path: String,
    pub namespace: String,
    pub systems: Vec<String>,
    pub services: Vec<String>,
    pub dependencies: Vec<String>,
    pub line_number: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemInfo {
    pub name: String,
    pub file_path: String,
    pub namespace: String,
    pub base_class: String,
    pub line_number: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentInfo {
    pub name: String,
    pub file_path: String,
    pub namespace: String,
    pub is_readonly: bool,
    pub line_number: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServiceInfo {
    pub interface_name: String,
    pub implementation_name: String,
    pub interface_file: String,
    pub implementation_file: String,
    pub namespace: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediatorInfo {
    pub name: String,
    pub view_type: String,
    pub file_path: String,
    pub namespace: String,
    pub line_number: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControllerInfo {
    pub name: String,
    pub model_type: String,
    pub file_path: String,
    pub namespace: String,
    pub line_number: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventUsage {
    pub event_type: String,
    pub action: EventAction,
    pub file_path: String,
    pub line_number: f64,
    pub class_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DependencyEdge {
    pub from: String,
    pub to: String,
    pub r#type: DependencyKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AsmdefInfo {
    pub name: String,
    pub file_path: String,
    pub root_namespace: String,
    pub references: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrefabInfo {
    pub name: String,
    pub file_path: String,
    pub script_guids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneInfo {
    pub name: String,
    pub file_path: String,
    pub root_object_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkippedFileInfo {
    pub file_path: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StradaProjectAnalysis {
    pub modules: Vec<ModuleInfo>,
    pub systems: Vec<SystemInfo>,
    pub components: Vec<ComponentInfo>,
    pub services: Vec<ServiceInfo>,
    pub mediators: Vec<MediatorInfo>,
    pub controllers: Vec<ControllerInfo>,
    pub events: Vec<EventUsage>,
    pub dependencies: Vec<DependencyEdge>,
    pub asmdefs: Vec<AsmdefInfo>,
    pub prefabs: Vec<PrefabInfo>,
    pub scenes: Vec<SceneInfo>,
    pub cs_file_count: f64,
    pub analyzed_file_count: f64,
    pub skipped_files: Vec<SkippedFileInfo>,
    /// Epoch milliseconds of the `Date`.
    pub analyzed_at: f64,
}

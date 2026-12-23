//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct StradaProjectAnalysis {
    pub modules: Vec<crate::intelligence_strada_analyzer::ModuleInfo>,
    pub systems: Vec<crate::intelligence_strada_analyzer::SystemInfo>,
    pub components: Vec<crate::intelligence_strada_analyzer::ComponentInfo>,
    pub services: Vec<crate::intelligence_strada_analyzer::ServiceInfo>,
    pub mediators: Vec<crate::intelligence_strada_analyzer::MediatorInfo>,
    pub controllers: Vec<crate::intelligence_strada_analyzer::ControllerInfo>,
    pub events: Vec<crate::intelligence_strada_analyzer::EventUsage>,
    pub dependencies: Vec<crate::intelligence_strada_analyzer::DependencyEdge>,
    pub asmdefs: Vec<crate::intelligence_strada_analyzer::AsmdefInfo>,
    pub prefabs: Vec<crate::intelligence_strada_analyzer::PrefabInfo>,
    pub scenes: Vec<crate::intelligence_strada_analyzer::SceneInfo>,
    pub cs_file_count: f64,
    pub analyzed_file_count: f64,
    pub skipped_files: Vec<crate::intelligence_strada_analyzer::SkippedFileInfo>,
    pub analyzed_at: f64,
}

#[derive(Clone)]
pub struct AsmdefInfo {
    pub name: String,
    pub file_path: String,
    pub root_namespace: String,
    pub references: Vec<String>,
}

#[derive(Clone)]
pub struct ComponentInfo {
    pub name: String,
    pub file_path: String,
    pub namespace: String,
    pub is_readonly: bool,
    pub line_number: f64,
}

#[derive(Clone)]
pub struct ControllerInfo {
    pub name: String,
    pub model_type: String,
    pub file_path: String,
    pub namespace: String,
    pub line_number: f64,
}

#[derive(Clone)]
pub enum DependencyEdgeType {
    Inherits,
    Implements,
    Injects,
    UsesEvent,
}

#[derive(Clone)]
pub struct DependencyEdge {
    pub from: String,
    pub to: String,
    pub r#type: crate::intelligence_strada_analyzer::DependencyEdgeType,
}

#[derive(Clone)]
pub enum EventUsageAction {
    Publish,
    Subscribe,
}

#[derive(Clone)]
pub struct EventUsage {
    pub event_type: String,
    pub action: crate::intelligence_strada_analyzer::EventUsageAction,
    pub file_path: String,
    pub line_number: f64,
    pub class_name: String,
}

#[derive(Clone)]
pub struct MediatorInfo {
    pub name: String,
    pub view_type: String,
    pub file_path: String,
    pub namespace: String,
    pub line_number: f64,
}

#[derive(Clone)]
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

#[derive(Clone)]
pub struct PrefabInfo {
    pub name: String,
    pub file_path: String,
    pub script_guids: Vec<String>,
}

#[derive(Clone)]
pub struct SceneInfo {
    pub name: String,
    pub file_path: String,
    pub root_object_count: f64,
}

#[derive(Clone)]
pub struct ServiceInfo {
    pub interface_name: String,
    pub implementation_name: String,
    pub interface_file: String,
    pub implementation_file: String,
    pub namespace: String,
}

#[derive(Clone)]
pub struct SkippedFileInfo {
    pub file_path: String,
    pub reason: String,
}

#[derive(Clone)]
pub struct SystemInfo {
    pub name: String,
    pub file_path: String,
    pub namespace: String,
    pub base_class: String,
    pub line_number: f64,
}

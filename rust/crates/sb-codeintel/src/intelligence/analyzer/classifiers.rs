//! Which types are modules, systems, components, services, mediators and controllers.

use sb_contracts::intelligence::strada_analyzer::{
    ComponentInfo, ControllerInfo, MediatorInfo, ModuleInfo, ServiceInfo, SystemInfo,
};
use sb_js::jsre::RegExp;
use sb_js::{JsError, JsString, to_upper_case};

use super::source_index::ParsedFile;
use crate::intelligence::csharp_deep_parser::{
    ClassDecl, deep_implements, deep_inherits_from, get_classes, get_structs, strip_generic_args,
};
use crate::intelligence::framework::framework_schema_provider::get_framework_schema_provider;
use crate::intelligence::framework::framework_store::StoreError;
use crate::intelligence::strada_drift_validator::{api, texts};

fn text(of: &JsString) -> String {
    of.to_string_lossy()
}

/// Whether a type name reads as an interface: `I` followed by a unit that is its own upper case.
pub(super) fn is_interface_name(name: &JsString) -> bool {
    match name.units() {
        [first, second, ..] if *first == u16::from(b'I') => char::from_u32(u32::from(*second))
            .is_none_or(|c| {
                let c = c.to_string();
                to_upper_case(&c) == c
            }),
        _ => false,
    }
}

fn system_bases() -> Result<Vec<JsString>, StoreError> {
    Ok(match get_framework_schema_provider() {
        Some(provider) => provider.get_system_base_classes()?,
        None => texts(&api(&["baseClasses", "systems"])?),
    })
}

/// The bases whose names start with `I` or not that are never service interfaces.
fn known_base_classes() -> Result<Vec<JsString>, StoreError> {
    let mut known = system_bases()?;
    known.extend(["EntityMediator", "Controller", "ModuleConfig"].map(JsString::from));
    Ok(known)
}

fn classes(cached: &[ParsedFile]) -> impl Iterator<Item = (&ParsedFile, &ClassDecl)> {
    cached
        .iter()
        .flat_map(|file| get_classes(&file.ast).into_iter().map(move |c| (file, c)))
}

pub(super) fn find_modules(cached: &[ParsedFile]) -> Vec<ModuleInfo> {
    classes(cached)
        .filter(|(_, c)| deep_inherits_from(*c, "ModuleConfig"))
        .map(|(file, c)| {
            let class_name = text(&c.name);
            let name = class_name
                .strip_suffix("ModuleConfig")
                .or_else(|| class_name.strip_suffix("Module"))
                .unwrap_or(&class_name)
                .to_owned();
            ModuleInfo {
                name,
                class_name,
                file_path: file.ast.file_path.clone(),
                namespace: file.class_namespace(c),
                systems: Vec::new(),
                services: Vec::new(),
                dependencies: Vec::new(),
                line_number: c.line as f64,
            }
        })
        .collect()
}

pub(super) fn find_systems(cached: &[ParsedFile]) -> Result<Vec<SystemInfo>, StoreError> {
    let mut bases = system_bases()?;
    let variants = match get_framework_schema_provider() {
        Some(provider) => provider.get_burst_system_variants()?,
        None => texts(&api(&["baseClasses", "burstSystemVariants"])?),
    };
    let mut burst: Vec<JsString> = Vec::new();
    for variant in variants {
        let stripped = strip_generic_args(&variant);
        if !burst.contains(&stripped) {
            burst.push(stripped);
        }
    }
    bases.extend(burst);

    let abstract_word = JsString::from("abstract");
    let mut systems = Vec::new();
    for (file, class) in classes(cached) {
        if class.modifiers.contains(&abstract_word) {
            continue;
        }
        if let Some(base) = bases
            .iter()
            .find(|base| deep_inherits_from(class, &text(base)))
        {
            let base_class = class
                .base_types
                .iter()
                .find(|bt| bases.contains(&strip_generic_args(bt)))
                .unwrap_or(base);
            systems.push(SystemInfo {
                name: text(&class.name),
                file_path: file.ast.file_path.clone(),
                namespace: file.class_namespace(class),
                base_class: text(base_class),
                line_number: class.line as f64,
            });
        }
    }
    Ok(systems)
}

pub(super) fn find_components(cached: &[ParsedFile]) -> Vec<ComponentInfo> {
    let readonly = JsString::from("readonly");
    cached
        .iter()
        .flat_map(|file| get_structs(&file.ast).into_iter().map(move |s| (file, s)))
        .filter(|(_, s)| deep_implements(*s, "IComponent"))
        .map(|(file, s)| ComponentInfo {
            name: text(&s.name),
            file_path: file.ast.file_path.clone(),
            namespace: file.struct_namespace(s),
            is_readonly: s.modifiers.contains(&readonly),
            line_number: s.line as f64,
        })
        .collect()
}

pub(super) fn find_services(cached: &[ParsedFile]) -> Result<Vec<ServiceInfo>, StoreError> {
    let known = known_base_classes()?;
    let mut services = Vec::new();
    for (file, class) in classes(cached) {
        for base in &class.base_types {
            let clean = strip_generic_args(base);
            if is_interface_name(&clean) && !known.contains(&clean) {
                services.push(ServiceInfo {
                    interface_name: text(&clean),
                    implementation_name: text(&class.name),
                    interface_file: String::new(),
                    implementation_file: file.ast.file_path.clone(),
                    namespace: file.class_namespace(class),
                });
            }
        }
    }
    Ok(services)
}

/// `cls.baseTypes.find(bt => stripGenericArgs(bt) === base)?.match(/base<(\w+)>/)[1]`, or
/// `unknown`.
fn type_argument(class: &ClassDecl, base: &str) -> Result<String, JsError> {
    let wanted = JsString::from(base);
    let Some(found) = class
        .base_types
        .iter()
        .find(|bt| strip_generic_args(bt) == wanted)
    else {
        return Ok("unknown".to_owned());
    };
    let units = found.units();
    let matched = RegExp::from_str(&format!(r"{base}<(\w+)>"), "")?.try_exec(units)?;
    Ok(matched
        .and_then(|m| m.group(units, 1).map(String::from_utf16_lossy))
        .unwrap_or_else(|| "unknown".to_owned()))
}

pub(super) fn find_mediators(cached: &[ParsedFile]) -> Result<Vec<MediatorInfo>, JsError> {
    classes(cached)
        .filter(|(_, c)| deep_inherits_from(*c, "EntityMediator"))
        .map(|(file, c)| {
            Ok(MediatorInfo {
                name: text(&c.name),
                view_type: type_argument(c, "EntityMediator")?,
                file_path: file.ast.file_path.clone(),
                namespace: file.class_namespace(c),
                line_number: c.line as f64,
            })
        })
        .collect()
}

pub(super) fn find_controllers(cached: &[ParsedFile]) -> Result<Vec<ControllerInfo>, JsError> {
    classes(cached)
        .filter(|(_, c)| deep_inherits_from(*c, "Controller"))
        .map(|(file, c)| {
            Ok(ControllerInfo {
                name: text(&c.name),
                model_type: type_argument(c, "Controller")?,
                file_path: file.ast.file_path.clone(),
                namespace: file.class_namespace(c),
                line_number: c.line as f64,
            })
        })
        .collect()
}

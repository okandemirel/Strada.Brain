//! `assessUnregisteredServices`: a `…Service` class the project declares and no file registers
//! with Strada.Core's container.

use std::collections::HashSet;

use sb_codeintel::agents::autonomy::csharp_source::is_vendor_path;
use sb_js::{JsError, trim};

use crate::re::group;
use crate::text::{join, relative};
use crate::unity::project_fs::{DefaultSceneIo, SCENE_WALK_BUDGET, SceneWiringIo};
use crate::unity::rules::view_layer::code_of;

/// A service the project declares and nothing registers with the container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnregisteredService {
    /// The class's name, as declared.
    pub name: String,
    /// Its path, relative to the project.
    pub file: String,
}

pub(crate) fn is_source_file(f: &str) -> bool {
    f.ends_with(".cs") && !is_vendor_path(f)
}

/// Only files `authored` accepts are judged, when it is given; test code is skipped.
pub fn assess_unregistered_services(
    project_path: &str,
    io: Option<&dyn SceneWiringIo>,
    authored: Option<&dyn Fn(&str) -> bool>,
) -> Result<Vec<UnregisteredService>, JsError> {
    let io = io.unwrap_or(&DefaultSceneIo);
    let assets = join(&[project_path, "Assets"]);
    if !io.exists(&assets) {
        return Ok(Vec::new());
    }
    let mut scripts = io.list_files(&assets, Some(&is_source_file));
    scripts.retain(|f| is_source_file(f));
    // A TRUNCATED WALK CANNOT ACCUSE: the file that holds the registration may be past it.
    if scripts.is_empty() || scripts.len() >= SCENE_WALK_BUDGET {
        return Ok(Vec::new());
    }

    // The type arguments of a registration call: `RegisterService<IFoo, Foo>()`.
    let type_args = re!(r"\bRegister(?:Service|Controller)\s*<([^>]+)>", "gu");
    // A class whose name ends in `Service`, with whatever modifiers and attributes precede it.
    let declaration = re!(
        r"((?:\[[^\]]*\]\s*|(?:public|internal|private|protected|sealed|abstract|static|partial)\s+)*)class\s+(\w*Service)\b",
        "gu"
    );
    let global_prefix = re!(r"^global::", "u");
    let tests = re!(r"[/\\]Tests?[/\\]", "u");

    let mut declared = Vec::new();
    let mut registered = HashSet::new();
    for script in &scripts {
        // Unreadable file: absence of evidence. It may hold the registration.
        let Some(text) = code_of(io, script) else {
            return Ok(Vec::new());
        };
        for m in type_args.all(&text)? {
            for arg in group(&m, 1).unwrap_or_default().split(',') {
                let name = global_prefix.replace(trim(arg), "")?;
                if let Some(last) = name.split('.').next_back()
                    && !last.is_empty()
                {
                    registered.insert(last.to_owned());
                }
            }
        }
        // A test may hold a registration, so tests are read for registrations and only skipped
        // as DECLARATION sites.
        if tests.test(script)? || authored.is_some_and(|a| !a(script)) {
            continue;
        }
        for m in declaration.all(&text)? {
            let prefix = group(&m, 1).unwrap_or_default();
            if re!(r"\babstract\b", "u").test(&prefix)?
                // The attribute that registers a service without a Configure line.
                || re!(r"\[\s*(?:[\w.]+\.)?AutoRegister\w*", "u").test(&prefix)?
            {
                continue;
            }
            let file = Some(relative(project_path, script))
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| script.clone());
            declared.push(UnregisteredService {
                name: group(&m, 2).unwrap_or_default(),
                file: file.replace('\\', "/"),
            });
        }
    }
    declared.retain(|d| !registered.contains(&d.name));
    Ok(declared)
}

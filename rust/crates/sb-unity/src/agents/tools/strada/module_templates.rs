//! `module-templates.ts`: a module's file contents are declared by the installed Strada.Core in
//! `ModuleSourceTemplates.cs`, and read by running it.

use std::cell::RefCell;
use std::rc::Rc;

use sb_js::{JsString, path};

use super::csharp_subset::eval::Program;
pub use super::csharp_subset::eval::TemplateFile;
use super::csharp_subset::lexer::lex;
use super::csharp_subset::syntax::declarations;
use super::csharp_subset::{Failure, units};
use super::module_folders::{LayoutFs, NodeFs};

/// Where an installed Strada.Core declares its module templates.
pub const TEMPLATE_DECLARATION_FILE: &str =
    "Editor/ModuleGenerator/Templates/ModuleSourceTemplates.cs";

/// `ModuleSourceTemplates`.
#[derive(Clone)]
pub struct ModuleSourceTemplates {
    /// Absolute path of the file the templates were read from.
    pub file: String,
    /// The option fields this Core's `ModuleTemplateOptions` declares.
    pub options: Vec<String>,
    program: Rc<RefCell<Program>>,
}

impl ModuleSourceTemplates {
    /// Core's `ModuleSourceTemplates.Files(name, ns, options)`, by `ModuleTemplateOptions`
    /// field name; an unset one takes Core's default.
    ///
    /// # Errors
    ///
    /// The message of what running the file throws.
    pub fn render(
        &self,
        name: &str,
        namespace: &str,
        selection: &[(&str, bool)],
    ) -> Result<Vec<TemplateFile>, JsString> {
        self.program
            .borrow_mut()
            .files(name, namespace, selection)
            .map_err(|e| e.0)
    }
}

pub enum TemplateLookup {
    Declared(ModuleSourceTemplates),
    Absent,
    Unreadable(JsString),
}

fn parse(source: &str, file: &str) -> Result<ModuleSourceTemplates, Failure> {
    let tokens = lex(&units(source))?;
    let mut program = Program::new(declarations(&tokens)?)?;
    let options: Vec<String> = program
        .option_defaults()?
        .iter()
        .map(|(name, _)| String::from_utf16_lossy(name))
        .collect();
    let all: Vec<(&str, bool)> = options.iter().map(|o| (o.as_str(), true)).collect();
    program.files("Probe", "Probe.Namespace", &[])?;
    program.files("Probe", "Probe.Namespace", &all)?;
    for option in &options {
        program.files("Probe", "Probe.Namespace", &[(option.as_str(), true)])?;
    }
    Ok(ModuleSourceTemplates {
        file: file.to_owned(),
        options,
        program: Rc::new(RefCell::new(program)),
    })
}

/// Parses a `ModuleSourceTemplates.cs`. Every selection of one option, of all and of none is
/// rendered once, so a construct this reader cannot follow is found when the file is read.
///
/// # Errors
///
/// The message of what the original throws.
pub fn parse_module_source_templates(
    source: &str,
    file: &str,
) -> Result<ModuleSourceTemplates, JsString> {
    parse(source, file).map_err(|e| e.0)
}

/// The templates a Strada.Core checkout rooted at `core_root` declares.
pub fn read_templates_at(core_root: &str, fs: &dyn LayoutFs) -> TemplateLookup {
    let file = path::join(&[core_root, TEMPLATE_DECLARATION_FILE]);
    if !fs.exists(&file) {
        return TemplateLookup::Absent;
    }
    let unreadable = |what: &JsString| {
        let mut reason = JsString::from(format!("{TEMPLATE_DECLARATION_FILE}: ").as_str());
        reason.push(what);
        TemplateLookup::Unreadable(reason)
    };
    let Some(source) = fs.read(&file) else {
        return unreadable(&JsString::from("could not be read"));
    };
    match parse_module_source_templates(&source, &file) {
        Ok(templates) => TemplateLookup::Declared(templates),
        Err(message) => unreadable(&message),
    }
}

/// The templates of the Strada.Core installed in this project.
pub fn read_module_templates(project_path: &str, core_install_path: &str) -> TemplateLookup {
    read_templates_at(&path::join(&[project_path, core_install_path]), &NodeFs)
}

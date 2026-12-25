//! What the installed Strada.Core declares for a module, and the refusals where it does not.

use sb_contracts::AppError;
use sb_js::JsString;

use super::super::input::{js, text, thrown};
use super::super::module_folders::{
    CORE_INSTALL_PATH, DeclaredLayout, LayoutLookup, NodeFs, incomplete_checkout_hint,
    read_module_layout,
};
use super::super::module_templates::{
    ModuleSourceTemplates, TEMPLATE_DECLARATION_FILE, TemplateLookup, read_module_templates,
};

pub(super) struct Framework {
    pub(super) layout: DeclaredLayout,
    /// `None` where the Core predates source templates.
    pub(super) templates: Option<ModuleSourceTemplates>,
}

/// The layout and the templates, or the text of the refusal.
pub(super) fn read(project: &str) -> Result<Result<Framework, JsString>, AppError> {
    let at = CORE_INSTALL_PATH;
    // The folder list is Strada.Core's, not ours.
    let layout = match read_module_layout(project, &NodeFs).map_err(thrown)? {
        LayoutLookup::Declared(layout) => layout,
        LayoutLookup::NotInstalled => {
            return Ok(Err(js(format!(
                "Error: Strada.Core is not installed at {at}, and it is where a module's folder \
                 structure is declared. Install the framework first — guessing the structure is \
                 how a module ends up in a shape the framework never agreed to."
            ))));
        }
        LayoutLookup::Incomplete => {
            let hint = incomplete_checkout_hint();
            return Ok(Err(js(format!(
                "Error: the Strada.Core checkout is incomplete — {at} is there, but {hint}. No \
                 module was created — guessing the structure is how a module ends up in a shape \
                 the framework never agreed to."
            ))));
        }
        // Kept apart from "not installed".
        LayoutLookup::Unreadable(reason) => {
            return Ok(Err(js(format!(
                "Error: Strada.Core is installed at {at}, but its module layout could not be read \
                 ({reason}). The framework may declare its layout somewhere this tool does not \
                 yet read, or the checkout is incomplete. No module was created — guessing the \
                 structure is how a module ends up in a shape the framework never agreed to."
            ))));
        }
    };

    // File contents are Strada.Core's too. A Core from before its templates keeps Brain's own;
    // templates it has but this cannot read refuse, like a layout it cannot read.
    let templates = match read_module_templates(project, at) {
        TemplateLookup::Declared(templates) => Some(templates),
        TemplateLookup::Absent => None,
        TemplateLookup::Unreadable(reason) => {
            return Ok(Err(text(&[
                &js(format!(
                    "Error: Strada.Core is installed at {at} and declares its module templates, \
                     but they could not be read ("
                )),
                &reason,
                &js(format!(
                    "). No module was created — files written from a guess are how a module ends \
                     up in a shape the framework never agreed to. Write the module's files by \
                     hand from {at}/{TEMPLATE_DECLARATION_FILE}: its Files() lists each file and \
                     its text."
                )),
            ])));
        }
    };
    Ok(Ok(Framework { layout, templates }))
}

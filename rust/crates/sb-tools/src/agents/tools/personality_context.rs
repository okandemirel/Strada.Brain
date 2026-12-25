//! `agents/tools/personality-context.ts`: what the personality tools find on the context.

use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
pub use sb_contracts::agents::tools::tool_core_interface::{
    SoulLoaderLike, SoulLoaderWithPersistence, UserProfileStoreLike,
};
use sb_js::JsString;

/// The loader that has `getProfiles`.
pub fn has_soul_loader(context: &ToolContext) -> Option<Rc<dyn SoulLoaderLike>> {
    context.soul_loader.clone()
}

/// The loader that has `saveProfile` and `getProfileContent` as well.
pub fn has_soul_loader_with_persistence(
    context: &ToolContext,
) -> Option<Rc<dyn SoulLoaderWithPersistence>> {
    context
        .soul_loader
        .clone()
        .and_then(|loader| loader.persistence())
}

/// The store that has `setActivePersona`.
pub fn has_user_profile_store(context: &ToolContext) -> Option<Rc<dyn UserProfileStoreLike>> {
    context.user_profile_store.clone()
}

/// `userId ?? chatId`, where it is truthy.
pub(super) fn persist_key(context: &ToolContext) -> Option<&str> {
    context.user_id.as_deref().or(context.chat_id.as_deref())
}

/// `text.toLowerCase().trim()`; a lone surrogate stays as it is.
pub(super) fn lower_trimmed(text: &JsString) -> JsString {
    let mut lowered = JsString::from("");
    let mut run = String::new();
    for unit in char::decode_utf16(text.units().iter().copied()) {
        match unit {
            Ok(c) => run.push(c),
            Err(lone) => {
                lowered.push_str(&sb_js::to_lower_case(&run));
                run.clear();
                lowered.push(&JsString::from_units(vec![lone.unpaired_surrogate()]));
            }
        }
    }
    lowered.push_str(&sb_js::to_lower_case(&run));
    super::js::trimmed(&lowered)
}

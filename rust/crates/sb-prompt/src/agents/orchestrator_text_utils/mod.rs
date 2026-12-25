//! `agents/orchestrator-text-utils.ts`: what is read out of a user's words, and the small
//! texts built from a profile.

pub mod directives;
pub mod identity;
pub mod language;
pub mod profile_prompt;
pub mod response_contract;

pub use directives::autonomy::is_autonomy_enable_directive;
pub use directives::persona::{
    detect_active_persona_preference, detect_assistant_persona_preference,
    detect_assistant_personality_preference,
};
pub use directives::reply_prefs::{
    ResponseFormatPreference, detect_communication_style_preference,
    detect_response_format_preference, detect_verbosity_preference,
};
pub use directives::user_name::sanitize_display_name;
pub use directives::{
    AutonomousMode, DirectiveProfile, NaturalLanguageDirectiveUpdates,
    extract_natural_language_directive_updates, sanitize_preference_text, trim_directive_tail,
};
pub use identity::{
    IdentityLinkResolver, resolve_conversation_owner, resolve_conversation_scope,
    resolve_identity_key,
};
pub use language::{detect_language_from_text, language_display_name};
pub use profile_prompt::{
    ProfileView, build_profile_parts, get_boolean_preference, get_string_preference,
};
pub use response_contract::{
    apply_visible_response_contract, build_exact_response_directive, extract_exact_response_literal,
};
pub use sb_values::agents::orchestrator_text_utils::strip_visible_provider_artifacts;

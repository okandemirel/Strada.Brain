//! `/persona`.

use std::rc::Rc;

use sb_contracts::AppError;

use super::super::access::identity_key;
use super::super::format::{cat, units};
use super::dispatch::{CommandHandler, lossy, lower, said};
use crate::js::awaited;
use sb_js::JsString;

const SYSTEM_PROFILES: [&str; 4] = ["default", "casual", "formal", "minimal"];

impl CommandHandler {
    /// Stores the persona of one person; a failure is not fatal.
    fn keep_persona(&self, identity: &str, persona: &str) {
        if let Some(store) = &self.user_profile_store {
            let _ = store.set_active_persona(identity, persona);
        }
    }

    pub(super) async fn handle_persona(
        &self,
        chat_id: &str,
        words: &[JsString],
        user_id: Option<&str>,
    ) -> Result<(), AppError> {
        let Some(soul) = self.soul_loader.clone() else {
            return self
                .say(chat_id, "Personality management is not available.")
                .await;
        };

        let identity = identity_key(chat_id, user_id);
        let args = &lossy(words);
        let subcommand = lower(args, 0).unwrap_or_default();
        // The name as text finds profiles; as typed it is what the chat is told back.
        let name = lower(args, 1).filter(|n| !n.is_empty());
        let typed = said(words, 1)
            .map(sb_js::to_lower_case_js)
            .unwrap_or_default();

        match subcommand.as_str() {
            // No args → show the current profile and usage
            "" => {
                let active = soul.active_profile()?;
                let profiles = soul.profiles()?;
                let custom = if soul.is_custom_profile(&active)? {
                    " (custom)"
                } else {
                    ""
                };
                let available: Vec<String> = profiles.iter().map(|p| format!("`{p}`")).collect();
                let text = format!(
                    "*Active Personality:* `{active}`{custom}\n*Available:* {}\n\n\
                     Usage:\n\
                     `/persona list` - List all profiles\n\
                     `/persona switch <name>` - Switch profile\n\
                     `/persona create <name>` - Create a custom profile\n\
                     `/persona delete <name>` - Delete a custom profile",
                    available.join(", ")
                );
                self.markdown(chat_id, &text).await
            }
            "list" | "listele" => {
                let profiles = soul.profiles()?;
                let active = soul.active_profile()?;
                let mut lines = Vec::with_capacity(profiles.len());
                for profile in &profiles {
                    let marker = if *profile == active {
                        " **(active)**"
                    } else {
                        ""
                    };
                    let custom = if soul.is_custom_profile(profile)? {
                        " _(custom)_"
                    } else {
                        ""
                    };
                    lines.push(format!("`{profile}`{marker}{custom}"));
                }
                let text = format!("*Personality Profiles*\n\n{}", lines.join("\n"));
                self.markdown(chat_id, &text).await
            }
            "switch" | "degistir" => {
                let Some(name) = name else {
                    return self.say(chat_id, "Usage: /persona switch <name>").await;
                };
                let available = soul.profiles()?;
                if !available.contains(&name) {
                    let after = format!("\" not found. Available: {}", available.join(", "));
                    return self.say_about(chat_id, "Profile \"", &typed, &after).await;
                }
                // Kept per person; the loader itself is not changed.
                self.keep_persona(&identity, &name);
                let text = format!(
                    "Personality switched to `{name}`. My responses will now reflect this style."
                );
                self.markdown(chat_id, &text).await
            }
            "create" | "olustur" => {
                if name.is_none() {
                    return self.say(chat_id, "Usage: /persona create <name>").await;
                }
                let before = "Tell me what kind of personality you want for \"";
                let after = "\" and I'll create it for you! Describe the tone, style, and behavior you'd like.";
                self.say_about(chat_id, before, &typed, after).await
            }
            "delete" | "sil" => {
                let Some(name) = name else {
                    return self.say(chat_id, "Usage: /persona delete <name>").await;
                };
                if SYSTEM_PROFILES.contains(&name.as_str()) {
                    let text = format!(
                        "Cannot delete system profile \"{name}\". Only custom profiles can be deleted."
                    );
                    return self.say(chat_id, &text).await;
                }

                if awaited(Rc::clone(&soul).delete_profile(name.clone())).await? {
                    // A deleted active persona falls back in the profile store.
                    self.keep_persona(&identity, "default");
                    let back = if soul.active_profile()? == "default" {
                        " Switched back to default personality."
                    } else {
                        ""
                    };
                    let (before, after) = ("Custom profile `", format!("` deleted.{back}"));
                    let text = cat(&[&units(before), typed.units(), &units(&after)]);
                    self.markdown_js(chat_id, &text).await
                } else {
                    let after = "\". It may not exist or may be a system profile.";
                    self.say_about(chat_id, "Could not delete \"", &typed, after)
                        .await
                }
            }
            _ => {
                self.say(
                    chat_id,
                    "Usage: /persona | /persona list | /persona switch <name> | /persona create <name> | /persona delete <name>",
                )
                .await
            }
        }
    }
}

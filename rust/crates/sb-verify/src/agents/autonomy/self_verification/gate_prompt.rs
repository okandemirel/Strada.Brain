//! The verification reminder.

use sb_js::{JsError, JsString};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::super::constants::has_compilable_ext;
use super::debt_state::{MAX_BUILD_GATE_EMISSIONS, MAX_UNITY_ERROR_ATTEMPTS, SelfVerification};

fn bullet(mark: &str, text: &JsString) -> JsString {
    let mut line = JsString::from(mark);
    line.push(text);
    line
}

/// `detail.replace(/\s+/gu, " ").trim().slice(0, 160)`.
fn head_of(detail: &JsString) -> JsString {
    let mut joined: Vec<u16> = Vec::new();
    let mut spaces = false;
    for &unit in detail.units() {
        let space = char::from_u32(u32::from(unit)).is_some_and(sb_js::is_js_space);
        if !space {
            joined.push(unit);
        } else if !spaces {
            joined.push(u16::from(b' '));
        }
        spaces = space;
    }
    let mut head = sb_js::trim_units(&joined).to_vec();
    head.truncate(160);
    JsString::from_units(head)
}

impl SelfVerification {
    /// Build a verification reminder; only called when `needs_verification()` is true.
    pub fn get_prompt(&mut self) -> Result<JsString, JsError> {
        // The headline names a measurement, so it is said only when the state says so.
        let build_gate_open = self.has_compilable_changes && self.last_build_ok != Some(true);
        if build_gate_open {
            self.build_gate_emissions += 1;
        }
        let files = &self.pending_files.order;
        let has_cs_files = files.iter().any(|f| has_compilable_ext(f));

        let mut lines: Vec<JsString> = Vec::new();
        if build_gate_open {
            lines.push(
                "[VERIFICATION REQUIRED] You modified compilable files without verifying:".into(),
            );
            for file in files.iter().take(8) {
                lines.push(format!("  - {file}").as_str().into());
            }
            if files.len() > 8 {
                lines.push(
                    format!("  ... and {} more", files.len() - 8)
                        .as_str()
                        .into(),
                );
            }
            if self.build_gate_emissions >= MAX_BUILD_GATE_EMISSIONS {
                lines.push(
                    format!(
                        "This is the last time this is asked ({}/{MAX_BUILD_GATE_EMISSIONS}). If \
                         these files still cannot be verified when you finish, report them as \
                         unverified — say which files and why verification was impossible — rather \
                         than reporting the work as done.",
                        self.build_gate_emissions
                    )
                    .as_str()
                    .into(),
                );
            }
        }

        if self.has_unrun_tests() {
            if !lines.is_empty() {
                lines.push(JsString::new());
            }
            lines.push("[TESTS NOT RUN] You changed test files and no tool has run them:".into());
            for file in self.pending_test_files.order.iter().take(5) {
                lines.push(format!("  - {file}").as_str().into());
            }
            lines.push(
                "A clean compile does not run tests — unity_verify_change says so itself.".into(),
            );
            lines.push(
                "Run unity_playmode_verify. A test that has never run is not evidence of anything."
                    .into(),
            );
        }

        if self.has_failing_test_run() {
            if !lines.is_empty() {
                lines.push(JsString::new());
            }
            lines.push(
                "[TESTS FAILING] The last test run reported failures and no later run has passed."
                    .into(),
            );
            lines.push("Fix the failing tests and re-run unity_playmode_verify until green — a failing suite is not DONE.".into());
        }

        let errors = &self.unity_console_errors;
        if !errors.is_empty() {
            lines.push(
                format!(
                    "\n[UNITY CONSOLE ERRORS - Attempt {}/{MAX_UNITY_ERROR_ATTEMPTS}]",
                    self.unity_error_resolution_attempts
                )
                .as_str()
                .into(),
            );
            lines.push(
                format!("Unity console still has {} error(s):", errors.len())
                    .as_str()
                    .into(),
            );
            lines.extend(errors.iter().take(5).map(|e| bullet("  ✗ ", e)));
            if errors.len() > 5 {
                lines.push(
                    format!("  ... and {} more", errors.len() - 5)
                        .as_str()
                        .into(),
                );
            }
            lines.push("Fix these errors and run unity_verify_change again. Do NOT declare DONE until Unity console is clean.".into());
        } else if build_gate_open {
            lines.push(if has_cs_files {
                "\nUse unity_verify_change to verify compilation and check the Unity console — it compiles headlessly and needs no bridge. Do not use dotnet_build: a Unity project has no .sln until the Editor has been opened once.\nBATCH IT: a headless compile costs minutes, so finish the whole logical unit (all files of the change) BEFORE verifying — do not compile after each individual edit.".into()
            } else {
                "\nRun the most relevant verification tool or command before declaring the task complete.".into()
            });
        }

        // The gates above say what is open; this says why the last attempt did not close it.
        if let Some(unmeasured) = &self.unmeasured
            && !lines.is_empty()
        {
            let said = sanitize_prompt_injection(head_of(&unmeasured.detail))?;
            let how = if unmeasured.never_ran {
                "never ran"
            } else {
                "answered without a verdict"
            };
            let mut line = JsString::from(
                format!("[NOT MEASURED] The last {} call {how}", unmeasured.tool).as_str(),
            );
            if !said.is_empty() {
                line.push_str(": \"");
                line.push(&said);
                line.push_str("\"");
            }
            line.push_str(". It is neither a pass nor a failure — run it again, or another verifier, once it can answer.");
            lines.push(JsString::new());
            lines.push(line);
        }

        let mut prompt = JsString::new();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                prompt.push_str("\n");
            }
            prompt.push(line);
        }
        Ok(prompt)
    }
}

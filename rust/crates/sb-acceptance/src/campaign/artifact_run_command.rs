//! `campaign/artifact-run-command.ts`: the command that runs the built artifact.

use sb_js::to_lower_case;

/// `{ command?, note? }`: exactly one of the two is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactRunCommand {
    pub command: Option<String>,
    pub note: Option<String>,
}

/// Read from the path's own shape, never from the host platform.
pub fn artifact_run_command(artifact_path: Option<&str>) -> ArtifactRunCommand {
    let command = |command: String| ArtifactRunCommand {
        command: Some(command),
        note: None,
    };
    let note = |note: &str| ArtifactRunCommand {
        command: None,
        note: Some(note.to_owned()),
    };
    let Some(path) = artifact_path.filter(|p| !p.is_empty()) else {
        return note("the build recorded no artifact path");
    };
    let lower = to_lower_case(path);
    if lower.ends_with(".app") {
        command(format!("open \"{path}\""))
    } else if lower.ends_with("index.html") {
        note("a WebGL build is not a command — it must be served over HTTP from its own folder")
    } else if lower.ends_with(".apk") {
        command(format!("adb install \"{path}\""))
    } else {
        command(format!("\"{path}\""))
    }
}

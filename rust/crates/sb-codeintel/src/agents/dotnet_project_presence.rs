//! `agents/dotnet-project-presence.ts`: whether there is anything for `dotnet build` to build.

/// Tools that cannot do anything without a solution or project file.
pub const DOTNET_PROJECT_TOOLS: [&str; 2] = ["dotnet_build", "dotnet_test"];

/// Whether the project root holds a solution or C# project file. An unreadable root does not.
pub fn has_dotnet_project_file(project_path: &str) -> bool {
    sb_js::dir::read_dir_sorted(project_path).is_ok_and(|entries| {
        entries
            .iter()
            .any(|e| e.name.ends_with(".sln") || e.name.ends_with(".csproj"))
    })
}

/// Per-run cache of [`has_dotnet_project_file`]. A true answer stays; a false one is asked
/// again, since Unity may generate a solution while the agent works.
pub struct DotnetProjectPresence {
    present: bool,
    project_path: String,
}

impl DotnetProjectPresence {
    pub fn new(project_path: impl Into<String>) -> Self {
        Self {
            present: false,
            project_path: project_path.into(),
        }
    }

    pub fn check(&mut self) -> bool {
        self.present = self.present || has_dotnet_project_file(&self.project_path);
        self.present
    }
}

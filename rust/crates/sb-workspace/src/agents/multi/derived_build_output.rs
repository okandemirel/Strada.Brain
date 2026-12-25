//! `agents/multi/derived-build-output.ts`: is this path compiler output, or work somebody
//! authored?

use sb_js::JsError;

use crate::re::{fixed, test};

fixed!(CONFIG_DIR, r"^(?:Debug|Release)$", "i");
fixed!(
    FRAMEWORK_DIR,
    r"^net(?:standard|coreapp)?[0-9][0-9.]*(?:-[a-z0-9.]+)?$",
    "i"
);
// Compilable source: a `.cs` directly in an `obj/` folder is the game's own file.
fixed!(AUTHORED_SOURCE, r"\.(?:cs|vb|fs)$", "i");
// The names .NET writes directly into `obj/`: restore output, not compile output.
fixed!(
    INTERMEDIATE_NAME,
    concat!(
        r"^(?:",
        r"project\.(?:assets\.json|nuget\.cache|packagespec\.json)",
        r"|.+\.(?:csproj|vbproj|fsproj)\.nuget\.dgspec\.json",
        r"|.+\.(?:csproj|vbproj|fsproj)\.(?:nuget\.g\.(?:props|targets)|CopyComplete|FileListAbsolute\.txt)",
        r"|.+\.(?:assets|AssemblyInfoInputs|CoreCompileInputs|GeneratedMSBuildEditorConfig)\.(?:cache|editorconfig)",
        r"|.+\.sourcelink\.json",
        r")$"
    ),
    "i"
);

/// Compiler output, at any depth. `rel` is project-relative, with either separator.
pub fn is_derived_build_output(rel: &str) -> Result<bool, JsError> {
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    for (i, part) in parts.iter().enumerate() {
        let next = parts.get(i + 1).copied().unwrap_or("");
        if *part != "bin" && *part != "obj" {
            continue;
        }
        if test(&CONFIG_DIR, next)? || test(&FRAMEWORK_DIR, next)? {
            return Ok(true);
        }
        if *part != "obj" || i + 2 != parts.len() {
            continue;
        }
        if test(&AUTHORED_SOURCE, next)? {
            continue;
        }
        if test(&INTERMEDIATE_NAME, next)? {
            return Ok(true);
        }
    }
    Ok(false)
}

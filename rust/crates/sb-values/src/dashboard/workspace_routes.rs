//! `detectLanguage` of `dashboard/workspace-routes.ts`.

use sb_js::path::extname;

const EXTENSION_LANGUAGE_MAP: [(&str, &str); 52] = [
    (".cs", "csharp"),
    (".ts", "typescript"),
    (".tsx", "typescriptreact"),
    (".js", "javascript"),
    (".jsx", "javascriptreact"),
    (".json", "json"),
    (".yaml", "yaml"),
    (".yml", "yaml"),
    (".xml", "xml"),
    (".html", "html"),
    (".css", "css"),
    (".scss", "scss"),
    (".less", "less"),
    (".md", "markdown"),
    (".py", "python"),
    (".rs", "rust"),
    (".go", "go"),
    (".java", "java"),
    (".kt", "kotlin"),
    (".swift", "swift"),
    (".c", "c"),
    (".cpp", "cpp"),
    (".h", "c"),
    (".hpp", "cpp"),
    (".sh", "shellscript"),
    (".bash", "shellscript"),
    (".zsh", "shellscript"),
    (".sql", "sql"),
    (".graphql", "graphql"),
    (".proto", "protobuf"),
    (".toml", "toml"),
    (".ini", "ini"),
    (".cfg", "ini"),
    (".shader", "hlsl"),
    (".hlsl", "hlsl"),
    (".glsl", "glsl"),
    (".cginc", "hlsl"),
    (".compute", "hlsl"),
    (".asmdef", "json"),
    (".asmref", "json"),
    (".unity", "yaml"),
    (".prefab", "yaml"),
    (".asset", "yaml"),
    (".mat", "yaml"),
    (".meta", "yaml"),
    (".txt", "plaintext"),
    (".log", "plaintext"),
    (".dockerfile", "dockerfile"),
    (".lua", "lua"),
    (".rb", "ruby"),
    (".php", "php"),
    (".r", "r"),
];

pub fn detect_language(file_path: &str) -> &'static str {
    let ext = extname(file_path).to_lowercase();
    EXTENSION_LANGUAGE_MAP
        .iter()
        .find(|(known, _)| *known == ext)
        .map_or("plaintext", |(_, language)| language)
}

//! The soul loader, over files made for the case.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_prompt::PromptError;
use sb_prompt::agents::soul::{SoulLoader, SoulLoaderOptions};
use sb_replay::TempDir;

use super::*;

/// Every string with the case's folders masked, the inner one first.
fn masked(value: &Value, root: &str, base: &str) -> Value {
    match value {
        Value::String(s) => {
            let mut text = s
                .to_string_lossy()
                .replace(root, "<root>")
                .replace(base, "<base>");
            // The recording writes what is under them with `/`, `path.join` as the system does.
            if cfg!(windows) && (text.contains("<root>") || text.contains("<base>")) {
                text = text.replace('\\', "/");
            }
            text.into()
        }
        Value::Array(items) => list(items.iter().map(|v| masked(v, root, base)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), masked(v, root, base)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

pub fn run(input: &Value) -> Result<Value, PromptError> {
    let dir = TempDir::new().unwrap();
    let base = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    let root = base.join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(base.join("outside.md"), "outside").unwrap();
    for dir in strings(at(input, "dirs")) {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in items(at(input, "files")) {
        let file = items(&file);
        let path = root.join(text_of(&file[0]));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text_of(&file[1])).unwrap();
    }
    for link in items(at(input, "links")) {
        let link = items(&link);
        let path = root.join(text_of(&link[0]));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        sb_log::node_fs::symlink(&text_of(&link[1]), path.to_str().unwrap()).unwrap();
    }
    let options = at(input, "options");
    let options = SoulLoaderOptions {
        soul_file: opt_text(at(options, "soulFile")),
        channel_overrides: at(options, "channelOverrides")
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.to_string_lossy(), text_of(v)))
                    .collect()
            })
            .unwrap_or_default(),
        watch_interval_ms: Some(3_600_000.0),
    };
    let ops: Vec<Vec<Value>> = items(at(input, "ops")).iter().map(items).collect();
    let root_text = root.to_str().unwrap().to_owned();
    let mut project = root_text.clone();
    if flag(at(input, "rootLink")) {
        let linked = base.join("linked");
        sb_log::node_fs::symlink("project", linked.to_str().unwrap()).unwrap();
        project = linked.to_str().unwrap().to_owned();
    }
    let mark = mark();
    let results = sb_rt::run(async move {
        let mut results = Vec::new();
        let loader = SoulLoader::new(&project, options);
        loader.clone().initialize().await?;
        for op in ops {
            let (name, body) = (text_of(&op[1]), op.get(2).map(js).unwrap_or_default());
            results.push(match text_of(&op[0]).as_str() {
                "content" => list(vec![
                    loader.get_content(Some(&name)).into(),
                    loader.get_content(None).into(),
                ]),
                "profile" => or_null(loader.clone().get_profile_content(name).await?),
                "save" => loader.clone().save_profile(name, body).await?.into(),
                "delete" => loader.clone().delete_profile(name).await?.into(),
                "custom" => loader.is_custom_profile(&name).into(),
                "profiles" => list(loader.get_profiles().into_iter().map(Into::into).collect()),
                "active" => loader.get_active_profile().into(),
                _ => Value::Object(
                    loader
                        .get_channel_overrides()
                        .into_iter()
                        .map(|(k, v)| (JsString::from(k.as_str()), Value::from(v.as_str())))
                        .collect::<Object>(),
                ),
            });
        }
        loader.shutdown();
        results.push(list(vec![
            loader.get_content(None).into(),
            list(loader.get_profiles().into_iter().map(Into::into).collect()),
        ]));
        Ok::<_, PromptError>(list(results))
    })
    .unwrap()?;
    let out = object([("results", results), ("logs", logs_since(&mark))]);
    Ok(masked(&out, &root_text, base.to_str().unwrap()))
}

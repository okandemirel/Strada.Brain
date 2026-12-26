//! `soul/soul-loader.test.ts`. The `switchProfile` cases keep what they assert of the live
//! methods; switching itself is not ported.

use std::path::PathBuf;
use std::rc::Rc;

use sb_prompt::agents::soul::{SoulLoader, SoulLoaderOptions};
use sb_replay::TempDir;

use crate::support;

struct Dir {
    path: PathBuf,
    _dir: TempDir,
}

impl Dir {
    fn new() -> Self {
        support::start_logger();
        let dir = TempDir::new().unwrap();
        Dir {
            path: PathBuf::from(dir.path()),
            _dir: dir,
        }
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.path.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn loader(&self, options: SoulLoaderOptions) -> Rc<SoulLoader> {
        SoulLoader::new(self.path.to_str().unwrap(), options)
    }
}

fn run<T: Clone + 'static>(work: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(work).unwrap()
}

/// A loader over `dir` that has read its files.
async fn ready(dir: &Dir, options: SoulLoaderOptions) -> Rc<SoulLoader> {
    let loader = dir.loader(options);
    loader.clone().initialize().await.unwrap();
    loader
}

fn loaded(dir: &Dir, options: SoulLoaderOptions) -> String {
    let loader = dir.loader(options);
    run(async move {
        loader.clone().initialize().await.unwrap();
        let content = loader.get_content(None);
        loader.shutdown();
        content
    })
}

fn overrides(channel: &str, file: &str) -> SoulLoaderOptions {
    SoulLoaderOptions {
        channel_overrides: vec![(channel.to_owned(), file.to_owned())],
        ..Default::default()
    }
}

fn soul_file(file: &str) -> SoulLoaderOptions {
    SoulLoaderOptions {
        soul_file: Some(file.to_owned()),
        ..Default::default()
    }
}

#[test]
fn loads_default_soul_md() {
    let dir = Dir::new();
    dir.write("soul.md", "# Identity\nI am a test agent");
    assert_eq!(
        loaded(&dir, Default::default()),
        "# Identity\nI am a test agent"
    );
}

#[test]
fn returns_empty_string_when_soul_md_missing() {
    let dir = Dir::new();
    assert_eq!(loaded(&dir, Default::default()), "");
}

#[test]
fn returns_channel_override_when_available() {
    let dir = Dir::new();
    dir.write("soul.md", "default personality");
    dir.write("soul-telegram.md", "telegram personality");
    let loader = dir.loader(overrides("telegram", "soul-telegram.md"));
    run(async move {
        loader.clone().initialize().await.unwrap();
        assert_eq!(loader.get_content(Some("telegram")), "telegram personality");
        assert_eq!(loader.get_content(Some("web")), "default personality");
        assert_eq!(loader.get_content(None), "default personality");
        loader.shutdown();
    });
}

#[test]
fn falls_back_to_default_when_channel_override_missing() {
    let dir = Dir::new();
    dir.write("soul.md", "default personality");
    let loader = dir.loader(overrides("discord", "soul-discord.md"));
    run(async move {
        loader.clone().initialize().await.unwrap();
        assert_eq!(loader.get_content(Some("discord")), "default personality");
        loader.shutdown();
    });
}

#[test]
fn supports_custom_soul_file_name() {
    let dir = Dir::new();
    dir.write("my-soul.md", "custom name");
    assert_eq!(loaded(&dir, soul_file("my-soul.md")), "custom name");
}

#[test]
fn shutdown_clears_cache_and_watchers() {
    let dir = Dir::new();
    dir.write("soul.md", "content");
    let loader = dir.loader(Default::default());
    run(async move {
        loader.clone().initialize().await.unwrap();
        assert_eq!(loader.get_content(None), "content");
        loader.shutdown();
        assert_eq!(loader.get_content(None), "");
    });
}

mod hot_reload {
    use super::*;

    fn atomic_save(dir: &std::path::Path, file: &str, content: &str) {
        let tmp = dir.join(format!(".{file}.tmp"));
        std::fs::write(&tmp, content).unwrap();
        std::fs::rename(tmp, dir.join(file)).unwrap();
    }

    /// `vi.waitFor`: up to three seconds.
    async fn wait_for(loader: &SoulLoader, channel: Option<&str>, expected: &str) {
        for _ in 0..150 {
            if loader.get_content(channel) == expected {
                return;
            }
            sb_rt::sleep(20.0).await;
        }
        assert_eq!(loader.get_content(channel), expected);
    }

    fn fast(mut options: SoulLoaderOptions) -> SoulLoaderOptions {
        options.watch_interval_ms = Some(50.0);
        options
    }

    #[test]
    fn keeps_reloading_soul_md_after_the_first_atomic_save() {
        let dir = Dir::new();
        dir.write("soul.md", "v0");
        let path = dir.path.clone();
        let loader = dir.loader(fast(Default::default()));
        run(async move {
            loader.clone().initialize().await.unwrap();
            assert_eq!(loader.get_content(None), "v0");
            atomic_save(&path, "soul.md", "v1");
            wait_for(&loader, None, "v1").await;
            atomic_save(&path, "soul.md", "v2");
            wait_for(&loader, None, "v2").await;
            std::fs::write(path.join("soul.md"), "v3").unwrap();
            wait_for(&loader, None, "v3").await;
            loader.shutdown();
        });
    }

    #[test]
    fn keeps_reloading_a_channel_override_after_the_first_atomic_save() {
        let dir = Dir::new();
        dir.write("soul.md", "default");
        dir.write("soul-telegram.md", "t0");
        let path = dir.path.clone();
        let loader = dir.loader(fast(overrides("telegram", "soul-telegram.md")));
        run(async move {
            loader.clone().initialize().await.unwrap();
            atomic_save(&path, "soul-telegram.md", "t1");
            wait_for(&loader, Some("telegram"), "t1").await;
            atomic_save(&path, "soul-telegram.md", "t2");
            wait_for(&loader, Some("telegram"), "t2").await;
            loader.shutdown();
        });
    }

    #[test]
    fn stops_reloading_after_shutdown() {
        let dir = Dir::new();
        dir.write("soul.md", "v0");
        let path = dir.path.clone();
        let loader = dir.loader(fast(Default::default()));
        run(async move {
            loader.clone().initialize().await.unwrap();
            loader.shutdown();
            atomic_save(&path, "soul.md", "v1");
            sb_rt::sleep(500.0).await;
            assert_eq!(loader.get_content(None), "");
        });
    }
}

mod path_traversal_protection {
    use super::*;

    #[test]
    fn rejects_absolute_path() {
        let dir = Dir::new();
        assert_eq!(loaded(&dir, soul_file("/etc/passwd")), "");
    }

    #[test]
    fn rejects_dot_dot_traversal() {
        let dir = Dir::new();
        assert_eq!(loaded(&dir, soul_file("../../etc/passwd")), "");
    }

    #[test]
    fn rejects_dot_dot_in_channel_override() {
        let dir = Dir::new();
        dir.write("soul.md", "default");
        let loader = dir.loader(overrides("telegram", "../../../etc/passwd"));
        run(async move {
            loader.clone().initialize().await.unwrap();
            assert_eq!(loader.get_content(Some("telegram")), "default");
            loader.shutdown();
        });
    }
}

mod switch_profile {
    use super::*;

    fn with_profile(name: &str, content: &str) {
        let dir = Dir::new();
        dir.write("soul.md", "default personality");
        dir.write(&format!("profiles/{name}.md"), content);
        let (name, content) = (name.to_owned(), content.to_owned());
        run(async move {
            let loader = ready(&dir, Default::default()).await;
            assert_eq!(loader.get_content(None), "default personality");
            assert_eq!(loader.get_active_profile(), "default");
            let read = loader.clone().get_profile_content(name).await.unwrap();
            assert_eq!(read, Some(content));
            assert_eq!(loader.get_content(None), "default personality");
            loader.shutdown();
        });
    }

    #[test]
    fn switches_to_a_profile_from_profiles_directory_without_mutating_default() {
        with_profile("casual", "casual personality");
    }

    #[test]
    fn switches_back_to_default_profile() {
        with_profile("formal", "formal personality");
    }

    #[test]
    fn returns_false_for_non_existent_profile() {
        let dir = Dir::new();
        dir.write("soul.md", "default personality");
        run(async move {
            let loader = ready(&dir, Default::default()).await;
            let read = loader.clone().get_profile_content("nonexistent".to_owned());
            assert_eq!(read.await.unwrap(), None);
            assert_eq!(loader.get_active_profile(), "default");
            assert_eq!(loader.get_content(None), "default personality");
            loader.shutdown();
        });
    }
}

mod get_profile_content {
    use super::*;

    fn read(files: &[(&str, String)], name: &str) -> Option<String> {
        let dir = Dir::new();
        for (file, content) in files {
            dir.write(file, content);
        }
        let name = name.to_owned();
        run(async move {
            let loader = ready(&dir, Default::default()).await;
            let read = loader.clone().get_profile_content(name).await.unwrap();
            loader.shutdown();
            read
        })
    }

    fn default_file() -> (&'static str, String) {
        ("soul.md", "default personality".to_owned())
    }

    #[test]
    fn returns_profile_content_without_mutating_default_cache() {
        let dir = Dir::new();
        dir.write("soul.md", "default personality");
        dir.write("profiles/casual.md", "casual personality");
        run(async move {
            let loader = ready(&dir, Default::default()).await;
            let before = loader.get_content(None);
            let read = loader.clone().get_profile_content("casual".to_owned());
            assert_eq!(read.await.unwrap().as_deref(), Some("casual personality"));
            assert_eq!(loader.get_content(None), before);
            assert_eq!(loader.get_content(None), "default personality");
            loader.shutdown();
        });
    }

    #[test]
    fn returns_null_for_nonexistent_profile() {
        assert_eq!(read(&[default_file()], "nonexistent"), None);
    }

    #[test]
    fn rejects_invalid_profile_names_path_traversal() {
        for name in [
            "../../../etc/passwd",
            "foo/../bar",
            "foo/bar",
            "has spaces",
            "has.dots",
        ] {
            assert_eq!(read(&[default_file()], name), None, "{name}");
        }
    }

    #[test]
    fn returns_default_cache_content_for_default_profile_name() {
        assert_eq!(
            read(&[default_file()], "default").as_deref(),
            Some("default personality")
        );
    }

    #[test]
    fn returns_null_when_default_profile_requested_but_cache_is_empty() {
        let dir = Dir::new();
        let loader = dir.loader(Default::default());
        let read = run(async move { loader.get_profile_content("default".to_owned()).await });
        assert_eq!(read.unwrap(), None);
    }

    #[test]
    fn rejects_profile_files_exceeding_size_limit() {
        let files = [default_file(), ("profiles/huge.md", "x".repeat(11 * 1024))];
        assert_eq!(read(&files, "huge"), None);
    }
}

mod file_size_limit {
    use super::*;

    #[test]
    fn rejects_files_exceeding_10kb() {
        let dir = Dir::new();
        dir.write("soul.md", &"x".repeat(11 * 1024));
        assert_eq!(loaded(&dir, Default::default()), "");
    }

    #[test]
    fn accepts_files_at_exactly_10kb() {
        let dir = Dir::new();
        let content = "x".repeat(10 * 1024);
        dir.write("soul.md", &content);
        assert_eq!(loaded(&dir, Default::default()), content);
    }
}

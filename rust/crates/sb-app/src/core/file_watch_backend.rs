//! The product's `FileWatchBackend` of the daemon's file-watch trigger, over the native watcher.

use std::rc::Rc;

use sb_daemon::daemon::triggers::file_watch_trigger::{
    EventSink, FileWatch, FileWatchBackend, WatchEvent, WatchOptions,
};
use sb_retrieval::vault::watcher::{self as native, NativeBackend, WatchBackend};
use sb_rt::Task;

/// `chokidar.watch` for the trigger.
#[derive(Default)]
pub struct NativeFileWatchBackend;

struct Handle(Rc<dyn native::WatchHandle>);

impl FileWatch for Handle {
    fn close(&self) -> Task<()> {
        self.0.close()
    }
}

fn resolve(path: &str) -> String {
    sb_js::path::resolve(&[path], || {
        std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// What `depth: 0` leaves out: every directory below the root, and everything inside one.
fn below_the_root(root: &str, path: &str, is_file: Option<bool>) -> bool {
    let path = resolve(path);
    match path.strip_prefix(root) {
        None => false,
        Some(rest) => {
            let rest = rest.trim_start_matches(std::path::MAIN_SEPARATOR);
            !rest.is_empty() && (rest.contains(std::path::MAIN_SEPARATOR) || is_file == Some(false))
        }
    }
}

impl FileWatchBackend for NativeFileWatchBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        let WatchOptions { ignored, depth } = options;
        let base = resolve(root);
        let shallow = depth == Some(0);
        let watching = NativeBackend::new().watch(
            root,
            native::WatchOptions {
                use_polling: false,
                interval: None,
                ignored: Rc::new(move |path, is_file| {
                    ignored(path) || (shallow && below_the_root(&base, path, is_file))
                }),
            },
            Rc::new(move |event| {
                sink(match event {
                    native::WatchEvent::Add(path) => WatchEvent::Add(path),
                    native::WatchEvent::Change(path) => WatchEvent::Change(path),
                    native::WatchEvent::Unlink(path) => WatchEvent::Unlink(path),
                    native::WatchEvent::Error { message, .. } => WatchEvent::Error(message),
                    native::WatchEvent::Ready => WatchEvent::Ready,
                });
            }),
        );
        Rc::new(Handle(watching))
    }
}

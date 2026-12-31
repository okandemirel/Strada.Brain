//! The product's `FileWatchBackend` of the daemon's file-watch trigger, over the native watcher.

use std::rc::Rc;

use sb_daemon::daemon::triggers::file_watch_trigger::{
    EventSink, FileWatch, FileWatchBackend, WatchEvent, WatchOptions,
};
use sb_retrieval::vault::watcher::{self as native, NativeBackend, WatchBackend};
use sb_rt::Task;

/// `chokidar`'s own `interval`, which counts when `CHOKIDAR_USEPOLLING` asks for polling. Binary
/// paths keep its `binaryInterval`, which [`NativeBackend::following`] has.
const POLL_MS: f64 = 100.0;

/// `chokidar.watch` for the trigger, whose options leave `followSymlinks` at its default.
#[derive(Default)]
pub struct NativeFileWatchBackend;

struct Handle(Rc<dyn native::WatchHandle>);

impl FileWatch for Handle {
    fn close(&self) -> Task<()> {
        self.0.close()
    }
}

impl FileWatchBackend for NativeFileWatchBackend {
    fn watch(&self, root: &str, options: WatchOptions, sink: EventSink) -> Rc<dyn FileWatch> {
        let WatchOptions { ignored, depth } = options;
        let watching = NativeBackend::following(depth == Some(0)).watch(
            root,
            native::WatchOptions {
                use_polling: false,
                interval: Some(POLL_MS),
                ignored: Rc::new(move |path, _| ignored(path)),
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

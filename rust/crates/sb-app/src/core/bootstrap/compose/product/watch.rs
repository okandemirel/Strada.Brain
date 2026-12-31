//! `chokidar.watch` for the framework sync, over the native watcher.

use std::cell::RefCell;
use std::rc::Rc;

use sb_codeintel::intelligence::framework::framework_sync_pipeline::{
    PackageWatcher, WatchFactory,
};
use sb_retrieval::vault::watcher::{self as native, NativeBackend, WatchBackend};
use sb_rt::{Task, start};

/// `chokidar`'s own `interval`, which counts when `CHOKIDAR_USEPOLLING` asks for polling.
const POLL_MS: f64 = 100.0;

type Listeners = Rc<RefCell<Vec<(String, Rc<dyn Fn(&str)>)>>>;

struct Watching {
    listeners: Listeners,
    handles: Vec<Rc<dyn native::WatchHandle>>,
}

impl PackageWatcher for Watching {
    fn on(&self, event: &str, listener: Rc<dyn Fn(&str)>) {
        self.listeners
            .borrow_mut()
            .push((event.to_owned(), listener));
    }

    fn close(&self) -> Task<()> {
        self.listeners.borrow_mut().clear();
        let closing: Vec<_> = self.handles.iter().map(|handle| handle.close()).collect();
        start(async move {
            for closed in closing {
                closed.await;
            }
        })
    }
}

/// The framework sync asks for `persistent` and `ignoreInitial`, which the native watcher does
/// for every caller.
#[derive(Default)]
pub struct ProductWatchFactory;

impl WatchFactory for ProductWatchFactory {
    fn watch(
        &self,
        paths: &[String],
        ignored: fn(&str) -> bool,
        _persistent: bool,
        _ignore_initial: bool,
    ) -> Rc<dyn PackageWatcher> {
        let listeners = Listeners::default();
        let handles = paths
            .iter()
            .map(|root| {
                let heard = listeners.clone();
                NativeBackend::following(false).watch(
                    root,
                    native::WatchOptions {
                        use_polling: false,
                        interval: Some(POLL_MS),
                        ignored: Rc::new(move |path, _| ignored(path)),
                    },
                    Rc::new(move |event| {
                        let (name, path) = match event {
                            native::WatchEvent::Add(path) => ("add", path),
                            native::WatchEvent::Change(path) => ("change", path),
                            native::WatchEvent::Unlink(path) => ("unlink", path),
                            native::WatchEvent::Error { .. } | native::WatchEvent::Ready => return,
                        };
                        let listening = heard.borrow().clone();
                        for (on, listener) in listening {
                            if on == name {
                                listener(&path);
                            }
                        }
                    }),
                )
            })
            .collect();
        Rc::new(Watching { listeners, handles })
    }
}

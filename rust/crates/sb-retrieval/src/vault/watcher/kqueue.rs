//! macOS: one `kqueue` watch per tracked directory and file, as `fs.watch` holds them, with the
//! part of `notify`'s interface the backend uses. A notice names the watched object itself and
//! comes when it happens, also a file created right after the watch was set.
//!
//! `notify`'s own `kqueue` backend hands every watch to the kernel again for each one it adds,
//! which a tree of many files cannot afford.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex, Once, PoisonError};

use nix::errno::Errno;
use nix::sys::event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue};
use nix::sys::resource::{Resource, getrlimit, setrlimit};
use notify::event::ModifyKind;
use notify::{Error, Event, EventKind, RecursiveMode, Result};

/// The identifier of the notice that ends the thread.
const CLOSE: usize = 0;

/// The watch number the system hands back, to the path that was watched.
type Names = Arc<Mutex<HashMap<isize, String>>>;

struct Watch {
    number: isize,
    /// Device and inode: another file under the same name needs a watch of its own.
    object: (u64, u64),
    /// Closing it ends the watch.
    _open: File,
}

pub(super) struct KqueueWatcher {
    queue: Arc<Kqueue>,
    names: Names,
    watches: HashMap<String, Watch>,
    last: isize,
}

fn failure(errno: Errno) -> Error {
    Error::io(errno.into())
}

/// Each watch holds a descriptor. A process starts with room for 256, and Node raises that to
/// what the system allows.
fn raise_descriptor_limit() {
    static RAISED: Once = Once::new();
    RAISED.call_once(|| {
        let Ok((soft, hard)) = getrlimit(Resource::RLIMIT_NOFILE) else {
            return;
        };
        // The system refuses a number above its own limit per process, which `hard` can exceed.
        for wanted in [1 << 20, 245_760, 122_880, 61_440, 24_576, 10_240] {
            let wanted = hard.min(wanted);
            if wanted <= soft || setrlimit(Resource::RLIMIT_NOFILE, wanted, hard).is_ok() {
                return;
            }
        }
    });
}

fn change(queue: &Kqueue, event: KEvent) -> Result<()> {
    queue.kevent(&[event], &mut [], None).map_err(failure)?;
    Ok(())
}

fn close_notice(flags: EvFlags, fflags: FilterFlag) -> KEvent {
    KEvent::new(CLOSE, EventFilter::EVFILT_USER, flags, fflags, 0, 0)
}

impl KqueueWatcher {
    pub(super) fn new(handler: impl Fn(Result<Event>) + Send + 'static) -> Result<Self> {
        raise_descriptor_limit();
        let queue = Arc::new(Kqueue::new().map_err(failure)?);
        change(&queue, close_notice(EvFlags::EV_ADD, FilterFlag::empty()))?;
        let names = Names::default();
        let (waiting, known) = (queue.clone(), names.clone());
        std::thread::Builder::new()
            .name("vault-kqueue".to_owned())
            .spawn(move || {
                let mut events = [close_notice(EvFlags::empty(), FilterFlag::empty()); 64];
                loop {
                    let count = match waiting.kevent(&[], &mut events, None) {
                        Ok(count) => count,
                        Err(Errno::EINTR) => continue,
                        Err(errno) => return handler(Err(failure(errno))),
                    };
                    for event in events.iter().take(count) {
                        if event.filter() == Ok(EventFilter::EVFILT_USER) {
                            return;
                        }
                        let known = known.lock().unwrap_or_else(PoisonError::into_inner);
                        let Some(path) = known.get(&event.udata()).cloned() else {
                            continue;
                        };
                        drop(known);
                        let kind = EventKind::Modify(ModifyKind::Any);
                        handler(Ok(Event::new(kind).add_path(path.into())));
                    }
                }
            })
            .map_err(Error::io)?;
        Ok(KqueueWatcher {
            queue,
            names,
            watches: HashMap::new(),
            last: 0,
        })
    }

    /// Watches what the path names now. Nothing changes when that is watched already.
    pub(super) fn watch(&mut self, path: &Path, _: RecursiveMode) -> Result<()> {
        let metadata = std::fs::metadata(path).map_err(Error::io)?;
        // Opening anything else, such as a pipe, can wait for good.
        if !metadata.is_file() && !metadata.is_dir() {
            return Ok(());
        }
        let name = path.to_string_lossy().into_owned();
        let object = (metadata.dev(), metadata.ino());
        if self.watches.get(&name).is_some_and(|w| w.object == object) {
            return Ok(());
        }
        let _ = self.unwatch(path);
        let open = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EVTONLY)
            .open(path)
            .map_err(Error::io)?;
        self.last += 1;
        let number = self.last;
        self.names
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(number, name.clone());
        let flags = FilterFlag::NOTE_DELETE
            | FilterFlag::NOTE_WRITE
            | FilterFlag::NOTE_EXTEND
            | FilterFlag::NOTE_ATTRIB
            | FilterFlag::NOTE_LINK
            | FilterFlag::NOTE_RENAME
            | FilterFlag::NOTE_REVOKE;
        let event = KEvent::new(
            open.as_raw_fd() as usize,
            EventFilter::EVFILT_VNODE,
            EvFlags::EV_ADD | EvFlags::EV_CLEAR,
            flags,
            0,
            number,
        );
        change(&self.queue, event)?;
        let watch = Watch {
            number,
            object,
            _open: open,
        };
        self.watches.insert(name, watch);
        Ok(())
    }

    pub(super) fn unwatch(&mut self, path: &Path) -> Result<()> {
        if let Some(watch) = self.watches.remove(&*path.to_string_lossy()) {
            self.names
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&watch.number);
        }
        Ok(())
    }
}

impl Drop for KqueueWatcher {
    fn drop(&mut self) {
        let trigger = close_notice(EvFlags::empty(), FilterFlag::NOTE_TRIGGER);
        let _ = change(&self.queue, trigger);
    }
}

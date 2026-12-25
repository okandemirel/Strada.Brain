//! `agents/providers/chat-scope.ts`: which chat a provider call serves, for a provider that
//! routes on it (OpenCode's `x-opencode-session`).

use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

use sb_rt::{ambient_of, ambient_scope};
use sha2::{Digest, Sha256};

/// The chat of the running chain.
struct CurrentChat(String);

/// Runs `run` with `chat_id` as the chat of every provider call it makes, what it starts
/// included.
pub fn with_chat_scope<R>(chat_id: &str, run: impl FnOnce() -> R) -> R {
    ambient_scope(CurrentChat(chat_id.to_owned()), run)
}

/// The chat the running provider call serves, or `None` outside one.
pub fn current_chat_id() -> Option<String> {
    ambient_of::<CurrentChat>()
        .map(|chat| chat.0.clone())
        .filter(|chat| !chat.is_empty())
}

/// A provider session id for a chat: the same on every call and after a restart, different for
/// every chat, and not the chat id itself. Shaped like a UUID.
pub fn chat_session_id(chat_id: &str) -> String {
    let digest = Sha256::digest(format!("strada-provider-session\u{0}{chat_id}").as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    let mut out = String::new();
    for (i, c) in hex.chars().enumerate() {
        if matches!(i, 8 | 12 | 16 | 20) {
            out.push('-');
        }
        out.push(c);
    }
    out
}

/// A context that names its chat.
pub trait ChatContext {
    fn chat_id(&self) -> &str;
}

/// The stores of one chain, the innermost first: each storage finds its own.
struct Stored<T> {
    storage: u64,
    context: Rc<T>,
    outer: Option<Rc<Stored<T>>>,
}

/// The ambient value: the head of the list.
struct Stores<T>(Rc<Stored<T>>);

thread_local! {
    static LAST_STORAGE: Cell<u64> = const { Cell::new(0) };
}

/// The orchestrator's task-context storage, which also names the context's chat to the
/// providers.
pub struct ChatScopedStorage<T> {
    id: u64,
    context: PhantomData<T>,
}

impl<T: ChatContext + 'static> Default for ChatScopedStorage<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ChatContext + 'static> ChatScopedStorage<T> {
    pub fn new() -> Self {
        let id = LAST_STORAGE.get() + 1;
        LAST_STORAGE.set(id);
        Self {
            id,
            context: PhantomData,
        }
    }

    pub fn run<R>(&self, context: T, run: impl FnOnce() -> R) -> R {
        let context = Rc::new(context);
        let stores = Stores(Rc::new(Stored {
            storage: self.id,
            context: context.clone(),
            outer: ambient_of::<Stores<T>>().map(|held| held.0.clone()),
        }));
        ambient_scope(stores, || with_chat_scope(context.chat_id(), run))
    }

    pub fn get_store(&self) -> Option<Rc<T>> {
        let mut at = ambient_of::<Stores<T>>().map(|held| held.0.clone());
        while let Some(stored) = at {
            if stored.storage == self.id {
                return Some(stored.context.clone());
            }
            at = stored.outer.clone();
        }
        None
    }
}

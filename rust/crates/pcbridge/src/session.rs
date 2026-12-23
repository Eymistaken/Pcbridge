//! Which MCP session is this call for?
//!
//! One daemon serves many clients, and some things belong to one of them: the
//! short ids of the last `ui_dump`, the desktop gate's rate window, how a
//! screenshot is delivered and which environment a started program gets. A
//! tool runs on one thread, so the session is that thread's.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// What a client may hand to the agents and shells started for it. Never
/// CLAUDE* or MCP_*: they change how a started `claude` behaves
/// (CLAUDE_CODE_EFFORT_LEVEL silently wins over --effort).
#[must_use]
pub fn allowed_variable(name: &str) -> bool {
    const PLAIN: [&str; 6] = ["PATH", "SSH_AUTH_SOCK", "LANG", "LANGUAGE", "PWD", "TERM"];
    const PROXY: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY"];
    PLAIN.contains(&name)
        || name.starts_with("LC_")
        || PROXY
            .iter()
            .any(|proxy| *proxy == name || proxy.to_lowercase() == name)
}

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub key: String,
    /// How tools behave: `stdio` for a client on this computer, or `http`.
    pub transport: String,
    /// The name the client gave, for example `claude-code`.
    pub client: String,
    pub pid: Option<i32>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Session>>> = const { RefCell::new(None) };
}

/// Puts the session before this one back.
pub struct Entered(Option<Arc<Session>>);

impl Drop for Entered {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// Until the result is dropped, this thread works for `session`.
#[must_use]
pub fn enter(session: Arc<Session>) -> Entered {
    Entered(CURRENT.replace(Some(session)))
}

#[must_use]
pub fn current() -> Option<Arc<Session>> {
    CURRENT.with_borrow(Clone::clone)
}

/// The session's key; `process` outside of any.
#[must_use]
pub fn key() -> String {
    current().map_or_else(|| "process".into(), |session| session.key.clone())
}

#[must_use]
pub fn transport(default: &str) -> String {
    current().map_or_else(|| default.into(), |session| session.transport.clone())
}

#[must_use]
pub fn client_name() -> Option<String> {
    current()
        .map(|session| session.client.clone())
        .filter(|name| !name.is_empty())
}

/// The environment of a program started for this session. Of PATH the client's
/// part comes first: it has the version of a program that the user expects.
#[must_use]
pub fn job_env() -> BTreeMap<String, String> {
    let mut out = current()
        .map(|session| session.env.clone())
        .unwrap_or_default();
    if let Some(path) = out.remove("PATH").filter(|path| !path.is_empty()) {
        let own = env::var("PATH").unwrap_or_default();
        let mut parts: Vec<&str> = path.split(':').filter(|part| !part.is_empty()).collect();
        for part in own.split(':').filter(|part| !part.is_empty()) {
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        out.insert("PATH".into(), parts.join(":"));
    }
    out
}

trait Forget: Send + Sync {
    fn forget(&self, session: &str);
}

static MAPS: Mutex<Vec<Weak<dyn Forget>>> = Mutex::new(Vec::new());

/// Something each session has one of. A session over HTTP never says that it
/// ended, so the ones used longest ago are forgotten beyond `limit`.
pub struct PerSession<T> {
    /// The one used last at the end.
    entries: Mutex<Vec<(String, T)>>,
    limit: usize,
}

impl<T: Send + 'static> PerSession<T> {
    #[must_use]
    pub fn new(limit: usize) -> Arc<Self> {
        let map = Arc::new(Self {
            entries: Mutex::default(),
            limit,
        });
        let weak: Weak<Self> = Arc::downgrade(&map);
        let mut maps = MAPS.lock().unwrap_or_else(PoisonError::into_inner);
        maps.retain(|map| map.strong_count() > 0);
        maps.push(weak);
        map
    }

    /// Works on this session's value, made by `new` when there is none.
    pub fn with<R>(&self, new: impl FnOnce() -> T, work: impl FnOnce(&mut T) -> R) -> R {
        self.with_key(&key(), new, work)
    }

    pub fn with_key<R>(
        &self,
        session: &str,
        new: impl FnOnce() -> T,
        work: impl FnOnce(&mut T) -> R,
    ) -> R {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let at = entries.iter().position(|(key, _)| key == session);
        let mut entry = at.map_or_else(|| (session.to_owned(), new()), |at| entries.remove(at));
        let result = work(&mut entry.1);
        entries.push(entry);
        let over = entries.len().saturating_sub(self.limit);
        entries.drain(..over);
        result
    }

    /// This session's value, when it has one.
    #[must_use]
    pub fn get(&self) -> Option<T>
    where
        T: Clone,
    {
        self.get_key(&key())
    }

    #[must_use]
    pub fn get_key(&self, session: &str) -> Option<T>
    where
        T: Clone,
    {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let at = entries.iter().position(|(key, _)| key == session)?;
        let entry = entries.remove(at);
        let value = entry.1.clone();
        entries.push(entry);
        Some(value)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Send> Forget for PerSession<T> {
    fn forget(&self, session: &str) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|(key, _)| key != session);
    }
}

/// The client is gone: nothing of its session is kept.
pub fn ended(session: &str) {
    let maps = MAPS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for map in maps.iter().filter_map(Weak::upgrade) {
        map.forget(session);
    }
}

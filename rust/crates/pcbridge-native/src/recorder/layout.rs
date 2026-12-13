//! Ends the screen history and a running recording on any display layout
//! change, the moment Mutter announces it.
//!
//! Both store changed boxes on the global canvas, converted with the monitors
//! they started with. Comparing the topology at each read (V1) misses a layout
//! that changes and changes back between two reads, such as GNOME's "Keep
//! changes?" revert: the frames from the layout in between would keep the
//! original monitors' boxes, and a crop by them would cut the wrong part of the
//! picture. And a recording is read only after it ended, so for it nothing was
//! compared at all while it ran (a monitor that only moves never changes the
//! frame size).
//!
//! So every `MonitorsChanged` ends them. The alternative, Mutter's config
//! serial in the topology id, was not taken: the Python host builds the same
//! id from its own table (`monitors.topology_id`), with no serial, on every
//! desktop; the id would have to change on both sides and on every backend for
//! one GNOME signal. Ending on the signal changes nothing else, and a history
//! that ended is opened again by the host at its next admitted call.
//!
//! The count of changes is the other half: a change that lands while a history
//! or recording is being started finds nothing running yet, so the dispatcher
//! reads `changes()` before it checks the layout and again after the start, and
//! ends what it started when the two differ.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How often the watching thread looks whether it should stop.
const POLL: Duration = Duration::from_millis(250);

type Listener = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    changes: AtomicU64,
    listeners: Mutex<Vec<Listener>>,
}

impl Shared {
    fn notify(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
        let listeners = self
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for listener in listeners.iter() {
            listener();
        }
    }
}

/// Counts layout changes and tells whoever registered.
pub struct LayoutWatch {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for LayoutWatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LayoutWatch")
            .field("changes", &self.changes())
            .field("watching", &self.thread.is_some())
            .finish_non_exhaustive()
    }
}

impl LayoutWatch {
    /// A watch that only counts what `notify` tells it: the test mode, where
    /// `test.layout_changed` stands for the signal.
    #[must_use]
    pub fn manual() -> Self {
        Self {
            shared: Arc::new(Shared::default()),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    /// A watch on Mutter's `MonitorsChanged`, on a connection of its own. The
    /// subscription is made before this returns, so no change after it is
    /// missed.
    pub fn mutter() -> Result<Self, zbus::Error> {
        use futures_lite::{StreamExt, future};

        let connection = zbus::block_on(zbus::connection::Builder::session()?.build())?;
        let proxy = zbus::block_on(zbus::Proxy::new(
            &connection,
            "org.gnome.Mutter.DisplayConfig",
            "/org/gnome/Mutter/DisplayConfig",
            "org.gnome.Mutter.DisplayConfig",
        ))?;
        let mut signals = zbus::block_on(proxy.receive_signal("MonitorsChanged"))?;
        let shared = Arc::new(Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_shared, thread_stop) = (Arc::clone(&shared), Arc::clone(&stop));
        let thread = thread::Builder::new()
            .name("pcbridge-layout-watch".to_owned())
            .spawn(move || {
                // Kept alive with the stream it feeds.
                let _connection = connection;
                while !thread_stop.load(Ordering::Acquire) {
                    let woke = zbus::block_on(future::or(
                        async { Some(signals.next().await.is_some()) },
                        async {
                            async_io::Timer::after(POLL).await;
                            None
                        },
                    ));
                    match woke {
                        Some(true) => thread_shared.notify(),
                        // The bus went away: the layout can no longer be
                        // known, so what depends on it ends.
                        Some(false) => {
                            thread_shared.notify();
                            break;
                        }
                        None => {}
                    }
                }
            })
            .map_err(|error| zbus::Error::Failure(error.to_string()))?;
        Ok(Self {
            shared,
            stop,
            thread: Some(thread),
        })
    }

    /// How many changes were seen since the watch began.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    /// A change: count it and tell every listener, on the caller's thread.
    pub fn notify(&self) {
        self.shared.notify();
    }

    /// Called on every change from the watching thread. It must not wait
    /// long: the next change waits behind it.
    pub fn register(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.shared
            .listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(listener));
    }
}

impl Drop for LayoutWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_counted_and_every_listener_hears_it() {
        let watch = LayoutWatch::manual();
        let heard = Arc::new(AtomicU64::new(0));
        for _ in 0..2 {
            let heard = Arc::clone(&heard);
            watch.register(move || {
                heard.fetch_add(1, Ordering::SeqCst);
            });
        }
        assert_eq!(watch.changes(), 0);
        watch.notify();
        watch.notify();
        assert_eq!(watch.changes(), 2);
        assert_eq!(heard.load(Ordering::SeqCst), 4);
    }
}

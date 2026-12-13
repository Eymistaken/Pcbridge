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

    /// A watch that reads the layout id every `interval` while `active` is
    /// above 0: the desktops without a layout signal pcbridge listens to
    /// (KDE Plasma, Hyprland, X11), where the history and recordings are
    /// polled (`platform::linux::polled`). Their sources count their running
    /// threads in `active`, so an idle helper reads nothing.
    ///
    /// A layout that changes and changes back within one interval is missed;
    /// a recording still ends on the new frame size such a change brings.
    /// A layout that cannot be read counts as a change: what depends on it
    /// ends, as on GNOME when the bus goes away.
    pub fn polling(
        read: impl Fn() -> Option<String> + Send + 'static,
        active: Arc<std::sync::atomic::AtomicUsize>,
        interval: Duration,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_shared, thread_stop) = (Arc::clone(&shared), Arc::clone(&stop));
        let thread = thread::Builder::new()
            .name("pcbridge-layout-poll".to_owned())
            .spawn(move || {
                let mut known: Option<Option<String>> = None;
                let mut waited = Duration::ZERO;
                while !thread_stop.load(Ordering::Acquire) {
                    thread::sleep(POLL.min(interval));
                    waited += POLL.min(interval);
                    if waited < interval {
                        continue;
                    }
                    waited = Duration::ZERO;
                    if active.load(Ordering::Acquire) == 0 {
                        // Nothing runs: the next start is checked against
                        // the layout the host names, so start afresh then.
                        known = None;
                        continue;
                    }
                    let now = read();
                    match &known {
                        None => known = Some(now),
                        Some(before) if *before != now || now.is_none() => {
                            known = Some(now);
                            thread_shared.notify();
                        }
                        Some(_) => {}
                    }
                }
            })?;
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

    #[test]
    fn a_polled_layout_is_read_only_while_something_runs() {
        use std::sync::atomic::AtomicUsize;
        let layout = Arc::new(Mutex::new(Some("a".to_owned())));
        let reads = Arc::new(AtomicU64::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let (read_layout, read_count) = (Arc::clone(&layout), Arc::clone(&reads));
        let watch = LayoutWatch::polling(
            move || {
                read_count.fetch_add(1, Ordering::SeqCst);
                read_layout.lock().unwrap().clone()
            },
            Arc::clone(&active),
            Duration::from_millis(10),
        )
        .expect("the thread starts");
        thread::sleep(Duration::from_millis(80));
        assert_eq!(reads.load(Ordering::SeqCst), 0, "read while idle");
        active.store(1, Ordering::SeqCst);
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !done() {
                assert!(std::time::Instant::now() < deadline, "timed out");
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&|| reads.load(Ordering::SeqCst) >= 3);
        assert_eq!(watch.changes(), 0);
        *layout.lock().unwrap() = Some("b".to_owned());
        wait(&|| watch.changes() == 1);
        // Unreadable counts as a change, every time it is read so.
        *layout.lock().unwrap() = None;
        wait(&|| watch.changes() >= 3);
    }
}

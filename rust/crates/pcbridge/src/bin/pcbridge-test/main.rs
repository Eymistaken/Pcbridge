//! The door the Python tests come in through. Never installed.
//!
//! One JSON object a line. In: `{"id": 7, "call": "hashing.hash_token", "args":
//! [...]}`, with `env` when the tests changed their environment. Out: `{"id": 7,
//! "ok": ...}` or `{"id": 7, "error": "..."}`. In between it may ask back, for a
//! clock or a program that a test put in the place of the real one: `{"id": 7,
//! "ask": 3, "number": 1, "args": [...]}`, answered with `{"number": 1, "answer":
//! ...}` or `{"number": 1, "raised": ...}`. `seams` names the functions that a
//! test replaced at this moment (`pcbridge::seam`). Each call has its own thread,
//! so tests can make several at once. `tests/facade` is the other half.

mod core;
mod daemon;
mod files;
mod gate;
mod native;
mod parts;
mod screen;
mod system;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use pcbridge::seam::{HOOK, Raised};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What lives between two calls, by its number.
#[derive(Default)]
struct Objects {
    last: AtomicU64,
    all: Mutex<HashMap<u64, Arc<dyn Any + Send + Sync>>>,
}

impl Objects {
    fn keep<T: Any + Send + Sync>(&self, object: T) -> Json {
        let number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        held(&self.all).insert(number, Arc::new(object));
        number.into()
    }

    fn get<T: Any + Send + Sync>(&self, number: u64) -> Result<Arc<T>, String> {
        let object = held(&self.all).get(&number).cloned();
        let object = object.and_then(|object| object.downcast().ok());
        object.ok_or_else(|| format!("there is no object {number}"))
    }

    fn drop(&self, number: u64) -> bool {
        held(&self.all).remove(&number).is_some()
    }
}

type Answer = Result<Json, String>;

fn take<T: DeserializeOwned>(args: Json) -> Result<T, String> {
    serde_json::from_value(args).map_err(|error| format!("bad arguments: {error}"))
}

fn give(value: impl Serialize) -> Answer {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// The tests patch `os.environ`; the code under test reads this process's.
fn follow(environment: &serde_json::Map<String, Json>) {
    let gone = std::env::vars_os().map(|(name, _)| name);
    let gone: Vec<_> = gone
        .filter(|name| {
            !name
                .to_str()
                .is_some_and(|name| environment.contains_key(name))
        })
        .collect();
    // SAFETY: only Rust code reads the environment here, under the same lock.
    unsafe {
        for name in gone {
            std::env::remove_var(name);
        }
        for (name, value) in environment {
            std::env::set_var(name, value.as_str().unwrap_or_default());
        }
    }
}

thread_local! {
    /// The call this thread works for; 0 in a thread that the library started.
    static CALL: Cell<u64> = const { Cell::new(0) };
    static MY_SEAMS: RefCell<Option<Seams>> = const { RefCell::new(None) };
}
/// The questions that wait for an answer from the test.
static ASKING: Mutex<Option<HashMap<u64, Sender<Json>>>> = Mutex::new(None);
static NUMBERS: AtomicU64 = AtomicU64::new(1);
/// What the test replaced, by its name in `pcbridge::seam`.
type Seams = Arc<HashMap<String, Asked>>;
/// Those of the last call, for the threads that the library starts.
static SEAMS: Mutex<Option<Seams>> = Mutex::new(None);

/// A function that lives in the test, by its number.
#[derive(Clone, Copy, serde::Deserialize)]
struct Asked(u64);

impl Asked {
    fn try_ask(self, args: impl Serialize) -> Result<Json, Raised> {
        let number = NUMBERS.fetch_add(1, Ordering::Relaxed);
        let (send_answer, answer) = channel();
        held(&ASKING)
            .get_or_insert_default()
            .insert(number, send_answer);
        send(&json!({ "id": CALL.get(), "ask": self.0, "number": number, "args": args }));
        let mut answer = answer.recv().expect("the test answers");
        match answer.get_mut("raised") {
            None => Ok(answer["answer"].take()),
            Some(raised) => Err(match serde_json::from_value(raised["desktop"].take()) {
                Ok(error) => Raised::Desktop(error),
                Err(_) => Raised::Other(raised["text"].as_str().unwrap_or_default().into()),
            }),
        }
    }

    fn ask<T: DeserializeOwned>(self, args: impl Serialize) -> T {
        let answer = self
            .try_ask(args)
            .expect("the test's function does not raise");
        serde_json::from_value(answer).expect("the answer has the right type")
    }
}

fn replaced(name: &str, args: Json) -> Option<Result<Json, Raised>> {
    let mine = MY_SEAMS.with_borrow(Clone::clone);
    let seam = mine.or_else(|| held(&SEAMS).clone())?.get(name).copied()?;
    // One argument may come without its list.
    let args = if args.is_array() { args } else { json!([args]) };
    let args = if args == json!([null]) {
        json!([])
    } else {
        args
    };
    Some(seam.try_ask(args))
}

fn send(message: &Json) {
    let mut out = io::stdout().lock();
    // The test is gone: nobody is left to tell.
    if writeln!(out, "{message}")
        .and_then(|()| out.flush())
        .is_err()
    {
        std::process::exit(1);
    }
}

fn answer(objects: &Objects, name: &str, args: Json) -> Answer {
    let mut args = Some(args);
    let areas = [
        core::call,
        daemon::call,
        files::call,
        gate::call,
        native::call,
        parts::call,
        screen::call,
        system::call,
    ];
    let answer = areas.iter().find_map(|area| area(objects, name, &mut args));
    answer.unwrap_or_else(|| Err(format!("nothing answers to {name}")))
}

/// What the library logs goes to the test's own log.
struct Log;

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        send(&json!({
            "log": record.args().to_string(), "level": record.level().as_str(),
            "module": record.target().replace("::", "."),
        }));
    }
    fn flush(&self) {}
}

fn main() -> io::Result<()> {
    let _ = HOOK.set(replaced);
    let _ = log::set_logger(&Log).map(|()| log::set_max_level(log::LevelFilter::Info));
    let objects = Arc::<Objects>::default();
    for line in io::stdin().lock().lines() {
        let mut message: Json = serde_json::from_str(&line?)?;
        let id = message["id"].as_u64().unwrap_or_default();
        if let Some(number) = message["number"].as_u64() {
            let waiting = held(&ASKING)
                .as_mut()
                .and_then(|asking| asking.remove(&number));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message);
            }
            continue;
        }
        if let Ok(seams) = serde_json::from_value(message["seams"].take()) {
            *held(&SEAMS) = Some(Arc::new(seams));
        }
        let seams = held(&SEAMS).clone();
        if let Some(environment) = message["env"].as_object() {
            follow(environment);
        }
        if let Some(folder) = message["cwd"].as_str() {
            let _ = std::env::set_current_dir(folder);
        }
        let objects = Arc::clone(&objects);
        thread::spawn(move || {
            CALL.set(id);
            MY_SEAMS.set(seams);
            let args = message["args"].take();
            let name = message["call"].as_str().unwrap_or_default();
            let answer = catch_unwind(AssertUnwindSafe(|| answer(&objects, name, args)));
            send(
                &match answer.unwrap_or_else(|_| Err(format!("{name} panicked"))) {
                    Ok(value) => json!({ "id": id, "ok": value }),
                    Err(error) => json!({ "id": id, "error": error }),
                },
            );
        });
    }
    Ok(())
}

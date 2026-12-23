//! The door the Python tests come in through. Never installed.
//!
//! One JSON object a line. In: `{"id": 7, "call": "hashing.hash_token", "args":
//! [...]}`, with `env` when the tests changed their environment. Out: `{"id": 7,
//! "ok": ...}` or `{"id": 7, "error": "..."}`. In between it may ask back, for a
//! clock or a program that a test put in the place of the real one: `{"id": 7,
//! "ask": 3, "args": [...]}`, answered with `{"id": 7, "answer": ...}`. Each call
//! has its own thread, so tests can make several at once. `tests/facade` is the
//! other half.

mod core;
mod daemon;
mod files;
mod native;

use std::any::Any;
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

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
    static CALL: Cell<u64> = const { Cell::new(0) };
}
/// The calls that wait for an answer from the test.
static ASKING: Mutex<Option<HashMap<u64, Sender<Json>>>> = Mutex::new(None);

/// A function that lives in the test, by its number.
#[derive(Clone, Copy, serde::Deserialize)]
struct Asked(u64);

impl Asked {
    fn ask<T: DeserializeOwned>(self, args: impl Serialize) -> T {
        let id = CALL.get();
        let (send_answer, answer) = channel();
        held(&ASKING)
            .get_or_insert_default()
            .insert(id, send_answer);
        send(&json!({ "id": id, "ask": self.0, "args": args }));
        let answer = answer.recv().expect("the test answers");
        serde_json::from_value(answer).expect("the answer has the right type")
    }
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
    let areas = [core::call, daemon::call, files::call, native::call];
    let answer = areas.iter().find_map(|area| area(objects, name, &mut args));
    answer.unwrap_or_else(|| Err(format!("nothing answers to {name}")))
}

fn main() -> io::Result<()> {
    let objects = Arc::<Objects>::default();
    for line in io::stdin().lock().lines() {
        let mut message: Json = serde_json::from_str(&line?)?;
        let id = message["id"].as_u64().unwrap_or_default();
        if message.get("answer").is_some() {
            let waiting = held(&ASKING).as_mut().and_then(|asking| asking.remove(&id));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message["answer"].take());
            }
            continue;
        }
        if let Some(environment) = message["env"].as_object() {
            follow(environment);
        }
        if let Some(folder) = message["cwd"].as_str() {
            let _ = std::env::set_current_dir(folder);
        }
        let objects = Arc::clone(&objects);
        thread::spawn(move || {
            CALL.set(id);
            let args = message["args"].take();
            let name = message["call"].as_str().unwrap_or_default();
            send(&match answer(&objects, name, args) {
                Ok(value) => json!({ "id": id, "ok": value }),
                Err(error) => json!({ "id": id, "error": error }),
            });
        });
    }
    Ok(())
}

//! The door the Python tests come in through. Never installed.
//!
//! One JSON object a line. In: `{"call": "hashing.hash_token", "args": [...]}`,
//! with `env` when the tests changed their environment. Out: `{"ok": ...}` or
//! `{"error": "..."}`. In between it may ask back, for a clock or a program that
//! a test put in the place of the real one: `{"ask": 3, "args": [...]}`, which is
//! answered with one line of JSON. `tests/facade` is the other half.

mod core;
mod daemon;
mod files;

use std::any::Any;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

/// What lives between two calls, by its number.
#[derive(Default)]
struct Objects {
    last: u64,
    all: HashMap<u64, Box<dyn Any>>,
}

impl Objects {
    fn keep<T: Any>(&mut self, object: T) -> Json {
        self.last += 1;
        self.all.insert(self.last, Box::new(object));
        self.last.into()
    }

    fn get<T: Any>(&mut self, number: u64) -> Result<&mut T, String> {
        let object = self
            .all
            .get_mut(&number)
            .and_then(|object| object.downcast_mut());
        object.ok_or_else(|| format!("there is no object {number}"))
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
    // SAFETY: nothing else runs in this program between two calls.
    unsafe {
        for name in gone {
            std::env::remove_var(name);
        }
        for (name, value) in environment {
            std::env::set_var(name, value.as_str().unwrap_or_default());
        }
    }
}

/// A function that lives in the test, by its number.
#[derive(Clone, Copy, serde::Deserialize)]
struct Asked(u64);

impl Asked {
    fn ask<T: DeserializeOwned>(self, args: impl Serialize) -> T {
        send(&json!({ "ask": self.0, "args": args })).expect("the test reads what is asked");
        let answer = receive().ok().flatten().expect("the test answers");
        serde_json::from_value(answer).expect("the answer has the right type")
    }
}

fn send(message: &Json) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}")?;
    out.flush()
}

fn receive() -> io::Result<Option<Json>> {
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&line)?))
}

fn main() -> io::Result<()> {
    let mut objects = Objects::default();
    while let Some(mut request) = receive()? {
        if let Some(environment) = request["env"].as_object() {
            follow(environment);
        }
        if let Some(folder) = request["cwd"].as_str() {
            let _ = std::env::set_current_dir(folder);
        }
        let mut args = Some(request["args"].take());
        let name = request["call"].as_str().unwrap_or_default();
        let areas = [core::call, daemon::call, files::call];
        let answer = areas
            .iter()
            .find_map(|area| area(&mut objects, name, &mut args));
        let answer = answer.unwrap_or_else(|| Err(format!("nothing answers to {name}")));
        send(&match answer {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        })?;
    }
    Ok(())
}

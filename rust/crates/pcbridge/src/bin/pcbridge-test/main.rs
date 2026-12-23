//! The door the Python tests come in through. Never installed.
//!
//! One JSON object a line. In: `{"call": "hashing.hash_token", "args": [...]}`,
//! with `env` when the tests changed their environment. Out: `{"ok": ...}` or
//! `{"error": "..."}`. `tests/facade` is the other half.

mod core;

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

fn main() -> io::Result<()> {
    let mut objects = Objects::default();
    for line in io::stdin().lock().lines() {
        let mut request: Json = serde_json::from_str(&line?)?;
        if let Some(environment) = request["env"].as_object() {
            follow(environment);
        }
        if let Some(folder) = request["cwd"].as_str() {
            let _ = std::env::set_current_dir(folder);
        }
        let args = request["args"].take();
        let name = request["call"].as_str().unwrap_or_default();
        let answer = core::call(&mut objects, name, args)
            .unwrap_or_else(|| Err(format!("nothing answers to {name}")));
        let answer = match answer {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        };
        let mut out = io::stdout().lock();
        writeln!(out, "{answer}")?;
        out.flush()?;
    }
    Ok(())
}

//! Config values read as leniently as before 3.0: a file that loaded with
//! `port = "8765"` or `enabled = 1` still means the same.

use toml::{Table, Value};

/// How a value is written in a message: `'text'`, `True`, `15`.
#[must_use]
pub fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => quoted(text),
        Value::Boolean(on) => if *on { "True" } else { "False" }.into(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(shown).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Table(table) => {
            let items = table.iter();
            let items: Vec<String> = items
                .map(|(key, value)| format!("{}: {}", quoted(key), shown(value)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Float(number) => format!("{number:?}"),
        other => other.to_string(),
    }
}

#[must_use]
pub fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// As text; a string as it is.
#[must_use]
pub fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => shown(other),
    }
}

/// Whether it counts as true: not `false`, `0` or empty.
#[must_use]
pub fn truth(value: &Value) -> bool {
    match value {
        Value::Boolean(on) => *on,
        Value::Integer(number) => *number != 0,
        Value::Float(number) => *number != 0.0,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Table(table) => !table.is_empty(),
        Value::Datetime(_) => true,
    }
}

/// A type a setting can have.
pub trait Read: Sized {
    /// `key` names the setting when the value cannot be one.
    fn read(value: &Value, key: &str) -> Result<Self, String>;
}

impl Read for bool {
    fn read(value: &Value, _: &str) -> Result<Self, String> {
        Ok(truth(value))
    }
}

impl Read for i64 {
    fn read(value: &Value, key: &str) -> Result<Self, String> {
        match value {
            Value::Integer(number) => Some(*number),
            Value::Float(number) if number.is_finite() => Some(number.trunc() as Self),
            Value::Boolean(on) => Some(Self::from(*on)),
            Value::String(text) => text.trim().replace('_', "").parse().ok(),
            _ => None,
        }
        .ok_or_else(|| format!("`{key} = {}` must be a whole number.", shown(value)))
    }
}

impl Read for String {
    fn read(value: &Value, _: &str) -> Result<Self, String> {
        Ok(text(value))
    }
}

impl Read for Vec<String> {
    fn read(value: &Value, key: &str) -> Result<Self, String> {
        match value {
            Value::Array(items) => Ok(items.iter().map(text).collect()),
            _ => Err(format!("`{key} = {}` must be a list.", shown(value))),
        }
    }
}

/// `key` of a table, or `default` when it is not there.
pub fn get<T: Read>(table: &Table, key: &str, default: T) -> Result<T, String> {
    table
        .get(key)
        .map_or(Ok(default), |value| T::read(value, key))
}

/// A section; an absent one, and one that is no table, is empty.
#[must_use]
pub fn section(raw: &Table, name: &str) -> Table {
    raw.get(name)
        .and_then(Value::as_table)
        .cloned()
        .unwrap_or_default()
}

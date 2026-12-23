//! Hashes of the remote password and the tokens, so no file can give them away.
//!
//! `[auth] password` is stored as an scrypt hash: the consent page only has to
//! check it, and a slow, salted hash makes a leaked `config.toml` or backup
//! useless for guessing. `[auth] static_token` and every token in `oauth.db`
//! are long and random, so SHA-256 is enough. A plaintext value still works
//! where it is read (an old file, or the environment, which pcbridge never
//! writes); `harden_text` turns the file's into hashes in place.

use std::fs;
use std::io;
use std::path::Path;

use base64::Engine as _;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use toml_edit::{DocumentMut, Value};

use crate::oscompat;

const PASSWORD_PREFIX: &str = "scrypt$";
const TOKEN_PREFIX: &str = "sha256$";

/// scrypt cost: 2^15 x 8 x 128 bytes = 32 MiB and about 50 ms per check.
const COST: (u8, u32, u32) = (15, 8, 1);

/// The keys of `[auth]` that hold a secret.
pub const SECRET_KEYS: [&str; 2] = ["password", "static_token"];

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn derive(password: &str, salt: &[u8], (log_n, r, p): (u8, u32, u32)) -> Option<[u8; 32]> {
    // A damaged or planted hash must not ask for gigabytes.
    if log_n > 20 || (u64::from(r) * 128) << log_n > 64 << 20 {
        return None;
    }
    let mut out = [0; 32];
    let params = scrypt::Params::new(log_n, r, p).ok()?;
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut out).ok()?;
    Some(out)
}

/// `scrypt$ln=15,r=8,p=1$<salt>$<hash>`, base64 without padding.
#[must_use]
pub fn hash_password(password: &str) -> String {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).expect("the system has random numbers");
    let digest = derive(password, &salt, COST).expect("the cost is a valid one");
    let (log_n, r, p) = COST;
    let (salt, digest) = (BASE64.encode(salt), BASE64.encode(digest));
    format!("{PASSWORD_PREFIX}ln={log_n},r={r},p={p}${salt}${digest}")
}

#[must_use]
pub fn is_password_hash(value: &str) -> bool {
    value.starts_with(PASSWORD_PREFIX)
}

fn verify_hash(given: &str, stored: &str) -> Option<bool> {
    let parts: Vec<&str> = stored.split('$').collect();
    let [_, params, salt, digest] = parts[..] else {
        return None;
    };
    let field = |name: &str| {
        let mut fields = params.split(',').filter_map(|part| part.split_once('='));
        fields.find_map(|(key, value)| (key == name).then(|| value.parse::<u32>().ok())?)
    };
    let cost = (u8::try_from(field("ln")?).ok()?, field("r")?, field("p")?);
    let expected = BASE64.decode(digest).ok()?;
    let actual = derive(given, &BASE64.decode(salt).ok()?, cost)?;
    Some(actual.ct_eq(expected.as_slice()).into())
}

/// Whether `given` matches `stored`: an scrypt hash, or a plaintext value. An
/// empty `stored` matches nothing: no password means no remote access.
#[must_use]
pub fn verify_password(given: &str, stored: &str) -> bool {
    if stored.is_empty() || given.is_empty() {
        return false;
    }
    if is_password_hash(stored) {
        return verify_hash(given, stored).unwrap_or(false);
    }
    given.as_bytes().ct_eq(stored.as_bytes()).into()
}

/// The digest a token is stored under in `oauth.db`.
#[must_use]
pub fn token_digest(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[must_use]
pub fn is_token_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `sha256$<hex>`: how the static token is written to config.toml.
#[must_use]
pub fn hash_token(token: &str) -> String {
    format!("{TOKEN_PREFIX}{}", token_digest(token))
}

#[must_use]
pub fn is_token_hash(value: &str) -> bool {
    value
        .strip_prefix(TOKEN_PREFIX)
        .is_some_and(is_token_digest)
}

/// Whether `given` matches `stored`: a `sha256$` hash, or a plaintext value.
#[must_use]
pub fn verify_token(given: &str, stored: &str) -> bool {
    if stored.is_empty() || given.is_empty() {
        return false;
    }
    if is_token_hash(stored) {
        return hash_token(given).as_bytes().ct_eq(stored.as_bytes()).into();
    }
    given.as_bytes().ct_eq(stored.as_bytes()).into()
}

/// Is this `[auth]` value already in its stored form (or empty)?
#[must_use]
pub fn is_hashed(key: &str, value: &str) -> bool {
    value.is_empty()
        || if key == "password" {
            is_password_hash(value)
        } else {
            is_token_hash(value)
        }
}

/// The stored form of a new `[auth] password` or `static_token` value.
#[must_use]
pub fn hash_secret(key: &str, value: &str) -> String {
    match key {
        _ if is_hashed(key, value) => value.to_owned(),
        "password" => hash_password(value),
        _ => hash_token(value),
    }
}

fn auth_value(doc: &DocumentMut, key: &str) -> Option<String> {
    let auth = doc.get("auth")?.as_table_like()?;
    Some(auth.get(key)?.as_str()?.to_owned())
}

/// The `[auth]` keys of this config text that still hold a plaintext secret.
#[must_use]
pub fn plaintext_keys(text: &str) -> Vec<String> {
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return Vec::new();
    };
    let plain = |key: &&str| auth_value(&doc, key).is_some_and(|value| !is_hashed(key, &value));
    SECRET_KEYS
        .iter()
        .copied()
        .filter(plain)
        .map(String::from)
        .collect()
}

/// Replace the plaintext secrets of `[auth]` with their hashes; comments and
/// layout are kept. Returns the text and the keys changed. A hash in `reuse`
/// (another config text) that already matches is kept instead of a new one
/// with a new salt, so copying the same file twice gives the same result.
#[must_use]
pub fn harden_text(text: &str, reuse: Option<&str>) -> (String, Vec<String>) {
    let keys = plaintext_keys(text);
    let Ok(mut doc) = text.parse::<DocumentMut>() else {
        return (text.to_owned(), keys);
    };
    let old = reuse.and_then(|text| text.parse::<DocumentMut>().ok());
    for key in &keys {
        let plain = auth_value(&doc, key).unwrap_or_default();
        let matches = if key == "password" {
            verify_password
        } else {
            verify_token
        };
        let old = old.as_ref().and_then(|old| auth_value(old, key));
        let kept = old.filter(|old| !old.is_empty() && is_hashed(key, old) && matches(&plain, old));
        let new = kept.unwrap_or_else(|| hash_secret(key, &plain));
        replace(&mut doc, key, new);
    }
    if keys.is_empty() {
        return (text.to_owned(), keys);
    }
    (doc.to_string(), keys)
}

/// Put a value where the old one is, with the comment beside it.
fn replace(doc: &mut DocumentMut, key: &str, new: String) {
    let auth = doc
        .get_mut("auth")
        .and_then(|auth| auth.as_table_like_mut());
    let old = auth
        .and_then(|auth| auth.get_mut(key))
        .and_then(|item| item.as_value_mut());
    if let Some(old) = old {
        let mut new = Value::from(new);
        *new.decor_mut() = old.decor().clone();
        *old = new;
    }
}

/// `harden_text` on a file. Nothing is backed up: the old file holds the very
/// secrets this removes, and the new one differs only in their values.
pub fn harden_file(path: &Path) -> io::Result<Vec<String>> {
    let (text, keys) = harden_text(&fs::read_to_string(path)?, None);
    if !keys.is_empty() {
        oscompat::write_private(path, &text)?;
    }
    Ok(keys)
}

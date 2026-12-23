//! Word passphrases for the remote password: six words of the EFF Large
//! Wordlist, as strong as a random string and easy to type on a phone.

use std::io;

const LIST: &str = include_str!("../../../../pcbridge/data/eff_large_wordlist.txt");
pub const WORDS: usize = 6;

/// The word list without its dice numbers and without hyphenated words.
#[must_use]
pub fn words() -> Vec<&'static str> {
    let words = LIST.lines().filter_map(|line| line.rsplit('\t').next());
    let words = words.map(str::trim);
    words
        .filter(|word| !word.is_empty() && !word.contains('-'))
        .collect()
}

/// `table-cloud-pencil-sea-seven-oak`.
pub fn generate(count: usize) -> io::Result<String> {
    let words = words();
    let picked: io::Result<Vec<&str>> =
        (0..count).map(|_| Ok(words[below(words.len())?])).collect();
    Ok(picked?.join("-"))
}

/// A random number below `limit`, every one as likely as the others.
fn below(limit: usize) -> io::Result<usize> {
    let limit = limit as u64;
    let fair = u64::MAX - u64::MAX % limit;
    loop {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let number = u64::from_ne_bytes(bytes);
        if number < fair {
            return Ok((number % limit) as usize);
        }
    }
}

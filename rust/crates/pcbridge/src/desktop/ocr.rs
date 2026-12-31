//! Reads text off a picture with `tesseract`: for windows without an
//! accessibility tree. The picture goes to it through a pipe and never to the
//! disk. The boxes are in pixels of the picture, so `mouse(shot=...)` takes them.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use image::GrayImage;
use image::imageops::{self, FilterType};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use crate::executables::which;
use crate::{command, distro, picture};

const ENGINE: &str = "tesseract";
/// How alike a text has to be when it is nowhere exactly.
const ALIKE: f64 = 0.8;
/// And to end a wait: a wrong one has the agent click on nothing.
const ALIKE_FOR_WAIT: f64 = 0.85;
const MOST: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub message: String,
    /// The program is not installed.
    pub missing: bool,
}

impl Problem {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            missing: false,
        }
    }
}

/// One word and its box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// 0 to 100.
    pub conf: f64,
    /// Block, paragraph and line.
    pub line: (i32, i32, i32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Match {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub conf: f64,
    pub exact: bool,
    pub score: f64,
}

impl Match {
    #[must_use]
    pub const fn center(&self) -> (i32, i32) {
        (self.left + self.width / 2, self.top + self.height / 2)
    }

    #[must_use]
    pub fn shown(&self) -> serde_json::Value {
        let (x, y) = self.center();
        serde_json::json!({
            "text": self.text, "x": x, "y": y,
            "box": [self.left, self.top, self.width, self.height],
            "confidence": (self.conf * 10.0).round() / 10.0,
            "exact": self.exact,
            "score": (self.score * 1000.0).round() / 1000.0,
        })
    }
}

fn not_installed() -> Problem {
    let install = distro::how_to_install(ENGINE);
    let message = format!("`{ENGINE}` is not installed. Install it: {install}");
    Problem {
        message,
        missing: true,
    }
}

/// Whether these languages (`eng+tur`) can be read here.
pub fn available(languages: &str) -> Result<(), Problem> {
    let program = which(ENGINE, None).ok_or_else(not_installed)?;
    let done = command::run(
        Command::new(program).arg("--list-langs"),
        Duration::from_secs(10),
    );
    let done = done
        .map_err(|error| Problem::new(format!("`{ENGINE} --list-langs` did not run: {error}")))?;
    let said = done.out() + &done.err();
    let has = |language: &&str| said.lines().any(|line| line.trim() == *language);
    let missing: Vec<&str> = languages
        .split('+')
        .filter(|language| !has(language))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let family = distro::family();
    let packages: Vec<String> = missing
        .iter()
        .map(|language| distro::tesseract_package(language, family))
        .collect();
    Err(Problem::new(format!(
        "`{ENGINE}` is missing language data: {}. Install it: {}",
        missing.join(", "),
        distro::install_command(&[], &packages, family)
    )))
}

/// Gray, with the full contrast and dark text on a light ground, as tesseract
/// learned it; a small picture twice as large. And how much larger.
fn prepare(png: &[u8]) -> Result<(Vec<u8>, f64), Problem> {
    let image = picture::read(png).map_err(Problem::new)?;
    let gray = |pixel: &image::Rgb<u8>| {
        let [r, g, b] = pixel.0.map(u32::from);
        ((r * 19595 + g * 38470 + b * 7471 + 0x8000) >> 16) as u8
    };
    let mut gray = GrayImage::from_fn(image.width(), image.height(), |x, y| {
        image::Luma([gray(image.get_pixel(x, y))])
    });
    let mut histogram = [0_u64; 256];
    for pixel in gray.pixels() {
        histogram[usize::from(pixel.0[0])] += 1;
    }
    let total: u64 = histogram.iter().sum::<u64>().max(1);
    let sum: u64 = (0..)
        .zip(&histogram)
        .map(|(value, count)| value * count)
        .sum();
    let is_dark = sum / total < 110;
    if is_dark {
        histogram.reverse();
    }
    // What is cut off at each end: one pixel in a hundred.
    let end = |values: &mut dyn Iterator<Item = (usize, &u64)>| {
        let mut left = total / 100;
        for (value, count) in values {
            if *count > left {
                return value;
            }
            left -= count;
        }
        0
    };
    let low = end(&mut histogram.iter().enumerate()) as f64;
    let high = end(&mut histogram.iter().enumerate().rev()) as f64;
    for pixel in gray.pixels_mut() {
        let value = if is_dark {
            255 - pixel.0[0]
        } else {
            pixel.0[0]
        };
        pixel.0[0] = if high > low {
            ((f64::from(value) - low) * 255.0 / (high - low)).clamp(0.0, 255.0) as u8
        } else {
            value
        };
    }
    let factor = if gray.width().max(gray.height()) < 1200 {
        2
    } else {
        1
    };
    if factor > 1 {
        let (width, height) = gray.dimensions();
        gray = imageops::resize(&gray, width * factor, height * factor, FilterType::Lanczos3);
    }
    Ok((picture::gray_png(&gray), f64::from(factor)))
}

/// The words of tesseract's table, in pixels of the picture before it was made
/// `factor` times larger.
pub fn parse(table: &str, factor: f64) -> Result<Vec<Word>, Problem> {
    let mut lines = table.lines();
    let Some(header) = lines.next() else {
        return Ok(Vec::new());
    };
    let names: Vec<&str> = header.split('\t').collect();
    let column = |name: &str| {
        names
            .iter()
            .position(|other| *other == name)
            .ok_or_else(|| {
                Problem::new(format!(
                    "{ENGINE} returned an unexpected TSV header: no `{name}`"
                ))
            })
    };
    let columns = [
        "level",
        "block_num",
        "par_num",
        "line_num",
        "left",
        "top",
        "width",
        "height",
    ];
    let columns: Vec<usize> = columns.into_iter().map(column).collect::<Result<_, _>>()?;
    let (conf, text) = (column("conf")?, column("text")?);
    let word = |line: &str| {
        let cells: Vec<&str> = line.split('\t').collect();
        let number = |at: usize| cells.get(columns[at])?.parse::<i32>().ok();
        let length = |at: usize| Some(f64::from(number(at)?) / factor);
        let conf = cells.get(conf)?.parse::<f64>().ok()?;
        let text = cells.get(text)?.trim();
        // The other levels are pages, blocks and lines.
        (number(0)? == 5 && !text.is_empty() && conf >= 0.0).then_some(Word {
            text: text.into(),
            left: length(4)? as i32,
            top: length(5)? as i32,
            width: (length(6)?.round_ties_even() as i32).max(1),
            height: (length(7)?.round_ties_even() as i32).max(1),
            conf,
            line: (number(1)?, number(2)?, number(3)?),
        })
    };
    Ok(lines.filter_map(word).collect())
}

/// `eng+tur`.
fn is_languages(text: &str) -> bool {
    let is_one =
        |name: &str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_');
    text.split('+').all(is_one)
}

/// The words of a PNG.
pub fn read(png: &Path, languages: &str, timeout: Duration) -> Result<Vec<Word>, Problem> {
    if !is_languages(languages) {
        let message = format!("Invalid language list: '{languages}' (for example: eng+deu)");
        return Err(Problem::new(message));
    }
    let program = which(ENGINE, None).ok_or_else(not_installed)?;
    let png = std::fs::read(png).map_err(|error| Problem::new(error.to_string()))?;
    let (png, factor) = prepare(&png)?;
    let mut command = Command::new(program);
    // 11 is scattered text: a window is no page, and a search for columns
    // misses short labels.
    command.args(["stdin", "stdout", "-l", languages, "--psm", "11", "tsv"]);
    if std::env::var_os("OMP_THREAD_LIMIT").is_none() {
        // It works in the background: not on every core.
        command.env("OMP_THREAD_LIMIT", "2");
    }
    let done = command::run_with(&mut command, Some(&png), timeout).map_err(|error| {
        Problem::new(if error.kind() == std::io::ErrorKind::TimedOut {
            format!(
                "{ENGINE} did not finish within {:.0} s",
                timeout.as_secs_f64()
            )
        } else {
            format!("{ENGINE} could not be run: {error}")
        })
    })?;
    if !done.ok() {
        let said = done.err();
        let last = said.trim().lines().last().unwrap_or("no details");
        let last: String = last.chars().take(160).collect();
        return Err(Problem::new(format!(
            "{ENGINE} failed (exit {}): {last}",
            done.code
        )));
    }
    parse(&done.out(), factor)
}

/// Lower case without accents and signs, with single spaces: OCR mixes up `ş`
/// and `s`, and what the small `I` is depends on the language.
#[must_use]
pub fn fold(text: &str) -> String {
    let letter = |c: char| {
        if "\u{131}\u{130}I".contains(c) {
            'i'
        } else {
            c
        }
    };
    let plain = text.chars().map(letter).flat_map(char::to_lowercase).nfkd();
    let plain: String = plain
        .filter(|c| !is_combining_mark(*c))
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                ' '
            }
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How alike two texts are, 0 to 1: twice the letters of the longest common
/// parts, the way Python's difflib finds them.
fn alike(a: &str, b: &str) -> f64 {
    fn common(a: &[char], b: &[char]) -> usize {
        let (mut best, mut end_a, mut end_b) = (0, 0, 0);
        let mut row = vec![0; b.len() + 1];
        for (i, x) in a.iter().enumerate() {
            let mut before = 0;
            for (j, y) in b.iter().enumerate() {
                let length = if x == y { before + 1 } else { 0 };
                before = std::mem::replace(&mut row[j + 1], length);
                if length > best {
                    (best, end_a, end_b) = (length, i + 1, j + 1);
                }
            }
        }
        if best == 0 {
            return 0;
        }
        best + common(&a[..end_a - best], &b[..end_b - best]) + common(&a[end_a..], &b[end_b..])
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    2.0 * common(&a, &b) as f64 / (a.len() + b.len()) as f64
}

fn lines(words: &[Word]) -> Vec<Vec<&Word>> {
    let mut lines: Vec<Vec<&Word>> = Vec::new();
    for word in words {
        match lines.iter_mut().find(|line| line[0].line == word.line) {
            Some(line) => line.push(word),
            None => lines.push(vec![word]),
        }
    }
    for line in &mut lines {
        line.sort_by_key(|word| word.left);
    }
    lines.sort_by_key(|line| (line.iter().map(|word| word.top).min(), line[0].left));
    lines
}

fn joined(words: &[&Word]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn matched(words: &[&Word], exact: bool, score: f64) -> Match {
    let of =
        |value: &dyn Fn(&Word) -> i32| words.iter().map(|word| value(word)).collect::<Vec<_>>();
    let min = |values: Vec<i32>| values.into_iter().min().unwrap_or(0);
    let max = |values: Vec<i32>| values.into_iter().max().unwrap_or(0);
    let (left, top) = (min(of(&|word| word.left)), min(of(&|word| word.top)));
    Match {
        text: joined(words),
        left,
        top,
        width: max(of(&|word| word.left + word.width)) - left,
        height: max(of(&|word| word.top + word.height)) - top,
        conf: words.iter().map(|word| word.conf).sum::<f64>() / words.len().max(1) as f64,
        exact,
        score,
    }
}

/// Where this text is: exactly, or, when it is nowhere, where something much
/// like it is. Several words are looked for within one line.
#[must_use]
pub fn find(words: &[Word], query: &str) -> Vec<Match> {
    let wanted = fold(query);
    if wanted.is_empty() {
        return Vec::new();
    }
    let lines = lines(words);
    let mut exact: Vec<Match> = Vec::new();
    for line in &lines {
        let mut text = String::new();
        let mut parts = Vec::new();
        for word in line {
            // A word of signs alone is nothing between two others.
            let part = fold(&word.text);
            if part.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            parts.push((*word, text.len(), text.len() + part.len()));
            text += &part;
        }
        let mut from = 0;
        while let Some(at) = text[from..].find(&wanted) {
            let (start, end) = (from + at, from + at + wanted.len());
            let hit = parts.iter().filter(|(_, a, b)| *a < end && *b > start);
            let hit: Vec<&Word> = hit.map(|(word, ..)| *word).collect();
            let found = matched(&hit, true, 1.0);
            let same = |other: &Match| {
                (other.left, other.top, other.width, other.height)
                    == (found.left, found.top, found.width, found.height)
            };
            if !hit.is_empty() && !exact.iter().any(same) {
                exact.push(found);
            }
            from = start + text[start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    if !exact.is_empty() {
        exact.truncate(MOST);
        return exact;
    }
    let count = wanted.split(' ').count();
    let mut near: Vec<Match> = Vec::new();
    for line in &lines {
        let sizes = [count.saturating_sub(1).max(1), count, count + 1];
        let parts = sizes
            .iter()
            .flat_map(|size| line.windows((*size).min(line.len())));
        let rated = parts.map(|part| (alike(&wanted, &fold(&joined(part))), part));
        let best = rated
            .filter(|(score, _)| *score >= ALIKE)
            .reduce(|best, next| if next.0 > best.0 { next } else { best });
        near.extend(best.map(|(score, part)| matched(part, false, score)));
    }
    near.sort_by(|a, b| b.score.total_cmp(&a.score));
    near.truncate(MOST);
    near
}

/// The lines most like a text that was not found, as a hint.
#[must_use]
pub fn nearest_lines(words: &[Word], query: &str) -> Vec<Match> {
    let wanted = fold(query);
    let lines = lines(words);
    let rated = lines
        .iter()
        .map(|line| (alike(&wanted, &fold(&joined(line))), line));
    let mut near: Vec<Match> = rated
        .filter(|(score, _)| *score >= 0.4)
        .map(|(score, line)| matched(line, false, score))
        .collect();
    near.sort_by(|a, b| b.score.total_cmp(&a.score));
    near.truncate(5);
    near
}

/// Whether the text counts as being on the screen.
#[must_use]
pub fn is_seen(matches: &[Match]) -> bool {
    matches
        .iter()
        .any(|found| found.exact || found.score >= ALIKE_FOR_WAIT)
}

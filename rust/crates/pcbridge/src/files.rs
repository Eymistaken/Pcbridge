//! Reading, writing and editing files for the `fs_*` tools.
//!
//! A page of a text starts at a line or at a cursor from the page before, ends
//! at the end of a line when it can, and says how to get the next one. The
//! cursor has a part of the file's SHA-256: when the file changes between two
//! pages it is refused, and nothing is silently left out or shown twice.
//!
//! A write goes to a file beside the target and replaces it in one step, so a
//! reader never sees half of it. `expected_sha256` makes it "only if the file
//! is still what I read".

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use image::ImageFormat;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::TextDiff;

use crate::oscompat::reason;
use crate::text::{grouped, hex, plural};

pub const PAGE_MIN: usize = 200;
pub const PAGE_MAX: usize = 60000;
/// 60,000 characters of base64 are about 56,000 tokens, more than claude.ai
/// takes in one result; 20,000 fit (measured).
pub const B64_PAGE_MAX: usize = 20000;
const HEAD: usize = 8192;
const CHUNK: usize = 1 << 20;
const CURSOR: &str = "c1.";

/// So that a refusal can say what the file is.
const SIGNATURES: [(&[u8], &str); 9] = [
    (b"%PDF-", "PDF document"),
    (b"\x89PNG\r\n\x1a\n", "PNG image"),
    (b"\xff\xd8\xff", "JPEG image"),
    (b"GIF87a", "GIF image"),
    (b"GIF89a", "GIF image"),
    (b"PK\x03\x04", "ZIP archive (also docx/xlsx/odt/jar)"),
    (b"\x1f\x8b", "gzip archive"),
    (b"\x7fELF", "ELF executable"),
    (b"SQLite format 3\x00", "SQLite database"),
];

/// The known format that the start of a file names.
#[must_use]
pub fn binary_label(head: &[u8]) -> Option<&'static str> {
    let known = SIGNATURES.iter().find(|(magic, _)| head.starts_with(magic));
    let webp = head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP");
    known
        .map(|(_, name)| *name)
        .or_else(|| webp.then_some("WebP image"))
}

/// Why the start of a file says that it is no text.
#[must_use]
pub fn sniff_binary(head: &[u8]) -> Option<String> {
    if let Some(label) = binary_label(head) {
        return Some(format!("it is a binary file ({label})"));
    }
    let zero = head.iter().take(HEAD).any(|byte| *byte == 0);
    zero.then(|| "it is a binary file (contains NUL bytes)".into())
}

fn not_utf8(offset: usize) -> String {
    format!(
        "it is not valid UTF-8 text (invalid byte at offset {})",
        grouped(offset as u64)
    )
}

/// A whole file as text, or why it is none.
pub fn decode_text(raw: Vec<u8>) -> Result<String, String> {
    if let Some(refused) = sniff_binary(&raw) {
        return Err(refused);
    }
    String::from_utf8(raw).map_err(|error| not_utf8(error.utf8_error().valid_up_to()))
}

#[must_use]
pub fn sha256_of(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// A file as it is now.
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub path: PathBuf,
    pub size: usize,
    pub sha256: String,
    pub lines: usize,
    #[serde(skip)]
    pub head: Vec<u8>,
}

fn failed(path: &Path) -> impl Fn(io::Error) -> String {
    move |error| format!("Could not read `{}`: {}", path.display(), reason(&error))
}

/// Size, SHA-256 and lines in one pass, without the file in memory.
pub fn snapshot(path: &Path) -> Result<Snapshot, String> {
    let mut file = File::open(path).map_err(failed(path))?;
    let (mut hash, mut head) = (Sha256::new(), Vec::new());
    let (mut size, mut lines, mut last) = (0, 0, b'\n');
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = file.read(&mut chunk).map_err(failed(path))?;
        let Some(end) = chunk[..read].last() else {
            break;
        };
        last = *end;
        let part = &chunk[..read];
        head.extend(part.iter().take(HEAD - head.len().min(HEAD)));
        hash.update(part);
        lines += part.iter().filter(|byte| **byte == b'\n').count();
        size += read;
    }
    Ok(Snapshot {
        path: path.into(),
        size,
        sha256: hex(&hash.finalize()),
        lines: lines + usize::from(last != b'\n'),
        head,
    })
}

#[derive(Serialize, Deserialize)]
struct Place {
    o: usize,
    l: usize,
    h: String,
    p: String,
}

fn path_tag(path: &Path) -> String {
    sha256_of(path.to_string_lossy().as_bytes())[..8].into()
}

#[must_use]
pub fn make_cursor(snap: &Snapshot, offset: usize, line: usize) -> String {
    let place = Place {
        o: offset,
        l: line,
        h: snap.sha256[..16].into(),
        p: path_tag(&snap.path),
    };
    let place = serde_json::to_string(&place).unwrap_or_default();
    format!("{CURSOR}{}", URL_SAFE_NO_PAD.encode(place))
}

/// Where a cursor that was made for this file points: the byte and the line.
pub fn parse_cursor(cursor: &str, snap: &Snapshot) -> Result<(usize, usize), String> {
    let raw = cursor.strip_prefix(CURSOR);
    let raw = raw.and_then(|raw| URL_SAFE_NO_PAD.decode(raw.trim_end_matches('=')).ok());
    let place: Option<Place> = raw.and_then(|raw| serde_json::from_slice(&raw).ok());
    let place = place.ok_or(
        "That cursor is not valid; pass the cursor exactly as the previous page gave it, or start \
         again with start_line.",
    )?;
    if place.p != path_tag(&snap.path) {
        return Err("That cursor belongs to another file; pass the path it was issued for.".into());
    }
    if place.h != snap.sha256[..16] {
        return Err(format!(
            "`{}` changed since that cursor was issued, so the next page could skip or repeat \
             content. Start again with start_line (for example start_line=1).",
            snap.path.display()
        ));
    }
    if place.o > snap.size || place.l < 1 {
        return Err("That cursor is not valid for this file; start again with start_line.".into());
    }
    Ok((place.o, place.l))
}

/// The byte where a line starts.
fn offset_of_line(path: &Path, line: usize) -> io::Result<usize> {
    let mut reader = BufReader::with_capacity(CHUNK, File::open(path)?);
    let (mut offset, mut skipped) = (0, Vec::new());
    for _ in 1..line {
        skipped.clear();
        offset += reader.read_until(b'\n', &mut skipped)?;
    }
    Ok(offset)
}

/// Up to `count` bytes from `offset`.
fn read_bytes(path: &Path, offset: usize, count: usize) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset as u64))?;
    let mut out = Vec::new();
    file.take(count as u64).read_to_end(&mut out)?;
    Ok(out)
}

fn read_text(path: &Path, offset: usize, max_chars: usize) -> Result<String, String> {
    // No character is longer than 4 bytes.
    let want = (max_chars * 4).max(4096);
    let raw = read_bytes(path, offset, want).map_err(failed(path))?;
    let whole = raw.len() < want;
    let text = match std::str::from_utf8(&raw) {
        Ok(text) => text,
        // The last character continues after what was read.
        Err(error) if error.error_len().is_none() && !whole => {
            std::str::from_utf8(&raw[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(error) => return Err(not_utf8(offset + error.valid_up_to())),
    };
    Ok(text.chars().take(max_chars).collect())
}

#[derive(Clone, Debug, Serialize)]
pub struct Page {
    pub snap: Snapshot,
    pub text: String,
    pub first_line: usize,
    pub last_line: usize,
    pub start: usize,
    pub end: usize,
    pub starts_mid_line: bool,
    pub ends_mid_line: bool,
    pub next_cursor: Option<String>,
}

/// Which page: `start_line` from 1, or below 0 from the end; or a cursor.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Wanted {
    pub start_line: Option<i64>,
    pub cursor: Option<String>,
    pub max_chars: usize,
    pub max_lines: Option<usize>,
}

pub fn read_page(path: &Path, wanted: &Wanted) -> Result<Page, String> {
    let snap = snapshot(path)?;
    if let Some(refused) = sniff_binary(&snap.head) {
        return Err(refused);
    }
    let read = failed(path);
    let (start, line, mid) = match wanted.cursor.as_deref().filter(|cursor| !cursor.is_empty()) {
        Some(cursor) => {
            let (offset, line) = parse_cursor(cursor, &snap)?;
            let mid = offset > 0 && read_bytes(path, offset - 1, 1).map_err(&read)? != b"\n";
            (offset, line, mid)
        }
        None => {
            let line = match wanted.start_line.unwrap_or(1) {
                0 => 1,
                back if back < 0 => (snap.lines as i64 + back + 1).max(1),
                line => line,
            };
            if line > snap.lines.max(1) as i64 {
                return Err(format!(
                    "start_line {line} is past the end: `{}` has {} lines.",
                    path.display(),
                    grouped(snap.lines as u64)
                ));
            }
            let line = line as usize;
            (offset_of_line(path, line).map_err(&read)?, line, false)
        }
    };
    let mut text = read_text(path, start, wanted.max_chars)?;
    if let Some(lines) = wanted.max_lines.filter(|lines| *lines > 0)
        && let Some((at, _)) = text.match_indices('\n').nth(lines - 1)
    {
        text.truncate(at + 1);
    }
    if start + text.len() < snap.size && !text.ends_with('\n') {
        // Only a line that is longer than the page is cut.
        if let Some(at) = text.rfind('\n') {
            text.truncate(at + 1);
        }
    }
    let end = start + text.len();
    let breaks = text.matches('\n').count();
    let more = end < snap.size;
    let last = if text.is_empty() {
        line - 1
    } else {
        line + breaks - usize::from(text.ends_with('\n'))
    };
    Ok(Page {
        next_cursor: more.then(|| make_cursor(&snap, end, line + breaks)),
        ends_mid_line: more && !text.is_empty() && !text.ends_with('\n'),
        starts_mid_line: mid,
        first_line: line,
        last_line: last,
        start,
        end,
        text,
        snap,
    })
}

/// A Markdown fence longer than any run of backticks in the text.
#[must_use]
pub fn fence_for(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat((longest + 1).max(3))
}

/// Each line with its number; one that continues from the page before has a
/// `+` instead.
#[must_use]
pub fn number_lines(text: &str, first: usize, continues: bool) -> String {
    let mut out = String::new();
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let mark = if i == 0 && continues {
            "+".into()
        } else {
            (first + i).to_string()
        };
        let _ = write!(out, "{mark:>6}\t{line}");
    }
    out
}

#[must_use]
pub fn format_page(page: &Page, line_numbers: bool) -> String {
    let snap = &page.snap;
    let head = format!(
        "`{}` · {} · {} · sha256 {}",
        snap.path.display(),
        plural(snap.size, "byte"),
        plural(snap.lines, "line"),
        snap.sha256
    );
    if page.text.is_empty() {
        let rest = if snap.size == 0 {
            "Nothing to show here: the file is empty."
        } else {
            "Nothing left: this is the end of the file."
        };
        return format!("{head}\n{rest}");
    }
    let number = |line: usize| grouped(line as u64);
    let mut notes = Vec::new();
    if page.starts_mid_line {
        notes.push(format!(
            "continuing line {} from the previous page",
            number(page.first_line)
        ));
    }
    if page.ends_mid_line {
        notes.push(format!(
            "line {} is longer than the page and continues on the next one",
            number(page.last_line)
        ));
    }
    let notes = if notes.is_empty() {
        String::new()
    } else {
        format!(" ({})", notes.join("; "))
    };
    let numbered;
    let body = if line_numbers {
        numbered = number_lines(&page.text, page.first_line, page.starts_mid_line);
        &numbered
    } else {
        &page.text
    };
    let fence = fence_for(body);
    let tail = page.next_cursor.as_ref().map_or_else(
        || "End of file.".into(),
        |cursor| {
            let left = grouped((snap.size - page.end) as u64);
            format!("Not the end: {left} bytes left. Next page: fs_read with cursor=\"{cursor}\".")
        },
    );
    // Only the page's own last line break goes; empty lines before it stay.
    let body = body.strip_suffix('\n').unwrap_or(body);
    let (first, last, lines) = (
        number(page.first_line),
        number(page.last_line),
        number(snap.lines),
    );
    format!("{head}\nLines {first}–{last} of {lines}{notes}\n{fence}\n{body}\n{fence}\n{tail}")
}

// Writing ------------------------------------------------------------------

/// Refuses unless the file is what the caller read last.
pub fn check_expected(
    path: &Path,
    current: Option<&[u8]>,
    expected: Option<&str>,
) -> Result<(), String> {
    let Some(want) = expected.map(|expected| expected.trim().to_lowercase()) else {
        return Ok(());
    };
    let path = path.display();
    if want.len() < 12 || !want.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(
            "expected_sha256 must be the file's SHA-256 in hex (at least the first 12 \
                    digits), as fs_read or fs_edit reported it."
                .into(),
        );
    }
    let Some(current) = current else {
        return Err(format!(
            "Conflict: `{path}` does not exist, so it is not the file with sha256 {want}. Nothing \
             was written."
        ));
    };
    let have = sha256_of(current);
    if !have.starts_with(&want) {
        return Err(format!(
            "Conflict: `{path}` changed since it was read (sha256 is now {have}, expected {want}). \
             Nothing was written; read it again and redo the change."
        ));
    }
    Ok(())
}

/// The file's bytes; none when there is no file.
pub fn current(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// The mode a file has, or the one that a new file gets.
#[must_use]
pub fn file_mode(path: &Path) -> u32 {
    fs::metadata(path).map_or_else(
        |_| {
            // Reading the umask is only possible by setting it.
            let mask = rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
            rustix::process::umask(mask);
            0o666 & !mask.as_raw_mode()
        },
        |info| info.permissions().mode() & 0o7777,
    )
}

/// A new, private file beside `path`: `.<name>.<random><suffix>`.
pub fn temporary(path: &Path, suffix: &str) -> io::Result<(File, PathBuf)> {
    let mut random = [0; 6];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let place = path.with_file_name(format!(".{name}.{}{suffix}", hex(&random)));
    let mut options = OpenOptions::new();
    Ok((
        options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&place)?,
        place,
    ))
}

/// Replaces `path` in one step. `before` is what the change is based on: when
/// the file has anything else by now, nothing is written.
pub fn write(
    path: &Path,
    data: &[u8],
    expected: Option<&str>,
    before: Option<&[u8]>,
) -> Result<(), String> {
    let failed = |error: io::Error| format!("{}: {}", path.display(), reason(&error));
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    let mode = file_mode(path);
    let (mut file, new) = temporary(path, ".pcbridge-tmp").map_err(failed)?;
    let replace = || -> Result<(), String> {
        file.write_all(data)
            .and_then(|()| file.sync_all())
            .map_err(failed)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(mode)).map_err(failed)?;
        let now = current(path).map_err(failed)?;
        if before.is_some() && now.as_deref() != before {
            let now = now.map_or("missing".into(), |now| sha256_of(&now));
            return Err(format!(
                "Conflict: `{}` changed while this edit was being made (sha256 is now {now}). \
                 Nothing was written; read it again and redo the change.",
                path.display()
            ));
        }
        check_expected(path, now.as_deref(), expected)?;
        fs::rename(&new, path).map_err(failed)
    };
    let mut replace = replace;
    let done = replace();
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

// Editing ------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct Edit {
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    pub replace_all: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Edited {
    #[serde(skip)]
    pub before: Vec<u8>,
    #[serde(skip)]
    pub after: Vec<u8>,
    pub replacements: usize,
    /// The first and the last line of each change.
    pub lines: Vec<(usize, usize)>,
    pub diff: String,
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn not_found(text: &str, old: &str, number: usize) -> String {
    let flat = |text: &str| text.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let (old, text) = (flat(old.trim()), flat(text));
    let near = text.find(&old).filter(|_| !old.is_empty());
    let hint = near.map_or(String::new(), |at| {
        format!(
            " It does appear near line {} with different indentation or trailing spaces; copy the \
             text exactly as fs_read shows it.",
            grouped(line_of(&text, at) as u64)
        )
    });
    format!("Edit {number}: old_text was not found, so nothing was changed.{hint}")
}

/// The file's text with the edits made, one after the other. Writes nothing.
pub fn apply_edits(path: &Path, edits: &[Edit]) -> Result<Edited, String> {
    if edits.is_empty() {
        return Err("Give old_text and new_text, or a list of edits.".into());
    }
    let name = path.display();
    let raw = current(path).map_err(failed(path))?;
    let before = raw.ok_or_else(|| format!("File not found: {name}. Create it with fs_write."))?;
    let text = decode_text(before.clone())
        .map_err(|refused| format!("`{name}` cannot be edited: {refused}."))?;
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", text.as_str()),
    };
    let mut body = body.to_owned();
    // A model sends "\n". When every line ends with "\r\n", so do its texts.
    let ends = body.matches("\r\n").count();
    let windows = ends > 0 && ends == body.matches('\n').count();
    let own = |text: &str| {
        if windows {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text.to_owned()
        }
    };
    let (mut replacements, mut lines) = (0, Vec::new());
    for (i, edit) in edits.iter().enumerate() {
        let number = i + 1;
        if edit.old_text.is_empty() {
            return Err(format!(
                "Edit {number}: old_text is empty; use fs_write to create or append."
            ));
        }
        let (old, new) = (own(&edit.old_text), own(&edit.new_text));
        let places: Vec<usize> = body.match_indices(&old).map(|(at, _)| at).collect();
        let Some(first) = places.first() else {
            return Err(not_found(&body, &old, number));
        };
        if places.len() > 1 && !edit.replace_all {
            let shown = places
                .iter()
                .take(10)
                .map(|at| grouped(line_of(&body, *at) as u64));
            return Err(format!(
                "Edit {number}: old_text matches {} places (lines {}), so nothing was changed. \
                 Include more surrounding lines to make it unique, or set replace_all to change \
                 every one.",
                places.len(),
                shown.collect::<Vec<_>>().join(", ")
            ));
        }
        let line = line_of(&body, *first);
        lines.push((line, line + new.matches('\n').count()));
        replacements += places.len();
        body = body.replace(&old, &new);
    }
    let after = format!("{bom}{body}");
    let diff = TextDiff::from_lines(&text, &after);
    let diff = diff
        .unified_diff()
        .context_radius(2)
        .missing_newline_hint(false)
        .header(&format!("{name} (before)"), &format!("{name} (after)"))
        .to_string();
    Ok(Edited {
        before,
        after: after.into_bytes(),
        replacements,
        lines,
        diff,
    })
}

/// A diff that is too long, up to the end of a line.
#[must_use]
pub fn trim_diff(diff: &str, limit: usize) -> String {
    let count = diff.chars().count();
    if count <= limit {
        return diff.to_owned();
    }
    let part: String = diff.chars().take(limit).collect();
    let part = part.rfind('\n').map_or(part.as_str(), |at| &part[..=at]);
    format!(
        "{part}…(diff truncated: {} characters)\n",
        grouped(count as u64)
    )
}

// Any bytes, as base64 -------------------------------------------------------

/// How many bytes a base64 page of so many characters holds.
#[must_use]
pub fn chunk_bytes(max_chars: usize) -> usize {
    (max_chars / 4 * 3).max(3)
}

#[derive(Clone, Debug, Serialize)]
pub struct Chunk {
    pub snap: Snapshot,
    pub data: Vec<u8>,
    pub start: usize,
    pub next_cursor: Option<String>,
}

pub fn read_chunk(path: &Path, cursor: Option<&str>, max_chars: usize) -> Result<Chunk, String> {
    let snap = snapshot(path)?;
    let start = match cursor.filter(|cursor| !cursor.is_empty()) {
        Some(cursor) => parse_cursor(cursor, &snap)?.0,
        None => 0,
    };
    let data = read_bytes(path, start, chunk_bytes(max_chars)).map_err(failed(path))?;
    let end = start + data.len();
    let next_cursor = (end < snap.size).then(|| make_cursor(&snap, end, 1));
    Ok(Chunk {
        snap,
        data,
        start,
        next_cursor,
    })
}

#[must_use]
pub fn format_chunk(chunk: &Chunk) -> String {
    let snap = &chunk.snap;
    let binary = || sniff_binary(&snap.head).map(|_| "binary data");
    let kind = binary_label(&snap.head).or_else(binary).unwrap_or("text");
    let size = plural(snap.size, "byte");
    let head = format!(
        "`{}` · {size} · {kind} · sha256 {}",
        snap.path.display(),
        snap.sha256
    );
    if snap.size == 0 {
        return format!("{head}\nNothing to show here: the file is empty.");
    }
    let number = |n: usize| grouped(n as u64);
    let text = STANDARD.encode(&chunk.data);
    let end = chunk.start + chunk.data.len();
    let tail = chunk.next_cursor.as_ref().map_or_else(
        || "End of file. The decoded chunks, joined in order, have the sha256 above.".to_owned(),
        |cursor| {
            let left = snap.size - end;
            let calls = left.div_ceil(chunk.data.len().max(1));
            format!(
                "Not the end: {} bytes left (about {} more call(s) of this size). Next chunk: \
                 fs_read with encoding=\"base64\" and cursor=\"{cursor}\". The decoded chunks, \
                 joined in order, have the sha256 above.",
                number(left),
                number(calls)
            )
        },
    );
    format!(
        "{head}\nBytes {}–{} of {} as base64 ({} characters) · chunk sha256 {}\n```base64\n{text}\n\
         ```\n{tail}",
        number(chunk.start),
        number(end.saturating_sub(1)),
        number(snap.size),
        number(text.len()),
        sha256_of(&chunk.data)
    )
}

// Pictures -------------------------------------------------------------------

/// The Anthropic API scales a longer edge above 1568 pixels itself and takes no
/// more than 5 MB of base64.
const IMAGE_LONG_EDGE: u32 = 1568;
const IMAGE_MAX_BYTES: usize = 3_500_000;

/// The picture format a file has, when it can be shown.
#[must_use]
pub fn image_format(head: &[u8]) -> Option<(ImageFormat, &'static str)> {
    Some(match binary_label(head)? {
        "PNG image" => (ImageFormat::Png, "image/png"),
        "JPEG image" => (ImageFormat::Jpeg, "image/jpeg"),
        "GIF image" => (ImageFormat::Gif, "image/gif"),
        "WebP image" => (ImageFormat::WebP, "image/webp"),
        _ => return None,
    })
}

pub struct Preview {
    pub data: Vec<u8>,
    pub mime: &'static str,
    pub note: String,
}

/// The picture as it is when it is small enough, else scaled down.
pub fn image_preview(path: &Path, snap: &Snapshot) -> Result<Preview, String> {
    let (format, mime) = image_format(&snap.head).ok_or("it is no picture that can be shown")?;
    let raw = fs::read(path).map_err(failed(path))?;
    let broken = |error| format!("the picture cannot be read: {error}");
    let picture = image::load_from_memory_with_format(&raw, format).map_err(broken)?;
    let (width, height) = (picture.width(), picture.height());
    if width.max(height) <= IMAGE_LONG_EDGE && raw.len() <= IMAGE_MAX_BYTES {
        return Ok(Preview {
            data: raw,
            mime,
            note: format!("{width}x{height}, shown as it is"),
        });
    }
    let edge = IMAGE_LONG_EDGE.min(width.max(height));
    let small = picture.resize(edge, edge, image::imageops::FilterType::Lanczos3);
    let mut data = Cursor::new(Vec::new());
    let mime = if small.color().has_alpha() {
        small
            .write_to(&mut data, ImageFormat::Png)
            .map_err(broken)?;
        "image/png"
    } else {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 85);
        small
            .to_rgb8()
            .write_with_encoder(encoder)
            .map_err(broken)?;
        "image/jpeg"
    };
    let note = format!(
        "{width}x{height}, shown scaled to {}x{}; the file itself is unchanged, and \
         encoding=\"base64\" gives its exact bytes",
        small.width(),
        small.height()
    );
    Ok(Preview {
        data: data.into_inner(),
        mime,
        note,
    })
}

// Uploads in chunks ------------------------------------------------------------

/// Where the chunks of an upload wait until all are there.
#[must_use]
pub fn staging_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.pcbridge-upload"))
}

pub fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let text: String = text.split_whitespace().collect();
    STANDARD
        .decode(text)
        .map_err(|_| "content_base64 is not valid base64.".into())
}

fn full_hash(value: &str, name: &str) -> Result<String, String> {
    let value = value.trim().to_lowercase();
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(value);
    }
    Err(format!("{name} must be a SHA-256 of 64 hex digits."))
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Part {
    pub offset: i64,
    pub chunk_sha256: String,
    /// Given with the last chunk: the hash of the whole file.
    pub final_sha256: Option<String>,
    pub expected: Option<String>,
    pub create_only: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Uploaded {
    pub path: PathBuf,
    pub staged: usize,
    pub done: bool,
    pub sha256: Option<String>,
}

/// Adds one chunk, and puts the file in place with the last one. Each chunk's
/// own hash is checked first: a model that copies base64 changed one character
/// in its fifth chunk (measured), and with only the last hash that would be
/// known one whole upload later.
pub fn upload_chunk(path: &Path, data: &[u8], part: &Part) -> Result<Uploaded, String> {
    let failed = |error: io::Error| format!("{}: {}", path.display(), reason(&error));
    let stage = staging_path(path);
    let have = fs::metadata(&stage).ok().map(|info| info.len() as usize);
    let offset =
        usize::try_from(part.offset).map_err(|_| "offset must be 0 or more.".to_owned())?;
    let want = full_hash(&part.chunk_sha256, "chunk_sha256")?;
    let got = sha256_of(data);
    let number = |n: usize| grouped(n as u64);
    if got != want {
        return Err(format!(
            "The chunk at offset {} arrived as {} bytes with sha256 {got}, not {want}: it was \
             changed or cut short on the way. Nothing was staged; send this chunk again, \
             unchanged, with offset={offset}.",
            number(offset),
            number(data.len())
        ));
    }
    let last = part.final_sha256.as_deref();
    let last = last
        .map(|hash| full_hash(hash, "final_sha256"))
        .transpose()?;
    if offset > 0 && have != Some(offset) {
        let staged = have.map_or("nothing is staged".into(), |have| {
            format!("{} bytes are staged", number(have))
        });
        return Err(format!(
            "Chunk out of order: {staged} for `{}`, so the next chunk must have offset={}. Send \
             offset=0 to start the upload over.",
            path.display(),
            have.unwrap_or(0)
        ));
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).mode(0o600);
    let options = if offset == 0 {
        options.write(true).truncate(true)
    } else {
        options.append(true)
    };
    let mut file = options.open(&stage).map_err(failed)?;
    file.write_all(data)
        .and_then(|()| file.sync_all())
        .map_err(failed)?;
    let staged = offset + data.len();
    let Some(want) = last else {
        return Ok(Uploaded {
            path: path.into(),
            staged,
            done: false,
            sha256: None,
        });
    };
    let discard = |error: String| {
        let _ = fs::remove_file(&stage);
        error
    };
    let got = snapshot(&stage)?.sha256;
    if got != want {
        return Err(discard(format!(
            "The {} uploaded bytes have sha256 {got}, not {want}; `{}` was not changed and the \
             upload was discarded. Start again with offset=0.",
            number(staged),
            path.display()
        )));
    }
    let current = current(path).map_err(failed)?;
    if part.create_only && current.is_some() {
        let error = format!(
            "`{}` already exists; the upload was discarded.",
            path.display()
        );
        return Err(discard(error));
    }
    check_expected(path, current.as_deref(), part.expected.as_deref()).map_err(discard)?;
    let mode = fs::Permissions::from_mode(file_mode(path));
    fs::set_permissions(&stage, mode)
        .and_then(|()| fs::rename(&stage, path))
        .map_err(failed)?;
    Ok(Uploaded {
        path: path.into(),
        staged,
        done: true,
        sha256: Some(got),
    })
}

// Searching --------------------------------------------------------------------

/// `./path:line:text` for each line below `root` that matches, for a computer
/// that has neither ripgrep nor grep. Binary files and hidden directories are
/// left out, as they do. What is no regular expression is searched as text.
#[must_use]
pub fn search(root: &Path, query: &str, limit: usize) -> String {
    let pattern = Regex::new(query).or_else(|_| Regex::new(&regex::escape(query)));
    let Ok(pattern) = pattern else {
        return String::new();
    };
    let mut hits = Vec::new();
    search_in(root, root, &pattern, limit, &mut hits);
    hits.join("\n")
}

fn search_in(root: &Path, folder: &Path, query: &Regex, limit: usize, hits: &mut Vec<String>) {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut entries: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
    entries.sort();
    let (folders, files): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|path| path.is_dir() && !path.is_symlink());
    for path in files.iter().filter(|path| path.is_file()) {
        let Ok(raw) = fs::read(path) else {
            continue;
        };
        if raw.iter().take(HEAD).any(|byte| *byte == 0) {
            continue;
        }
        let name = path.strip_prefix(root).unwrap_or(path).display();
        for (i, line) in String::from_utf8_lossy(&raw).lines().enumerate() {
            if query.is_match(line) {
                let line: String = line.chars().take(500).collect();
                hits.push(format!("./{name}:{}:{line}", i + 1));
                if hits.len() >= limit {
                    return;
                }
            }
        }
    }
    for path in folders {
        let hidden = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'));
        if !hidden && hits.len() < limit {
            search_in(root, &path, query, limit, hits);
        }
    }
}

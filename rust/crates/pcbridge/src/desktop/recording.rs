//! Recordings on disk: the limits, the list, and what moved in one.
//!
//! The native helper records and ends a recording at its limits by itself. Each
//! is a folder, `recordings/<id>/`, with `recording.json` (what was asked and
//! how it ended), `index.jsonl` (a line for each frame) and `frames.bin`. They
//! are deleted with the screenshots, after `[desktop] shot_keep_hours`.
//!
//! A frame shows the past. It gets no shot id, so nothing can be clicked by it.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::capture::changed;
use super::frames::{self, Scope};
use super::session::Kind;
use crate::config::Config;
use crate::jobs::now;

/// A longer one asks for `recording_long_fps` instead of every frame: 2 GB are
/// full after 18 minutes of ordinary work otherwise.
const SHORT_SECONDS: u64 = 120;
/// How long a call may wait for a recording to end.
pub const WAIT_SECONDS: u64 = 95;
/// And after that for its files.
pub const WAIT_FILES: u64 = 5;
pub const KEY_FRAMES: usize = 4;
/// The most frames a second where they are asked for one by one.
pub const POLLED_FPS: u32 = 30;

/// Whether this desktop has a screen history and recordings.
#[must_use]
pub const fn is_possible(kind: Kind) -> bool {
    !matches!(kind, Kind::Unknown)
}

/// Whether its frames are asked for one by one. GNOME sends a stream.
#[must_use]
pub const fn is_polled(kind: Kind) -> bool {
    is_possible(kind) && !matches!(kind, Kind::Gnome)
}

fn end_reason(code: &str) -> Option<&'static str> {
    Some(match code {
        "DURATION" => "the duration ran out",
        "CEILING" => "it reached the longest a recording may run",
        "SIZE_LIMIT" => "it reached the size limit of one recording",
        "TOTAL_LIMIT" => "all recordings together reached their size limit",
        "DISK_FLOOR" => "the disk's free space fell to the floor",
        "REQUESTED" => "it was stopped",
        "REVOKED" | "GRANT_REQUIRED" => "the desktop grant closed",
        "HELPER_STOPPED" => "the desktop grant closed (or the server stopped)",
        "SCREEN_LOCKED" => "the screen locked",
        "LOCK_STATE_UNKNOWN" => "the screen lock state became unknown",
        "STREAM_ENDED" => "the screen share stopped",
        "DISPLAY_CHANGED" => "the display layout changed",
        "CLIP" => "a clip of the screen history",
        "INTERRUPTED" => "the helper ended without completing it",
        _ => return None,
    })
}

/// How a recording ended, from the `end` of its summary.
#[must_use]
pub fn end_text(end: &Json) -> String {
    if !end.is_object() {
        return String::new();
    }
    let code = end["code"].as_str().unwrap_or_default();
    let reason = end_reason(code).or(end["message"].as_str()).unwrap_or(code);
    format!("{reason} (`{code}`)")
}

#[must_use]
pub fn folder(cfg: &Config) -> PathBuf {
    cfg.state_dir.join("recordings")
}

/// `rec-1702000000-a1b2`, or `clip-` for one of the history.
#[must_use]
pub fn is_id(id: &str) -> bool {
    let rest = id.strip_prefix("rec-").or_else(|| id.strip_prefix("clip-"));
    let Some((time, random)) = rest.and_then(|rest| rest.split_once('-')) else {
        return false;
    };
    let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    !time.is_empty()
        && time.bytes().all(|b| b.is_ascii_digit())
        && random.len() == 4
        && random.bytes().all(is_hex)
}

/// The rate when none is given; 0 is every frame.
#[must_use]
pub fn default_fps(cfg: &Config, seconds: Option<u64>) -> i64 {
    match seconds {
        Some(seconds) if seconds <= SHORT_SECONDS => cfg.desktop.recording_fps,
        _ => cfg.desktop.recording_long_fps,
    }
}

/// The frames in the order they were written. A last line that a crash cut off
/// is left out, and so is what a clip has from before it.
#[must_use]
pub fn read_index(folder: &Path) -> Vec<Json> {
    let text = fs::read(folder.join("index.jsonl")).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let lines = text.lines().map_while(|line| {
        serde_json::from_str::<Json>(line)
            .ok()
            .filter(Json::is_object)
    });
    let is_before = |line: &Json| !matches!(line["before"], Json::Null | Json::Bool(false));
    lines
        .filter(|line| !is_before(line))
        .take(200_000)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub folder: PathBuf,
    pub summary: Json,
    pub bytes: u64,
}

impl Saved {
    fn read(id: &str, folder: PathBuf) -> Self {
        let text = fs::read(folder.join("recording.json")).unwrap_or_default();
        let summary = serde_json::from_slice(&text).ok().filter(Json::is_object);
        let files = fs::read_dir(&folder).into_iter().flatten().flatten();
        let sizes = files.filter_map(|file| file.metadata().ok().filter(fs::Metadata::is_file));
        Self {
            id: id.into(),
            bytes: sizes.map(|info| info.len()).sum(),
            summary: summary.unwrap_or_else(|| json!({})),
            folder,
        }
    }

    /// When it began, in milliseconds; 0 when its summary does not say.
    #[must_use]
    pub fn started(&self) -> u64 {
        self.summary["started_wall_ms"].as_u64().unwrap_or(0)
    }
}

/// Every recording, the newest first. What pcbridge did not write is left
/// alone: another name, a link.
#[must_use]
pub fn list(cfg: &Config) -> Vec<Saved> {
    let entries = fs::read_dir(folder(cfg)).into_iter().flatten().flatten();
    let entries = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let mut found: Vec<Saved> = entries
        .filter_map(|entry| {
            let id = entry
                .file_name()
                .into_string()
                .ok()
                .filter(|id| is_id(id))?;
            Some(Saved::read(&id, entry.path()))
        })
        .collect();
    found.sort_by(|a, b| (b.started(), &b.id).cmp(&(a.started(), &a.id)));
    found
}

#[must_use]
pub fn find(cfg: &Config, id: &str) -> Option<Saved> {
    let path = folder(cfg).join(id);
    let is_folder = || fs::symlink_metadata(&path).is_ok_and(|info| info.is_dir());
    (is_id(id) && is_folder()).then(|| Saved::read(id, path))
}

/// Bytes that are free for this user where recordings go.
#[must_use]
pub fn free_bytes(cfg: &Config) -> Option<u64> {
    let folder = folder(cfg);
    let there = folder.ancestors().find(|path| path.exists())?;
    let info = rustix::fs::statvfs(there).ok()?;
    Some(info.f_bavail * info.f_frsize)
}

/// What the helper is told about the room on the disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Space {
    pub max_bytes: u64,
    /// What is left of the limit for all recordings.
    pub room_bytes: u64,
    pub min_free_bytes: u64,
    #[serde(skip)]
    pub used: u64,
    #[serde(skip)]
    pub free: Option<u64>,
    /// Why nothing can be recorded.
    #[serde(skip)]
    pub refusal: Option<String>,
}

pub(super) fn megabytes(number: i64) -> u64 {
    u64::try_from(number).unwrap_or(0) << 20
}

#[must_use]
pub fn space(cfg: &Config) -> Space {
    let desktop = &cfg.desktop;
    let used = list(cfg).iter().map(|recording| recording.bytes).sum();
    let total = megabytes(desktop.recording_total_max_mb);
    let floor = megabytes(desktop.recording_min_free_mb);
    let free = free_bytes(cfg);
    let refusal = if used >= total {
        Some(format!(
            "the recordings on disk take {}, the limit of `recording_total_max_mb` ({}): delete \
             old ones or wait for the sweep (`shot_keep_hours`)",
            bytes_text(used),
            bytes_text(total)
        ))
    } else {
        free.filter(|free| *free <= floor).map(|free| {
            format!(
                "the disk has {} free, at or below the floor of `recording_min_free_mb` ({})",
                bytes_text(free),
                bytes_text(floor)
            )
        })
    };
    Space {
        max_bytes: megabytes(desktop.recording_max_mb),
        room_bytes: (total.saturating_sub(used)).max(1),
        min_free_bytes: floor,
        used,
        free,
        refusal,
    }
}

/// Deletes recordings older than `shot_keep_hours`; 0 keeps all. One that runs
/// is never that old. How many went.
pub fn sweep(cfg: &Config, at: Option<f64>) -> usize {
    let hours = cfg.desktop.shot_keep_hours;
    if hours <= 0 {
        return 0;
    }
    let oldest = at.unwrap_or_else(now) - hours as f64 * 3600.0;
    let is_old = |recording: &Saved| {
        let began = recording.started() as f64 / 1000.0;
        let began = if began > 0.0 {
            Some(began)
        } else {
            changed(&recording.folder)
        };
        began.is_some_and(|began| began < oldest)
    };
    let old = list(cfg).into_iter().filter(is_old);
    old.filter(|recording| fs::remove_dir_all(&recording.folder).is_ok())
        .count()
}

/// `1.5 MB`.
#[must_use]
pub fn bytes_text(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < 3 {
        value /= 1024.0;
        unit += 1;
    }
    if unit < 2 {
        format!("{value:.0} {}", units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// What moved, one line for each burst: the cheapest way to see it.
#[must_use]
pub fn timeline(index: &[Json]) -> String {
    let bursts = frames::bursts(index, &Scope::default());
    if bursts.is_empty() {
        return "Nothing changed on the screen during the recording.".into();
    }
    let mut lines: Vec<String> = bursts
        .iter()
        .take(40)
        .map(|burst| format!("- {}", burst.describe("")))
        .collect();
    if bursts.len() > 40 {
        lines.push(format!("- … {} more burst(s)", bursts.len() - 40));
    }
    lines.join("\n")
}

/// The numbers of a few frames worth looking at: the first, the largest change
/// of the largest bursts, and the last.
#[must_use]
pub fn key_frames(index: &[Json], count: usize) -> Vec<u64> {
    let (Some(first), Some(last)) = (index.first(), index.last()) else {
        return Vec::new();
    };
    let mut bursts = frames::bursts(index, &Scope::default());
    bursts.sort_by_key(|burst| std::cmp::Reverse(burst.pixels));
    let mut chosen = vec![first];
    chosen.extend(
        bursts
            .iter()
            .map(|burst| burst.peak)
            .take(count.saturating_sub(2)),
    );
    chosen.push(last);
    chosen.sort_by(|a, b| frames::ms(a).total_cmp(&frames::ms(b)));
    let mut numbers: Vec<u64> = Vec::new();
    for number in chosen.into_iter().map(frames::number) {
        if number > 0 && !numbers.contains(&number) {
            numbers.push(number);
        }
    }
    numbers.truncate(count);
    numbers
}

/// One recording in a few lines, from its summary or the helper's answer.
#[must_use]
pub fn describe(summary: &Json, bytes: Option<u64>, frames: Option<usize>) -> String {
    let number = |name: &str| summary[name].as_u64();
    let text = |name: &str, or: &str| summary[name].as_str().unwrap_or(or).to_owned();
    let tracks = summary["tracks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let track = |track: &Json| {
        let part = if track["region"] == true {
            let area = track["desktop_rect"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let area: Vec<_> = area.iter().map(ToString::to_string).collect();
            format!(" region [{}]", area.join(", "))
        } else {
            String::new()
        };
        format!("monitor {}{part}", track["monitor"])
    };
    let shown: Vec<_> = tracks.iter().map(track).collect();
    let shown = if shown.is_empty() {
        "?".into()
    } else {
        shown.join(", ")
    };
    let rate = match number("fps").unwrap_or(0) {
        0 => "every frame".into(),
        fps => format!("about {fps} fps"),
    };
    let asked = match number("duration_s").filter(|seconds| *seconds > 0) {
        Some(seconds) => format!("{seconds} s"),
        None => format!(
            "until stopped (at most {} min)",
            number("max_seconds").unwrap_or(0) / 60
        ),
    };
    let ended = number("ended_wall_ms").zip(number("started_wall_ms"));
    let elapsed =
        number("elapsed_ms").or_else(|| ended.map(|(end, start)| end.saturating_sub(start)));
    let mut numbers = Vec::new();
    if let Some(elapsed) = elapsed {
        numbers.push(format!("{:.1} s recorded", elapsed as f64 / 1000.0));
    }
    if let Some(count) = frames
        .map(|count| count as u64)
        .or_else(|| number("frames"))
    {
        numbers.push(format!("{count} frame(s)"));
    }
    if let Some(bytes) = bytes.or_else(|| number("bytes")) {
        numbers.push(bytes_text(bytes));
    }
    if let Some(lost) = number("lost").filter(|lost| *lost > 0) {
        numbers.push(format!("{lost} skipped while compressing fell behind"));
    }
    let mut lines = vec![
        format!(
            "**{}** ({}) · {}",
            text("id", "?"),
            text("kind", "recording"),
            text("state", "?")
        ),
        format!("  {shown} · {rate} · {asked}"),
    ];
    if !numbers.is_empty() {
        lines.push(format!("  {}", numbers.join(" · ")));
    }
    if summary["end"].is_object() {
        lines.push(format!("  ended: {}", end_text(&summary["end"])));
    }
    lines.join("\n")
}

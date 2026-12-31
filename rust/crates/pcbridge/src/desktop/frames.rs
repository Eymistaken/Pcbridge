//! Which frames of a recording or of the screen history go into an answer, and
//! how large.
//!
//! An index has a line for each frame: `n`, `ms` since the source began,
//! `wall_ms`, `monitor`, `pixels` and `boxes` (what changed, on the canvas) and
//! `first`. A frame stays on the screen until the next one of its monitor:
//! nothing is sent while nothing is painted.
//!
//! A client refuses a whole answer that is too large, so there is a limit for
//! the number of pictures, their pixels and their bytes; more frames are
//! smaller ones.

use std::collections::BTreeMap;

use chrono::TimeZone as _;
use image::RgbImage;
use image::imageops;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::picture;

/// Pictures in one answer.
pub const MOST: usize = 12;
/// When the caller gives no number.
pub const USUAL: usize = 6;
/// Of all pictures together: four full screenshots.
const PIXELS: u64 = 4 * 1536 * 864;
const FRAME_BYTES: usize = 1_500_000;
/// Of all PNGs together; base64 adds a third.
const BYTES: usize = 6_000_000;
pub const SHEET_MOST: usize = 24;
const SHEET_EDGE: u32 = 2048;
const SHEET_PIXELS: u64 = 2048 * 1536;
/// The strip under each frame of a sheet.
const LABEL: u32 = 20;

/// Left, top, width, height on the canvas.
pub type Rect = [i32; 4];

fn rect(value: &Json) -> Option<Rect> {
    let values = value.as_array().filter(|values| values.len() == 4)?;
    let mut out = [0; 4];
    for (out, value) in out.iter_mut().zip(values) {
        *out = value.as_f64()? as i32;
    }
    (out[2] > 0 && out[3] > 0).then_some(out)
}

fn intersects(a: Rect, b: Rect) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer[0] <= inner[0]
        && outer[1] <= inner[1]
        && inner[0] + inner[2] <= outer[0] + outer[2]
        && inner[1] + inner[3] <= outer[1] + outer[3]
}

fn union(all: impl Iterator<Item = Rect>) -> Option<Rect> {
    let corners = all.map(|[x, y, w, h]| [x, y, x + w, y + h]).reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    corners.map(|[x, y, right, bottom]| [x, y, right - x, bottom - y])
}

fn area_text(area: Rect) -> String {
    format!("[{}]", area.map(|value| value.to_string()).join(", "))
}

#[must_use]
pub fn ms(line: &Json) -> f64 {
    line["ms"].as_f64().unwrap_or(0.0)
}
#[must_use]
pub fn number(line: &Json) -> u64 {
    line["n"].as_u64().unwrap_or(0)
}
#[must_use]
pub fn monitor_of(line: &Json) -> u32 {
    line["monitor"].as_u64().unwrap_or(0) as u32
}
fn pixels(line: &Json) -> u64 {
    line["pixels"].as_u64().unwrap_or(0)
}
fn boxes(line: &Json) -> impl Iterator<Item = Rect> {
    line["boxes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(rect)
}
fn is_first(line: &Json) -> bool {
    !matches!(line["first"], Json::Null | Json::Bool(false))
}

/// Which frames count: those of these monitors, all when there is none; and a
/// change only when it touches the region.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub region: Option<Rect>,
    pub monitors: Vec<u32>,
}

impl Scope {
    #[must_use]
    pub fn holds(&self, line: &Json) -> bool {
        self.monitors.is_empty() || self.monitors.contains(&monitor_of(line))
    }

    /// Something in here changed with this frame.
    #[must_use]
    pub fn changed(&self, line: &Json) -> bool {
        !is_first(line)
            && pixels(line) > 0
            && self.holds(line)
            && self
                .region
                .is_none_or(|region| boxes(line).any(|area| intersects(area, region)))
    }
}

/// Where each monitor of a source is.
pub type Areas = BTreeMap<u32, Rect>;

/// From the `monitors` of the history (`index`) or the `tracks` of a recording
/// (`monitor`).
#[must_use]
pub fn areas_of(entries: &[Json], key: &str) -> Areas {
    let mut areas = Areas::new();
    for entry in entries {
        if let (Some(number), Some(area)) = (entry[key].as_u64(), rect(&entry["desktop_rect"])) {
            areas.entry(number as u32).or_insert(area);
        }
    }
    areas
}

/// The scope of a region or a monitor. A region that was not recorded is an
/// error: an empty answer would read as "nothing moved".
pub fn scope_for(
    areas: &Areas,
    region: Option<Rect>,
    monitor: Option<u32>,
) -> Result<Scope, String> {
    let known: Vec<_> = areas
        .iter()
        .map(|(number, area)| format!("monitor {number}: {}", area_text(*area)))
        .collect();
    let known = known.join(", ");
    if let Some(region) = region {
        if let Some((number, _)) = areas.iter().find(|(_, area)| contains(**area, region)) {
            return Ok(Scope {
                region: Some(region),
                monitors: vec![*number],
            });
        }
        let region_text = area_text(region);
        return Err(if areas.values().any(|area| intersects(*area, region)) {
            format!(
                "the region {region_text} crosses the edge of what was recorded ({known}): give \
                 one inside a single monitor"
            )
        } else {
            format!("the region {region_text} lies outside what was recorded ({known})")
        });
    }
    match monitor {
        None => Ok(Scope::default()),
        Some(monitor) if areas.contains_key(&monitor) => Ok(Scope {
            region: None,
            monitors: vec![monitor],
        }),
        Some(monitor) => Err(format!("monitor {monitor} is not in this source ({known})")),
    }
}

/// The lines from `start` to `end`, both open without a value.
#[must_use]
pub fn window(index: &[Json], start: Option<f64>, end: Option<f64>) -> Vec<Json> {
    let inside = |line: &&Json| {
        start.is_none_or(|start| ms(line) >= start) && end.is_none_or(|end| ms(line) <= end)
    };
    index.iter().filter(inside).cloned().collect()
}

/// The frame that this monitor showed at this time: the last one before it, or
/// the first of all.
fn shown_at(index: &[Json], at: f64, monitor: u32) -> Option<&Json> {
    let mine = || index.iter().filter(|line| monitor_of(line) == monitor);
    let by_time = |a: &&Json, b: &&Json| ms(a).total_cmp(&ms(b));
    let before = mine().filter(|line| ms(line) <= at).max_by(by_time);
    before.or_else(|| mine().min_by(by_time))
}

/// A frame for the answer, and why this one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub line: Json,
    pub why: String,
}

/// What was shown at each of these times on each monitor.
#[must_use]
pub fn at_times(index: &[Json], times: &[f64], scope: &Scope) -> Vec<Pick> {
    let mut monitors = scope.monitors.clone();
    if monitors.is_empty() {
        monitors = index.iter().map(monitor_of).collect();
    }
    monitors.sort_unstable();
    monitors.dedup();
    let picks = times.iter().flat_map(|at| {
        monitors.iter().filter_map(move |monitor| {
            let line = shown_at(index, *at, *monitor)?;
            let seconds = at / 1000.0;
            let why = if ms(line) <= *at {
                format!("shown at {seconds:.3} s")
            } else {
                format!("the first frame ({seconds:.3} s is before it)")
            };
            Some(Pick {
                line: line.clone(),
                why,
            })
        })
    });
    picks.collect()
}

/// `count` of them evenly, with the first and the last.
fn spread<T: Copy>(items: &[T], count: usize) -> Vec<T> {
    if items.len() <= count {
        return items.to_vec();
    }
    match count {
        0 => Vec::new(),
        1 => vec![items[0]],
        _ => {
            let step = (items.len() - 1) as f64 / (count - 1) as f64;
            (0..count)
                .map(|i| items[(i as f64 * step).round_ties_even() as usize])
                .collect()
        }
    }
}

/// Frames spread over a range that `window` cut out.
#[must_use]
pub fn in_range(index: &[Json], scope: &Scope, count: usize) -> Vec<Pick> {
    let lines: Vec<&Json> = index.iter().filter(|line| scope.holds(line)).collect();
    let pick = |line: &Json| Pick {
        line: line.clone(),
        why: "evenly spread".into(),
    };
    spread(&lines, count).into_iter().map(pick).collect()
}

/// Changes of one monitor with less than a quarter of a second between them.
#[derive(Clone, Debug, Serialize)]
pub struct Burst<'a> {
    pub monitor: u32,
    pub start_ms: f64,
    pub end_ms: f64,
    pub frames: usize,
    /// The largest change.
    pub pixels: u64,
    pub lost: u64,
    pub area: Option<Rect>,
    pub first: &'a Json,
    pub last: &'a Json,
    pub peak: &'a Json,
}

impl Burst<'_> {
    fn span(&self) -> String {
        let (start, end) = (self.start_ms / 1000.0, self.end_ms / 1000.0);
        if self.frames == 1 {
            format!("{start:.3} s")
        } else {
            format!("{start:.3}-{end:.3} s")
        }
    }

    /// One line; `when` comes after the time.
    #[must_use]
    pub fn describe(&self, when: &str) -> String {
        let area = self
            .area
            .map_or_else(String::new, |area| format!(" in {}", area_text(area)));
        let lost = match self.lost {
            0 => String::new(),
            lost => format!(", {lost} frame(s) skipped"),
        };
        format!(
            "{}{when} · monitor {} · {} frame(s), up to {} px changed{area}{lost}",
            self.span(),
            self.monitor,
            self.frames,
            self.pixels
        )
    }
}

/// What changed in this scope. A frame with a time below 0 was painted before
/// the clip that begins with it.
#[must_use]
pub fn bursts<'a>(index: &'a [Json], scope: &Scope) -> Vec<Burst<'a>> {
    let mut found: Vec<Burst<'a>> = Vec::new();
    let mut open: BTreeMap<u32, usize> = BTreeMap::new();
    for line in index
        .iter()
        .filter(|line| scope.changed(line) && ms(line) >= 0.0)
    {
        let (at, monitor) = (ms(line), monitor_of(line));
        let current = open
            .get(&monitor)
            .copied()
            .filter(|i| at - found[*i].end_ms <= 250.0);
        let i = current.unwrap_or_else(|| {
            found.push(Burst {
                monitor,
                start_ms: at,
                end_ms: at,
                frames: 0,
                pixels: 0,
                lost: 0,
                area: None,
                first: line,
                last: line,
                peak: line,
            });
            open.insert(monitor, found.len() - 1);
            found.len() - 1
        });
        let burst = &mut found[i];
        burst.end_ms = at;
        burst.last = line;
        burst.frames += 1;
        burst.lost += line["lost"].as_u64().unwrap_or(0);
        if pixels(line) > pixels(burst.peak) {
            burst.peak = line;
        }
        burst.pixels = pixels(burst.peak);
        burst.area = union(burst.area.into_iter().chain(boxes(line)));
    }
    found.sort_by(|a, b| {
        a.start_ms
            .total_cmp(&b.start_ms)
            .then(a.monitor.cmp(&b.monitor))
    });
    found
}

/// The frames where something changed, at most `count`, in time order: the one
/// before the first change, the largest change of each burst, where each settled,
/// and then more from within, since two frames of an animation show little.
#[must_use]
pub fn changes(index: &[Json], scope: &Scope, count: usize) -> Vec<Pick> {
    let bursts = bursts(index, scope);
    let mut chosen: BTreeMap<u64, Pick> = BTreeMap::new();
    let mut take = |line: &Json, why: String| {
        if chosen.len() < count {
            chosen.entry(number(line)).or_insert_with(|| Pick {
                line: line.clone(),
                why,
            });
        }
        chosen.len()
    };
    let Some(first) = bursts.first() else {
        return Vec::new();
    };
    let earlier = |line: &&Json| monitor_of(line) == first.monitor && ms(line) < first.start_ms;
    if let Some(line) = index.iter().rfind(earlier).filter(|_| count > 1) {
        take(line, "before the first change".into());
    }
    let mut largest: Vec<&Burst> = bursts.iter().collect();
    largest.sort_by_key(|burst| std::cmp::Reverse(burst.pixels));
    for burst in &largest {
        take(
            burst.peak,
            format!("largest change of the burst at {}", burst.span()),
        );
    }
    for burst in largest.iter().filter(|burst| burst.frames > 1) {
        take(burst.last, "where the burst settled".into());
    }
    let left = count.saturating_sub(chosen.len());
    let mut spare: Vec<&Json> = index
        .iter()
        .filter(|line| scope.changed(line) && ms(line) >= 0.0)
        .filter(|line| !chosen.contains_key(&number(line)))
        .collect();
    let by_time = |a: &Json, b: &Json| ms(a).total_cmp(&ms(b)).then(number(a).cmp(&number(b)));
    spare.sort_by(|a, b| by_time(a, b));
    for line in spread(&spare, left) {
        let pick = Pick {
            line: line.clone(),
            why: "during the change".into(),
        };
        chosen.insert(number(line), pick);
    }
    let mut picks: Vec<Pick> = chosen.into_values().collect();
    picks.sort_by(|a, b| by_time(&a.line, &b.line));
    picks
}

/// The local time of a frame, to the millisecond.
#[must_use]
pub fn clock(wall_ms: &Json) -> String {
    let time = wall_ms.as_f64().filter(|ms| *ms > 0.0);
    let time = time.and_then(|ms| chrono::Local.timestamp_millis_opt(ms as i64).single());
    time.map_or_else(
        || "?".into(),
        |time| time.format("%H:%M:%S%.3f").to_string(),
    )
}

/// What a frame is called on a sheet.
#[must_use]
pub fn label(line: &Json) -> String {
    format!("{:.3} s  #{}", ms(line) / 1000.0, number(line))
}

/// What moved in this scope, as text.
#[must_use]
pub fn timeline(index: &[Json], scope: &Scope) -> String {
    let bursts = bursts(index, scope);
    if bursts.is_empty() {
        let region = scope
            .region
            .map_or_else(String::new, |area| format!(" inside {}", area_text(area)));
        return format!("Nothing changed{region} in this span.");
    }
    let line = |burst: &Burst| {
        format!(
            "- {} · frames #{}-#{}",
            burst.describe(&format!(" ({})", clock(&burst.first["wall_ms"]))),
            number(burst.first),
            number(burst.last)
        )
    };
    let mut lines: Vec<String> = bursts.iter().take(40).map(line).collect();
    if bursts.len() > 40 {
        lines.push(format!(
            "- … {} more burst(s); narrow the range or the region",
            bursts.len() - 40
        ));
    }
    lines.join("\n")
}

/// This region in a frame's pixels, rounded outwards: left, top, width, height.
/// `meta` is the helper's word on where the frame is on the canvas.
pub fn crop(meta: &Json, region: Rect, size: (u32, u32)) -> Result<[u32; 4], String> {
    let missing = || "the region is not on this frame".to_owned();
    let on = rect(&meta["desktop_rect"]).filter(|on| intersects(*on, region));
    let on = on.ok_or_else(missing)?;
    let side = |axis: usize, pixels: u32| {
        let ratio = f64::from(pixels) / f64::from(on[axis + 2]);
        let start = f64::from(region[axis] - on[axis]) * ratio;
        let end = f64::from(region[axis] + region[axis + 2] - on[axis]) * ratio;
        (
            start.floor().max(0.0) as u32,
            (end.ceil() as u32).min(pixels),
        )
    };
    let ((left, right), (top, bottom)) = (side(0, size.0), side(1, size.1));
    if right <= left || bottom <= top {
        return Err(missing());
    }
    Ok([left, top, right - left, bottom - top])
}

/// The pixels a picture may have when so many go together.
#[must_use]
pub fn pixel_budget(count: usize, most: u64) -> u64 {
    let share = PIXELS / count.max(1) as u64;
    if most > 0 { most.min(share) } else { share }
}

/// The frame, cut to the region.
pub fn cut(png: &[u8], meta: &Json, region: Option<Rect>) -> Result<RgbImage, String> {
    let image = picture::read(png)?;
    let Some(region) = region else {
        return Ok(image);
    };
    Ok(picture::cut(
        &image,
        crop(meta, region, image.dimensions())?,
    ))
}

/// A PNG within these limits, tried smaller until it fits, and its size.
#[must_use]
pub fn encode(
    image: &RgbImage,
    long_edge: u32,
    max_pixels: u64,
    max_bytes: usize,
) -> (Vec<u8>, (u32, u32)) {
    let edge = if long_edge > 0 { long_edge } else { u32::MAX };
    let mut size = picture::fitting(image.dimensions(), edge, max_pixels);
    let mut data = picture::png(&picture::scale(image, size));
    for _ in 0..7 {
        if data.len() <= max_bytes || size.0.min(size.1) <= 16 {
            break;
        }
        size = ((size.0 * 4 / 5).max(1), (size.1 * 4 / 5).max(1));
        data = picture::png(&picture::scale(image, size));
    }
    (data, size)
}

/// What the pictures of an answer took of the limit.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Spent {
    pub pictures: usize,
    pub bytes: usize,
}

impl Spent {
    #[must_use]
    pub const fn has_room(&self, size: usize) -> bool {
        self.pictures < MOST && self.bytes + size <= BYTES
    }
    #[must_use]
    pub const fn is_full(&self) -> bool {
        self.pictures >= MOST || self.bytes >= BYTES - 16_384
    }
    /// What the next one may take when `left` still have to fit.
    #[must_use]
    pub fn share(&self, left: usize) -> usize {
        (BYTES.saturating_sub(self.bytes) / left.max(1)).clamp(16_384, FRAME_BYTES)
    }
    pub const fn take(&mut self, size: usize) {
        self.pictures += 1;
        self.bytes += size;
    }
}

pub struct Sheet {
    pub png: Vec<u8>,
    pub size: (u32, u32),
    /// How many frames are in a row.
    pub columns: u32,
}

/// Many frames in one picture, each with its label below.
pub fn sheet(cells: &[(RgbImage, String)]) -> Result<Sheet, String> {
    let count = cells.len() as u32;
    let widest = cells.iter().map(|(image, _)| image.width()).max();
    let highest = cells.iter().map(|(image, _)| image.height()).max();
    let (Some(widest), Some(highest)) = (widest, highest) else {
        return Err("no frames for a contact sheet".into());
    };
    let aspect = f64::from(widest) / f64::from(highest.max(1));
    let columns = (f64::from(count) * 1.6 / aspect.max(0.25))
        .sqrt()
        .round_ties_even() as u32;
    let columns = columns.clamp(1, count);
    let rows = count.div_ceil(columns);
    let mut width = SHEET_EDGE / columns;
    let height_of = |width: u32| ((f64::from(width) / aspect).round_ties_even() as u32).max(1);
    let whole = |width: u32| (columns * width, rows * (height_of(width) + LABEL));
    for _ in 0..64 {
        let (w, h) = whole(width);
        if w.max(h) <= SHEET_EDGE && u64::from(w) * u64::from(h) <= SHEET_PIXELS {
            break;
        }
        width = (width * 9 / 10).max(16);
    }
    let (height, size) = (height_of(width), whole(width));
    let mut sheet = RgbImage::from_pixel(size.0, size.1, image::Rgb([32; 3]));
    for (at, (image, label)) in (0..).zip(cells) {
        let (x, y) = (at % columns * width, at / columns * (height + LABEL));
        let (inner_w, inner_h) = (
            width.saturating_sub(2).max(1),
            height.saturating_sub(2).max(1),
        );
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        let ratio = (f64::from(inner_w) / w)
            .min(f64::from(inner_h) / h)
            .min(1.0);
        let side = |length: f64| ((length * ratio).round() as u32).max(1);
        let small = picture::scale(image, (side(w), side(h)));
        let left = i64::from(x + (width - small.width()) / 2);
        imageops::replace(
            &mut sheet,
            &small,
            left,
            i64::from(y + (height - small.height()) / 2),
        );
        for dy in 0..LABEL {
            for dx in 0..width {
                sheet.put_pixel(x + dx, y + height + dy, image::Rgb([0; 3]));
            }
        }
        picture::write(&mut sheet, x + 4, y + height + 3, label);
    }
    Ok(Sheet {
        png: picture::png(&sheet),
        size,
        columns,
    })
}

/// What a wait for a change came to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Waited {
    /// `started` or `stopped`.
    pub event: &'static str,
    pub line: Option<Json>,
    pub seconds: f64,
    pub changes: usize,
}

/// Finds out from the new lines of the history when a scope begins to change,
/// or has not changed for a while. The latter goes by the wall clock: a screen
/// on which nothing moves sends no frames that could tell.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Wait {
    scope: Scope,
    until_start: bool,
    quiet_ms: f64,
    began: f64,
    last_at: f64,
    last: Option<Json>,
    changes: usize,
}

impl Wait {
    /// `now` in milliseconds.
    #[must_use]
    pub fn new(scope: Scope, until_start: bool, quiet_ms: u64, now: f64) -> Self {
        Self {
            scope,
            until_start,
            quiet_ms: quiet_ms.max(50) as f64,
            began: now,
            last_at: now,
            last: None,
            changes: 0,
        }
    }

    pub fn feed(&mut self, lines: &[Json], now: f64) -> Option<Waited> {
        let seconds = (now - self.began) / 1000.0;
        for line in lines.iter().filter(|line| self.scope.changed(line)) {
            self.changes += 1;
            if self.until_start {
                let line = Some(line.clone());
                return Some(Waited {
                    event: "started",
                    line,
                    seconds,
                    changes: self.changes,
                });
            }
            let wall = line["wall_ms"]
                .as_f64()
                .filter(|wall| *wall > 0.0)
                .unwrap_or(now);
            self.last_at = self.last_at.max(wall);
            self.last = Some(line.clone());
        }
        let is_quiet = !self.until_start && now - self.last_at >= self.quiet_ms;
        is_quiet.then(|| Waited {
            event: "stopped",
            line: self.last.clone(),
            seconds,
            changes: self.changes,
        })
    }
}

//! Pictures of the screen, and the way back from one to the screen.
//!
//! Each monitor is its own picture: two side by side in one would be scaled
//! until no text could be read. A picture is cut first and scaled after that.
//!
//! Next to each PNG is a record, `<id>.json`, with where the picture was taken
//! from and how much it was scaled. A tool that gets `shot="m2-a1b2c3"` turns
//! the pixel of the picture into the point of the canvas; models that had to
//! calculate it themselves hit the edge of the target or the wrong monitor.
//! `to_global` is the only place that does this.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use super::errors::{Category, Code, Error, Result};
use super::focused;
use super::monitors::{self, Monitor};
use super::provider::{Place, Wanted};
use crate::jobs::now;
use crate::text::hex;
use crate::{oscompat, picture, seam};

/// The box on the canvas (left, top, width, height), and its monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub area: [i32; 4],
    pub monitor: Monitor,
}

/// One picture. `offset` is empty only for an old record of a window whose
/// place was not known: no coordinate can be read off that one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    pub id: String,
    pub path: PathBuf,
    pub monitor: Option<Monitor>,
    pub offset: Option<(i32, i32)>,
    /// What was cut out, in pixels of the screen.
    pub size: (u32, u32),
    /// What the PNG has.
    pub scaled: (u32, u32),
    pub scale: f64,
    pub taken_at: f64,
    /// `size` in units of the canvas; a record of 1.x does not have it.
    pub desktop_size: Option<(u32, u32)>,
    /// The layout of the monitors at that time.
    pub topology: String,
    /// Only a part of the monitor.
    pub region: bool,
}

/// What the client scales down by itself. The pixel it reads then does not fit
/// the record, and a click lands hundreds of pixels away.
pub const CLIENT_LONG_EDGE: u32 = 1568;
const SPACE: &str = "pcbridge-canvas/logical";
/// The shortest side of a region; less shows nothing, and is mostly a
/// coordinate given the wrong way round.
pub const SMALLEST_REGION: i32 = 16;

/// `[desktop] screenshot_max_pixels`: a picture of 4:3 costs no more than one
/// of 16:9 does.
static MAX_PIXELS: AtomicU64 = AtomicU64::new(1536 * 864);

pub fn set_max_pixels(pixels: u64) {
    MAX_PIXELS.store(pixels, Ordering::Relaxed);
}

#[must_use]
pub fn max_pixels() -> u64 {
    MAX_PIXELS.load(Ordering::Relaxed)
}

/// `m2-a1b2c3`; `win-a1b2c3` in records of 2.8 and before. It comes from the
/// model and becomes the name of a file.
#[must_use]
pub fn is_shot_id(id: &str) -> bool {
    let Some((kind, random)) = id.split_once('-') else {
        return false;
    };
    let number = kind.strip_prefix('m').is_some_and(|number| {
        (1..=2).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit())
    });
    let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    (number || kind == "win") && random.len() == 6 && random.bytes().all(is_hex)
}

fn coordinate(code: Code, message: impl Into<String>) -> Box<Error> {
    Error::new(code, Category::Coordinate, message).backend("pcbridge.shot-coordinate")
}

fn mapping_unknown(message: String) -> Box<Error> {
    Error::new(Code::DisplayMappingUnknown, Category::Capture, message)
        .retry()
        .action("Refresh the screen layout and try again.")
        .backend(super::session::kind().backends().display)
}

/// The monitors, or the error a tool shows.
pub fn table() -> Result<Vec<Monitor>> {
    monitors::list().map_err(mapping_unknown)
}

fn layout_changed(message: String) -> Box<Error> {
    coordinate(Code::DisplayChanged, message)
        .retry()
        .action("Take a new screenshot and use its id.")
}

/// A frame could not be taken, for a reason that has no code of its own.
#[must_use]
pub fn failed(message: impl Into<String>) -> Box<Error> {
    Error::new(Code::BackendUnavailable, Category::Capability, message)
        .retry()
        .action("Check the screen capture dependencies and the session.")
        .backend(super::share::backend_name())
}

fn ceil_div(value: i64, by: i64) -> i32 {
    value.div_euclid(by) as i32 + i32::from(value.rem_euclid(by) > 0)
}

impl Shot {
    #[must_use]
    pub fn label(&self) -> String {
        let Some(monitor) = &self.monitor else {
            return "focused window".into();
        };
        let star = if monitor.primary { " (primary)" } else { "" };
        let part = if self.region { " · region" } else { "" };
        format!("{} · {}{star}{part}", monitor.index, monitor.connector)
    }

    /// Its size on the canvas.
    #[must_use]
    pub fn units(&self) -> (u32, u32) {
        self.desktop_size.unwrap_or(self.size)
    }

    /// The point of the canvas under this pixel of the picture. Each axis has
    /// its own factor: one for both is a pixel off at the far end.
    #[must_use]
    pub fn to_global(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let offset = self.offset?;
        let (width, height) = self.units();
        let turn = |at: i32, unit: u32, pixels: u32| {
            let pixels = f64::from(pixels.max(1));
            (f64::from(at) * f64::from(unit) / pixels).round() as i32
        };
        Some((
            offset.0 + turn(x, width, self.scaled.0),
            offset.1 + turn(y, height, self.scaled.1),
        ))
    }

    #[must_use]
    pub fn covers(&self, x: i32, y: i32) -> bool {
        (0..self.scaled.0 as i32).contains(&x) && (0..self.scaled.1 as i32).contains(&y)
    }

    /// Seconds since it was taken.
    #[must_use]
    pub fn age(&self) -> f64 {
        if self.taken_at > 0.0 {
            (now() - self.taken_at).max(0.0)
        } else {
            0.0
        }
    }

    /// The record on disk. The fields before `source_pixel_size` are the ones
    /// of 1.x, whose readers still understand it.
    #[must_use]
    pub fn record(&self) -> Json {
        let of = |value: &dyn Fn(&Monitor) -> Json| self.monitor.as_ref().map(value);
        let ratio = |scaled: u32, size: u32| {
            if size == 0 {
                1.0
            } else {
                f64::from(scaled) / f64::from(size)
            }
        };
        json!({
            "id": self.id,
            // The record can be in another folder than the picture.
            "png": self.path,
            "monitor": of(&|monitor| monitor.index.into()),
            "connector": of(&|monitor| monitor.connector.clone().into()),
            "serial": of(&|monitor| monitor.serial.clone().into()),
            "primary": of(&|monitor| monitor.primary.into()),
            "offset": self.offset,
            "size": self.size,
            "scaled": self.scaled,
            "scale": self.scale,
            "taken_at": self.taken_at,
            "topology_id": self.topology,
            "source_pixel_size": self.size,
            "desktop_size": self.units(),
            "scale_xy": [
                ratio(self.scaled.0, self.size.0),
                ratio(self.scaled.1, self.size.1),
            ],
            "coordinate_space": SPACE,
            "region": self.region,
        })
    }

    /// The monitor is the one of that moment, not of now: the way back stays
    /// right when the layout changes.
    fn from_record(id: &str, data: &Json, folder: &Path) -> Option<Self> {
        let pair =
            |name: &str| -> Option<(u32, u32)> { serde_json::from_value(data[name].clone()).ok() };
        let text = |name: &str| data[name].as_str().unwrap_or_default().to_owned();
        let offset: Option<(i32, i32)> = serde_json::from_value(data["offset"].clone()).ok()?;
        let size = pair("source_pixel_size").or_else(|| pair("size"))?;
        let desktop_size = pair("desktop_size");
        let on_canvas = desktop_size.unwrap_or(size);
        let monitor = data["monitor"]
            .as_u64()
            .zip(offset)
            .map(|(index, offset)| Monitor {
                index: index as u32,
                connector: Some(text("connector"))
                    .filter(|n| !n.is_empty())
                    .unwrap_or("?".into()),
                x: offset.0,
                y: offset.1,
                width: on_canvas.0,
                height: on_canvas.1,
                scale: f64::from(size.0) / f64::from(on_canvas.0.max(1)),
                primary: data["primary"] == true,
                primary_is_focus: false,
                name: String::new(),
                transform: 0,
                serial: text("serial"),
                platform_x: offset.0,
                platform_y: offset.1,
                physical_layout: false,
            });
        Some(Self {
            id: Some(text("id"))
                .filter(|known| !known.is_empty())
                .unwrap_or(id.into()),
            // Old records have only the name.
            path: folder.join(text("png")),
            monitor,
            offset,
            size,
            scaled: pair("scaled")?,
            scale: data["scale"].as_f64()?,
            taken_at: data["taken_at"].as_f64().unwrap_or(0.0),
            desktop_size,
            topology: text("topology_id"),
            region: data["region"] == true,
        })
    }
}

/// Small text of this picture can hardly be read.
#[must_use]
pub fn legibility_note(shot: &Shot) -> String {
    let Some(monitor) = shot
        .monitor
        .as_ref()
        .filter(|_| !shot.region && shot.size.0 > 0)
    else {
        return String::new();
    };
    let ratio = |scaled: u32, size: u32| f64::from(scaled) / f64::from(size);
    let shown = ratio(shot.scaled.0, shot.size.0).min(ratio(shot.scaled.1, shot.size.1));
    let text = shown * monitor.scale;
    if text >= 0.5 {
        return String::new();
    }
    format!(
        "⚠️ Monitor {} is shown at {:.0}% of its pixels, so small text is at {:.0}% of its real \
         size and may be unreadable. To read text, capture a part of it with `region=` (or use \
         `find_text`).",
        monitor.index,
        shown * 100.0,
        text * 100.0
    )
}

/// This picture is too large to read a coordinate off it.
#[must_use]
pub fn oversize_note(shot: &Shot) -> String {
    let edge = shot.scaled.0.max(shot.scaled.1);
    if edge <= CLIENT_LONG_EDGE {
        return String::new();
    }
    format!(
        "⚠️ The long edge of this picture is {edge} px, above {CLIENT_LONG_EDGE} px. Clients that \
         process images scale it down THEMSELVES, so the pixel you see and the recorded scale \
         disagree; a coordinate given with `shot` will be off systematically (by about {:.2} \
         times). To read coordinates off it, use `scale={CLIENT_LONG_EDGE}` or smaller; this \
         picture is only for LOOKING at.",
        f64::from(edge) / f64::from(CLIENT_LONG_EDGE)
    )
}

fn record_file(id: &str, folder: &Path) -> Result<PathBuf> {
    if is_shot_id(id) {
        return Ok(folder.join(format!("{id}.json")));
    }
    Err(coordinate(
        Code::ShotInvalid,
        format!(
            "Invalid shot id: '{id}'. Expected the form `m2-a1b2c3` (the `shot:` line of the \
             screenshot output)."
        ),
    )
    .action("Take a fresh screenshot and use its id exactly."))
}

/// The picture with this id.
pub fn load(id: &str, folders: &[PathBuf]) -> Result<Shot> {
    let not_found = |message: String| {
        coordinate(Code::ShotNotFound, message)
            .retry()
            .action("Take a fresh screenshot and use its id exactly.")
    };
    record_file(id, Path::new(""))?;
    for folder in folders {
        let file = record_file(id, folder)?;
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(not_found(format!(
                    "Cannot read the shot record ({}): {error}",
                    file.display()
                )));
            }
        };
        let data = serde_json::from_str::<Json>(&text).unwrap_or_default();
        return Shot::from_record(id, &data, folder).ok_or_else(|| {
            not_found(format!("Cannot read the shot record ({}).", file.display()))
        });
    }
    let tried: Vec<_> = folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect();
    let tried = if tried.is_empty() {
        "nowhere".into()
    } else {
        tried.join(", ")
    };
    Err(not_found(format!(
        "There is no screenshot `{id}` (looked in: {tried}). Copy the id exactly from the \
         `shot:` line of the capture output; old captures are removed after 24 hours. Take a \
         fresh screenshot."
    )))
}

/// The newest picture of the last seconds that was scaled down.
fn newest_scaled(folders: &[PathBuf], max_age: f64) -> Option<Shot> {
    let files = folders
        .iter()
        .filter_map(|folder| Some((folder, fs::read_dir(folder).ok()?)));
    let shots = files.flat_map(|(folder, files)| {
        files.flatten().filter_map(|file| {
            let path = file.path();
            let id = path.file_name()?.to_str()?.strip_suffix(".json")?;
            is_shot_id(id).then(|| load(id, std::slice::from_ref(folder)).ok())?
        })
    });
    let recent =
        shots.filter(|shot| shot.scale < 1.0 && shot.offset.is_some() && shot.age() <= max_age);
    recent.max_by(|a, b| a.taken_at.total_cmp(&b.taken_at))
}

/// Whether the picture still belongs to the monitor at its place. The serial
/// number says it when there is one and no other monitor has the same.
fn same_monitor(shot: &Shot, table: &[Monitor]) -> bool {
    let Some((saved, offset)) = shot.monitor.as_ref().zip(shot.offset) else {
        return true;
    };
    let Some(current) = monitors::at(offset.0, offset.1, table) else {
        return false;
    };
    if saved.serial.is_empty() {
        return current.connector == saved.connector;
    }
    let same = table
        .iter()
        .filter(|monitor| monitor.serial == saved.serial)
        .count();
    current.serial == saved.serial && (same == 1 || current.connector == saved.connector)
}

fn check_layout(shot: &Shot, table: &[Monitor], what: &str) -> Result<()> {
    let same = shot.topology == monitors::topology_id(table) && same_monitor(shot, table);
    if shot.topology.is_empty() || same {
        return Ok(());
    }
    Err(layout_changed(format!(
        "The screen layout changed after `{}` was taken (a monitor was added, removed, moved or \
         changed resolution). {what} from that picture would land somewhere else now; take a new \
         screenshot.",
        shot.id
    )))
}

/// Between two monitors there can be a gap: a click there does nothing and
/// looks like a success.
fn on_a_monitor(point: (i32, i32), what: &str) -> Result<(i32, i32)> {
    let Ok(table) = monitors::list() else {
        // What cannot be checked is no reason to refuse.
        return Ok(point);
    };
    if monitors::at(point.0, point.1, &table).is_some() {
        return Ok(point);
    }
    let (width, height) = monitors::canvas_size(&table);
    Err(coordinate(
        Code::DisplayMappingUnknown,
        format!(
            "{what} is not on any monitor: global ({}, {}) on a {width}x{height} canvas. There \
             may be a gap between monitors, or the coordinate is off the screen. `screen_info` \
             shows the monitor boxes.",
            point.0, point.1
        ),
    )
    .action("Use a fresh shot id or an explicit monitor."))
}

fn not_both(what: &str) -> Box<Error> {
    coordinate(
        Code::AmbiguousCoordinate,
        format!(
            "`shot` and `monitor` cannot be combined: `shot` already knows the monitor AND the \
             scale. For {what} from the picture give only `shot`; for full-resolution \
             coordinates inside a monitor give only `monitor`."
        ),
    )
    .retry()
    .action("Use a fresh shot id or an explicit monitor.")
}

fn in_picture(id: &str, message: String) -> Box<Error> {
    coordinate(Code::ShotNotFound, format!("`{id}`: {message}"))
        .retry()
        .action("Read the coordinate off that picture, or take a new one.")
}

/// Turns a coordinate into one of the canvas. Without a `place` it is one
/// already, `monitor` means a full-resolution one inside that monitor, and
/// `shot` a pixel of that picture.
///
/// Within `guard_age` seconds after a scaled picture, a coordinate that fits
/// into it and says neither is refused: it was most likely read off the picture
/// and would land somewhere else.
pub fn to_global(at: (i32, i32), place: Place, guard_age: f64) -> Result<(i32, i32)> {
    let (x, y) = at;
    if let Some(id) = place.shot {
        if place.monitor.is_some() {
            return Err(not_both("a coordinate"));
        }
        let shot = load(id, place.folders)?;
        let Some(point) = shot.to_global(x, y) else {
            return Err(in_picture(
                id,
                "it is a picture of the focused window, and where that was on the screen is \
                 unknown, so no coordinate can be derived from it. Capture a monitor \
                 (`monitor='all'`) or use `ui_click`."
                    .into(),
            ));
        };
        if !shot.covers(x, y) {
            let (width, height) = shot.scaled;
            return Err(in_picture(
                id,
                format!(
                    "({x}, {y}) is outside the picture: it is {width}x{height} pixels. Read the \
                     coordinate off that picture, or use a global coordinate without `shot`."
                ),
            ));
        }
        check_layout(&shot, &table()?, "A coordinate")?;
        return on_a_monitor(point, &format!("({x}, {y}) in the `{id}` picture"));
    }
    let Some(spec) = place.monitor else {
        let recent = (guard_age > 0.0)
            .then(|| newest_scaled(place.folders, guard_age))
            .flatten();
        if let Some(shot) = recent.filter(|shot| shot.covers(x, y)) {
            return Err(ambiguous(x, y, &shot));
        }
        return on_a_monitor(at, &format!("({x}, {y})"));
    };
    let table = table()?;
    let monitor = monitors::find(spec, &table).map_err(mapping_unknown)?;
    on_a_monitor(
        (monitor.x + x, monitor.y + y),
        &format!("({x}, {y}) on monitor {spec}"),
    )
}

fn ambiguous(x: i32, y: i32, shot: &Shot) -> Box<Error> {
    let table = monitors::list().unwrap_or_default();
    let land = monitors::at(x, y, &table).map_or("outside the canvas".into(), |monitor| {
        format!("on monitor {} ({})", monitor.index, monitor.connector)
    });
    let (id, age, (width, height)) = (&shot.id, shot.age() as u64, shot.scaled);
    coordinate(
        Code::AmbiguousCoordinate,
        format!(
            "⛔ The coordinate ({x}, {y}) is AMBIGUOUS. {age} seconds ago you took a scaled-down \
             screenshot (`{id}`, {width}x{height}, scale {:.3}) and this coordinate lies inside \
             that picture -- but you gave neither `shot` nor `monitor`, so it would count as a \
             GLOBAL canvas coordinate and the action would land {land}.\n  · If you read the \
             coordinate off that picture:  shot=\"{id}\"\n  · If it really is a global/monitor \
             coordinate: monitor=<number>\nPick one of the two; pcbridge does not guess which one \
             you meant.",
            shot.scale
        ),
    )
    .retry()
    .action("Use a fresh shot id or an explicit monitor.")
}

/// Turns `[x, y, width, height]` into a box of the canvas. The three spaces are
/// those of `to_global`. It has to be inside one monitor: each is a frame of its
/// own, and a box cut off without a word would show something else.
pub fn region(area: [i32; 4], place: Place) -> Result<Region> {
    let [x, y, width, height] = area;
    let bad = |message: String| {
        let code = match place {
            Place { shot: Some(_), .. } => Code::ShotNotFound,
            _ => Code::DisplayMappingUnknown,
        };
        coordinate(code, message)
            .action("Give the region inside one monitor, in the right coordinate space.")
    };
    if place.shot.is_some() && place.monitor.is_some() {
        return Err(not_both("a region"));
    }
    if width < SMALLEST_REGION || height < SMALLEST_REGION {
        return Err(bad(format!(
            "A region must be at least {SMALLEST_REGION}x{SMALLEST_REGION} ({width}x{height} \
             given). The form is [x, y, width, height]."
        )));
    }
    if x < 0 || y < 0 {
        return Err(bad(format!(
            "The top left of a region cannot be negative ({x}, {y})."
        )));
    }
    let table = table()?;
    let (area, what) = if let Some(id) = place.shot {
        let shot = load(id, place.folders)?;
        let Some(offset) = shot.offset else {
            return Err(bad(format!(
                "`{id}` is a picture of the focused window; where it sits on the screen is \
                 unknown, so no region can be derived from it."
            )));
        };
        let end = |start: i32, length: i32| i64::from(start) + i64::from(length);
        let (right, bottom) = (end(x, width), end(y, height));
        let (across, down) = (i64::from(shot.scaled.0), i64::from(shot.scaled.1));
        if right > across || bottom > down {
            return Err(bad(format!(
                "The region goes outside the `{id}` picture: it is {across}x{down} pixels."
            )));
        }
        check_layout(&shot, &table, "A region")?;
        // Outwards: every pixel that was asked for is in the new picture.
        let units = shot.units();
        let (unit_x, unit_y) = (i64::from(units.0), i64::from(units.1));
        let left = offset.0 + (i64::from(x) * unit_x / across) as i32;
        let top = offset.1 + (i64::from(y) * unit_y / down) as i32;
        let right = offset.0 + ceil_div(right * unit_x, across);
        let bottom = offset.1 + ceil_div(bottom * unit_y, down);
        (
            [left, top, right - left, bottom - top],
            format!("the region in picture `{id}`"),
        )
    } else if let Some(spec) = place.monitor {
        let monitor = monitors::find(spec, &table).map_err(mapping_unknown)?;
        let what = format!("the region in monitor {}", monitor.index);
        ([monitor.x + x, monitor.y + y, width, height], what)
    } else {
        (area, "the region".into())
    };
    let [left, top, width, height] = area;
    let home = monitors::at(left, top, &table);
    let fits = |home: &&Monitor| {
        left.saturating_add(width) <= home.x + home.width as i32
            && top.saturating_add(height) <= home.y + home.height as i32
    };
    if let Some(home) = home.filter(fits) {
        return Ok(Region {
            area,
            monitor: home.clone(),
        });
    }
    let on = home.map_or("no monitor".into(), |home| {
        let Monitor {
            index,
            x,
            y,
            width,
            height,
            ..
        } = home;
        format!("monitor {index} ({x}, {y}, {width}x{height})")
    });
    Err(bad(format!(
        "{what} ({left}, {top}, {width}x{height}) does not fit inside one monitor (its top left \
         is on: {on}). Every monitor comes from its own frame; choose the region inside one \
         monitor. `screen_info` shows the boxes."
    )))
}

/// Whether a frame of this size can be this monitor's: its size on the canvas,
/// or that in real pixels. Anything else is refused and not scaled, since every
/// later click would be off by the same share.
pub fn check_source_size(monitor: &Monitor, size: (u32, u32)) -> Result<()> {
    let logical = (monitor.width, monitor.height);
    let pixels = monitor.source_pixel_size();
    if size == logical || size == pixels {
        return Ok(());
    }
    let accepted = if logical == pixels {
        format!("{}x{}", logical.0, logical.1)
    } else {
        format!("{}x{} or {}x{}", logical.0, logical.1, pixels.0, pixels.1)
    };
    Err(failed(format!(
        "the {} stream delivered {}x{}, the monitor table expects {accepted}. The monitor layout \
         may have changed; try again.",
        monitor.connector, size.0, size.1
    )))
}

/// A PNG of one monitor and when it showed that.
pub struct Taken {
    pub png: Vec<u8>,
    pub at: Option<f64>,
}

pub type Check = Box<dyn Fn() -> Result<()>>;

/// Where the frames come from: the native helper's screen share.
pub trait Screen {
    fn is_open(&self) -> bool;
    fn set_pointer(&self, shown: bool);
    fn frame(&self, connector: &str) -> Result<Taken>;
    /// What has to stay true until the pictures are out, where the grant alone
    /// is not enough.
    fn guard(&self, _what: &str) -> Result<Option<Check>> {
        Ok(None)
    }
}

/// A picture that waits for the others and has no name yet.
struct Pending {
    png: Vec<u8>,
    shot: Shot,
}

/// The region in the pixels of the monitor's frame.
#[must_use]
pub fn frame_area(region: &Region, frame: (u32, u32)) -> [u32; 4] {
    let monitor = &region.monitor;
    let [x, y, width, height] = region.area;
    let ratio = (
        f64::from(frame.0) / f64::from(monitor.width.max(1)),
        f64::from(frame.1) / f64::from(monitor.height.max(1)),
    );
    let turn = |at: i32, start: i32, ratio: f64| (f64::from(at - start) * ratio).round() as u32;
    let (left, top) = (turn(x, monitor.x, ratio.0), turn(y, monitor.y, ratio.1));
    let right = turn(x + width, monitor.x, ratio.0);
    let bottom = turn(y + height, monitor.y, ratio.1);
    [left, top, right - left, bottom - top]
}

fn render(wanted: &Wanted, screen: &dyn Screen) -> Result<Vec<Pending>> {
    let began = now();
    let mut region = wanted.region.clone();
    let mut check: Option<Check> = None;
    if wanted.what.trim().eq_ignore_ascii_case("window") {
        if region.is_some() {
            return Err(failed(
                "A `window` capture cannot take a region: the window is the region. Give the \
                 region as monitor or global coordinates instead.",
            ));
        }
        let (window, unchanged) = focused::region()?;
        (region, check) = (Some(window), unchanged);
    }
    let table = table()?;
    let targets = if let Some(region) = &region {
        let home = &region.monitor;
        let area = |m: &Monitor| (m.x, m.y, m.width, m.height);
        let same = table.iter().find(|monitor| area(monitor) == area(home));
        let same = same.ok_or_else(|| {
            layout_changed(
                "The screen layout changed after the region was chosen; try again.".into(),
            )
        })?;
        vec![same]
    } else if ["", "all", "hepsi"].contains(&wanted.what.trim().to_lowercase().as_str()) {
        table.iter().collect()
    } else {
        vec![monitors::find(wanted.what, &table).map_err(mapping_unknown)?]
    };
    if !screen.is_open() {
        return Err(failed(
            "the screen share is not open; desktop_unlock opens it",
        ));
    }
    screen.set_pointer(wanted.pointer);
    let mut pending = Vec::new();
    for monitor in targets {
        let taken = screen.frame(&monitor.connector)?;
        let image = picture::read(&taken.png)
            .map_err(|error| failed(format!("no frame from the screen share: {error}")))?;
        check_source_size(monitor, image.dimensions())?;
        let image = match &region {
            Some(region) => picture::cut(&image, frame_area(region, image.dimensions())),
            None => image,
        };
        let size = image.dimensions();
        let scaled = picture::fitting(size, wanted.long_edge, max_pixels());
        // A time from the future would make the picture look fresh for ever.
        let at = taken.at.filter(|at| *at > 0.0 && *at <= now() + 1.0);
        let area = region.as_ref().map(|region| region.area);
        pending.push(Pending {
            png: picture::png(&picture::scale(&image, scaled)),
            shot: Shot {
                id: String::new(),
                path: PathBuf::new(),
                offset: Some(area.map_or((monitor.x, monitor.y), |area| (area[0], area[1]))),
                size,
                scaled,
                scale: f64::from(scaled.0) / f64::from(size.0.max(1)),
                taken_at: at.unwrap_or(began),
                desktop_size: Some(area.map_or((monitor.width, monitor.height), |area| {
                    (area[2] as u32, area[3] as u32)
                })),
                topology: monitors::topology_id(&table),
                region: region.is_some(),
                monitor: Some(monitor.clone()),
            },
        });
    }
    if let Some(check) = check {
        check()?;
    }
    Ok(pending)
}

const STAGING: &str = ".staging-";
/// The longest capture is far shorter.
const ABANDONED: f64 = 600.0;

/// Removes what a killed capture left: pictures in full resolution. How many.
pub fn sweep_staging(folder: &Path, now: f64) -> usize {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let old = entries.filter(|entry| {
        entry.file_name().to_string_lossy().starts_with(STAGING)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && changed(&entry.path()).is_some_and(|at| at < now - ABANDONED)
    });
    old.filter(|entry| fs::remove_dir_all(entry.path()).is_ok())
        .count()
}

/// When this was last written, in seconds.
#[must_use]
pub fn changed(path: &Path) -> Option<f64> {
    let at = fs::symlink_metadata(path).ok()?.modified().ok()?;
    at.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|at| at.as_secs_f64())
}

/// Gives the file its name, and never writes over another one.
pub fn publish(source: &Path, target: &Path) -> io::Result<()> {
    if let Some(answer) = seam::replaced::<()>("capture.publish", (source, target)) {
        return answer.map_err(|raised| match raised.text() {
            text if text.contains("File exists") => io::ErrorKind::AlreadyExists.into(),
            text => io::Error::other(text),
        });
    }
    match fs::hard_link(source, target) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {}
        done => return done,
    }
    // No hard links here (vfat, another file system).
    let mut out = File::create_new(target)?;
    let copied = File::open(source).and_then(|mut source| io::copy(&mut source, &mut out));
    if copied.is_err() {
        let _ = fs::remove_file(target);
    }
    copied.map(drop)
}

struct Folders {
    out: PathBuf,
    staging: PathBuf,
    /// Where the records go.
    records: Vec<PathBuf>,
    /// Where an id must not be in use.
    known: Vec<PathBuf>,
}

fn random_hex(bytes: usize) -> String {
    let mut random = vec![0; bytes];
    let _ = getrandom::fill(&mut random);
    hex(&random)
}

/// All of the pictures or none: the PNGs first and the records last, since a
/// record without its picture must never be found.
fn publish_all(pending: &[Pending], folders: &Folders, guard: Option<&Check>) -> Result<Vec<Shot>> {
    let still = || guard.map_or(Ok(()), |guard| guard());
    let unpublished =
        |error: io::Error| failed(format!("The screenshot could not be published: {error}"));
    // The id is short, so it can be in use; a second try gets another one.
    'again: for _ in 0..16 {
        let random = random_hex(3);
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let named = |pending: &Pending| {
            let mut shot = pending.shot.clone();
            let monitor = shot
                .monitor
                .as_ref()
                .expect("a new picture has its monitor");
            let part = if shot.region { "-region" } else { "" };
            let name = format!(
                "{stamp}-{random}-m{}-{}{part}.png",
                monitor.index, monitor.connector
            );
            shot.id = format!("m{}-{random}", monitor.index);
            shot.path = folders.out.join(name);
            shot
        };
        let shots: Vec<Shot> = pending.iter().map(named).collect();
        let taken = |shot: &Shot| {
            let record = format!("{}.json", shot.id);
            shot.path.symlink_metadata().is_ok()
                || folders
                    .known
                    .iter()
                    .any(|f| f.join(&record).symlink_metadata().is_ok())
        };
        if shots.iter().any(taken) {
            continue;
        }
        let mut files = Vec::new();
        for (pending, shot) in pending.iter().zip(&shots) {
            files.push((pending.png.clone(), shot.path.clone()));
        }
        for shot in &shots {
            let record = serde_json::to_vec(&shot.record()).unwrap_or_default();
            let name = format!("{}.json", shot.id);
            files.extend(
                folders
                    .records
                    .iter()
                    .map(|f| (record.clone(), f.join(&name))),
            );
        }
        let mut done: Vec<&PathBuf> = Vec::new();
        let withdraw = |done: &[&PathBuf]| {
            for path in done {
                let _ = fs::remove_file(path);
            }
        };
        for (number, (data, target)) in files.iter().enumerate() {
            let staged = folders.staging.join(format!("{random}-{number}"));
            let result = still().and_then(|()| {
                let written = fs::write(&staged, data).and_then(|()| publish(&staged, target));
                match written {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
                    written => written.map(|()| true).map_err(unpublished),
                }
            });
            match result {
                Ok(true) => done.push(target),
                // Another process took the name in the meantime.
                Ok(false) => {
                    withdraw(&done);
                    continue 'again;
                }
                Err(error) => {
                    withdraw(&done);
                    return Err(error);
                }
            }
        }
        if let Err(error) = still() {
            withdraw(&done);
            return Err(error);
        }
        return Ok(shots);
    }
    Err(failed(
        "No unused shot id was found; remove old captures and try again.",
    ))
}

/// Takes the pictures and puts them with their records into `wanted.folder`:
/// all of them, or nothing is left on disk.
pub fn capture(wanted: &Wanted, screen: &dyn Screen) -> Result<Vec<Shot>> {
    if !screen.is_open() {
        return Err(failed(
            "the screen share is not open; desktop_unlock opens it (and it closes when the \
             screen locks)",
        ));
    }
    let guard = screen.guard(wanted.what)?;
    if let Some(guard) = &guard {
        guard()?;
    }
    let absolute = |path: &PathBuf| std::path::absolute(path).unwrap_or_else(|_| path.clone());
    let out = absolute(&wanted.folder.to_owned());
    let mut records = vec![out.clone()];
    records.extend(
        wanted
            .copies
            .iter()
            .map(absolute)
            .filter(|path| *path != out),
    );
    let mut known = records.clone();
    known.extend(wanted.reserved.iter().map(absolute));
    let staging = out.join(format!("{STAGING}{}", random_hex(4)));
    let prepared = records.iter().try_for_each(fs::create_dir_all);
    prepared
        .and_then(|()| fs::DirBuilder::new().mode(0o700).create(&staging))
        .map_err(|error| failed(format!("Cannot prepare the screenshot directory: {error}")))?;
    let folders = Folders {
        out,
        staging,
        records,
        known,
    };
    let shots =
        render(wanted, screen).and_then(|pending| publish_all(&pending, &folders, guard.as_ref()));
    let _ = fs::remove_dir_all(&folders.staging);
    shots
}

fn undelivered(shot: &Shot, reason: &str) -> Box<Error> {
    Error::new(
        Code::ImageDeliveryFailed,
        Category::Capture,
        format!("{}: {reason}", shot.id),
    )
    .retry()
    .action("Take a fresh screenshot; do not act on coordinates from this one.")
    .scope("os.capture")
    .backend("pcbridge.mcp")
}

/// The picture for the client, as base64. It must have the size of its record:
/// the client's next click is calculated with it. `brighten` changes only this
/// copy, never the file.
pub fn delivered(shot: &Shot, brighten: bool) -> Result<String> {
    let mut data = Vec::new();
    File::open(&shot.path)
        .and_then(|mut file| file.read_to_end(&mut data))
        .map_err(|error| {
            let reason = oscompat::reason(&error);
            undelivered(shot, &format!("the PNG could not be read ({reason})"))
        })?;
    let size = picture::png_size(&data);
    let (width, height) = size.ok_or_else(|| undelivered(shot, "the file is not a valid PNG"))?;
    if (width, height) != shot.scaled {
        return Err(undelivered(
            shot,
            &format!(
                "the PNG is {width}x{height}, the record says {}x{}",
                shot.scaled.0, shot.scaled.1
            ),
        ));
    }
    if brighten {
        let image = picture::read(&data)
            .map_err(|error| undelivered(shot, &format!("the enhancement failed ({error})")))?;
        data = picture::png(&picture::brighten(&image).0);
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(data))
}

/// Writes the record of an existing picture again, whole or not at all.
pub fn save_record(shot: &Shot, folder: Option<&Path>) -> io::Result<PathBuf> {
    let folder = folder.or(shot.path.parent()).unwrap_or(Path::new("."));
    let file = record_file(&shot.id, folder).map_err(|error| io::Error::other(error.message))?;
    let temporary = folder.join(format!(".{}.{}.tmp", shot.id, random_hex(3)));
    let written = File::create_new(&temporary)
        .and_then(|mut out| out.write_all(shot.record().to_string().as_bytes()))
        .and_then(|()| fs::rename(&temporary, &file));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map(|()| file)
}

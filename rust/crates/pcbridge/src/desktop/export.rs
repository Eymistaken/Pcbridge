//! An MP4 of a recording, for a person to watch or for a model that takes video.
//!
//! The native helper writes the pictures of one monitor as raw video, and ffmpeg
//! makes the file: `pcbridge export-run <plan>` runs both, as a job, since it can
//! take longer than one call may. Which encoder works is tried out: ffmpeg may
//! be built without one, and a listed one may still not work.
//!
//! The file is in the recording's own folder and is deleted with it.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use sha2::{Digest as _, Sha256};

use super::frames::ms;
use super::recording::megabytes;
use crate::config::Config;
use crate::executables::which;
use crate::{command, text};

/// The order in which they are tried. NVENC was better than x264 at the same
/// speed with half the CPU (measured).
pub const ENCODERS: [&str; 5] = [
    "h264_nvenc",
    "libx264",
    "h264_vaapi",
    "h264_qsv",
    "libopenh264",
];
/// How long the tool waits before it answers with the job.
pub const WAIT_SECONDS: u64 = 85;
pub const USUAL_FPS: u32 = 30;
pub const MOST_FPS: u32 = 60;
const LONG_EDGE: u32 = 1920;
/// Less is not worth starting.
pub const SMALLEST: u64 = 1 << 20;
const QUALITY: &str = "23";
const PROBE: Duration = Duration::from_secs(20);

/// Which encoders work here, and which one is used.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Detection {
    pub ffmpeg: Option<PathBuf>,
    /// By name, with the device it needs.
    pub working: IndexMap<String, String>,
    pub failed: IndexMap<String, String>,
    pub chosen: Option<String>,
    pub setting: String,
}

impl Detection {
    #[must_use]
    pub fn device(&self) -> &str {
        let chosen = self.chosen.as_ref().and_then(|name| self.working.get(name));
        chosen.map_or("", String::as_str)
    }

    /// Why there is no export here.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        if self.ffmpeg.is_none() {
            return Some("ffmpeg is not installed".into());
        }
        if self.chosen.is_some() {
            return None;
        }
        if self.setting == "auto" {
            let tried = ENCODERS.join(", ");
            return Some(format!(
                "this ffmpeg has no working H.264 encoder (tried {tried})"
            ));
        }
        let why = self
            .failed
            .get(&self.setting)
            .map_or("it is not in this ffmpeg", |why| why);
        Some(format!(
            "the encoder `{}` set in `export_encoder` does not work here ({why})",
            self.setting
        ))
    }

    #[must_use]
    pub fn summary(&self) -> String {
        if self.ffmpeg.is_none() {
            return "ffmpeg not found".into();
        }
        let works: Vec<&str> = self.working.keys().map(String::as_str).collect();
        let works = if works.is_empty() {
            "none".into()
        } else {
            works.join(", ")
        };
        format!(
            "{} (working: {works})",
            self.chosen.as_deref().unwrap_or("no encoder")
        )
    }
}

/// The encoders of ours that this ffmpeg was built with.
fn listed(ffmpeg: &Path) -> Vec<String> {
    let mut ask = Command::new(ffmpeg);
    let done = command::run(ask.args(["-hide_banner", "-encoders"]), PROBE);
    let text = done.map(|done| done.out()).unwrap_or_default();
    let name = |line: &str| {
        let mut words = line.split_whitespace();
        let is_video = words.next()?.starts_with('V');
        let name = words.next()?;
        (is_video && ENCODERS.contains(&name)).then(|| name.to_owned())
    };
    text.lines().filter_map(name).collect()
}

/// What an encoder needs: arguments before the input, filters, and its own.
struct Arguments {
    before: Vec<String>,
    filters: &'static [&'static str],
    codec: Vec<String>,
}

fn arguments(encoder: &str, device: &str) -> Arguments {
    let (filters, quality): (&[&str], &[&str]) = match encoder {
        "h264_nvenc" => (
            &["format=yuv420p"],
            &[
                "-preset", "p4", "-rc", "vbr", "-cq", QUALITY, "-b:v", "0", "-pix_fmt", "yuv420p",
            ],
        ),
        "h264_vaapi" => (&["format=nv12", "hwupload"], &["-qp", QUALITY]),
        "h264_qsv" => (
            &["format=nv12"],
            &["-global_quality", QUALITY, "-pix_fmt", "nv12"],
        ),
        "libopenh264" => (&["format=yuv420p"], &["-b:v", "6M", "-pix_fmt", "yuv420p"]),
        _ => (
            &["format=yuv420p"],
            &[
                "-preset", "veryfast", "-crf", QUALITY, "-pix_fmt", "yuv420p",
            ],
        ),
    };
    let before: &[&str] = if encoder == "h264_vaapi" {
        &["-vaapi_device", device]
    } else {
        &[]
    };
    let words = |words: &[&str]| {
        words
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    let mut codec = words(&["-c:v", encoder]);
    codec.extend(words(quality));
    Arguments {
        before: words(before),
        filters,
        codec,
    }
}

/// Encodes two small pictures: the device that worked, or why none did.
fn probe(ffmpeg: &Path, encoder: &str) -> Result<String, String> {
    let mut devices = vec![String::new()];
    if encoder == "h264_vaapi" {
        let files = fs::read_dir("/dev/dri").into_iter().flatten().flatten();
        let names = files.filter_map(|file| file.path().to_str().map(String::from));
        devices = names.filter(|name| name.contains("/renderD")).collect();
        devices.sort();
    }
    let mut why = "no /dev/dri render node".to_owned();
    for device in devices {
        let Arguments {
            before,
            filters,
            codec,
        } = arguments(encoder, &device);
        let mut command = Command::new(ffmpeg);
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(before);
        command.args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=10:d=0.2"]);
        command
            .args(["-vf", &filters.join(",")])
            .args(codec)
            .args(["-f", "null", "-"]);
        let said = match command::run(&mut command, PROBE) {
            Ok(done) if done.ok() => return Ok(device),
            Ok(done) => done.err() + &done.out(),
            Err(error) => error.to_string(),
        };
        let lines: Vec<&str> = said.trim().lines().collect();
        // ffmpeg's line about the encoder says more than its last one.
        let own = lines
            .iter()
            .find(|line| line.contains(&format!("[{encoder}")));
        let line = own.or(lines.last()).copied().unwrap_or("failed");
        let line = line
            .strip_prefix('[')
            .and_then(|l| l.split_once(']'))
            .map_or(line, |l| l.1);
        why = line.trim().chars().take(160).collect();
    }
    Err(why)
}

/// Which encoders work: all of them, or only until the first when `every` is
/// not wanted.
#[must_use]
pub fn detect_now(setting: &str, every: bool, ffmpeg: Option<PathBuf>) -> Detection {
    let ffmpeg = ffmpeg.or_else(|| which("ffmpeg", None));
    let mut found = Detection {
        setting: setting.into(),
        ffmpeg,
        ..Detection::default()
    };
    let Some(ffmpeg) = found.ffmpeg.clone() else {
        return found;
    };
    let listed = listed(&ffmpeg);
    let wanted = if setting == "auto" {
        ENCODERS.to_vec()
    } else {
        vec![setting]
    };
    for name in wanted {
        let works = if listed.iter().any(|other| other == name) {
            probe(&ffmpeg, name)
        } else {
            Err("not in this ffmpeg".into())
        };
        match works {
            Err(why) => drop(found.failed.insert(name.into(), why)),
            Ok(device) => {
                found.working.insert(name.into(), device);
                found.chosen.get_or_insert_with(|| name.into());
                if !every {
                    break;
                }
            }
        }
    }
    found
}

/// The same, tried out once an hour.
#[must_use]
pub fn detect(setting: &str) -> Detection {
    type Key = (Option<PathBuf>, String);
    static KEPT: Mutex<Option<HashMap<Key, (Instant, Detection)>>> = Mutex::new(None);
    let key = (which("ffmpeg", None), setting.to_owned());
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_default();
    if let Some((_, found)) = kept
        .get(&key)
        .filter(|(at, _)| at.elapsed() < Duration::from_hours(1))
    {
        return found.clone();
    }
    let found = detect_now(setting, false, key.0.clone());
    kept.insert(key, (Instant::now(), found.clone()));
    found
}

/// Everything one export needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub recording: String,
    pub folder: PathBuf,
    pub track: u64,
    pub monitor: u32,
    pub start_ms: f64,
    pub end_ms: f64,
    pub fps: u32,
    /// Of the recorded pictures.
    pub source_size: (u32, u32),
    /// Left, top, width, height in them.
    pub crop: Option<[u32; 4]>,
    pub size: (u32, u32),
    pub encoder: String,
    pub device: String,
    pub max_bytes: u64,
    pub helper: PathBuf,
    pub ffmpeg: PathBuf,
}

impl Plan {
    /// The same question gives the same file.
    #[must_use]
    pub fn key(&self) -> String {
        let tenth = |value: f64| (value * 10.0).round() / 10.0;
        let asked = json!([
            self.recording,
            self.track,
            tenth(self.start_ms),
            tenth(self.end_ms),
            self.fps,
            self.crop,
            self.size,
            self.encoder,
        ]);
        text::hex(&Sha256::digest(asked.to_string()))[..12].into()
    }

    #[must_use]
    pub fn seconds(&self) -> f64 {
        (self.end_ms - self.start_ms).max(0.0) / 1000.0
    }

    #[must_use]
    pub fn pictures(&self) -> u64 {
        (self.seconds() * f64::from(self.fps)) as u64 + 1
    }

    #[must_use]
    pub fn path(&self, suffix: &str) -> PathBuf {
        self.folder.join(format!("export-{}{suffix}", self.key()))
    }

    #[must_use]
    pub fn output(&self) -> PathBuf {
        self.path(".mp4")
    }

    #[must_use]
    pub fn helper_argv(&self) -> Vec<String> {
        vec![
            self.helper.display().to_string(),
            "export-frames".into(),
            self.folder.display().to_string(),
            self.track.to_string(),
            self.fps.to_string(),
            format!("{:.3}", self.start_ms),
            format!("{:.3}", self.end_ms),
        ]
    }

    /// ffmpeg gets whole pictures; it cuts and scales them itself.
    #[must_use]
    pub fn ffmpeg_argv(&self, output: &Path) -> Vec<String> {
        let Arguments {
            before,
            filters,
            codec,
        } = arguments(&self.encoder, &self.device);
        let mut all = Vec::new();
        let mut size = self.source_size;
        if let Some([left, top, width, height]) = self.crop {
            all.push(format!("crop={width}:{height}:{left}:{top}"));
            size = (width, height);
        }
        if size != self.size {
            all.push(format!(
                "scale={}:{}:flags=lanczos",
                self.size.0, self.size.1
            ));
        }
        all.extend(filters.iter().map(|filter| (*filter).to_owned()));
        let source = format!("{}x{}", self.source_size.0, self.source_size.1);
        let (fps, most) = (self.fps.to_string(), self.max_bytes.to_string());
        let (program, output) = (
            self.ffmpeg.display().to_string(),
            output.display().to_string(),
        );
        let words = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let mut argv = words(&[
            &program,
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
        ]);
        argv.extend(before);
        argv.extend(words(&[
            "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &source,
        ]));
        argv.extend(words(&[
            "-framerate",
            &fps,
            "-i",
            "-",
            "-vf",
            &all.join(","),
        ]));
        argv.extend(codec);
        argv.extend(words(&[
            "-fs",
            &most,
            "-movflags",
            "+faststart",
            "-an",
            "-f",
            "mp4",
            &output,
        ]));
        argv
    }

    /// The result of an export that ended; none when its file is gone.
    #[must_use]
    pub fn finished(&self) -> Option<Json> {
        let text = fs::read(self.path(".json")).ok()?;
        let result: Json = serde_json::from_slice(&text).ok()?;
        let done = result["state"] == "done" && self.output().is_file();
        (done || result["state"] == "failed").then_some(result)
    }

    /// Removes what a failed export left, so that the next one can try.
    pub fn forget(&self) {
        for suffix in [".json", ".job", ".plan.json", ".part.mp4"] {
            let _ = fs::remove_file(self.path(suffix));
        }
    }
}

/// Scaled down to the longest side, with even sides, which 4:2:0 needs.
#[must_use]
pub fn out_size(size: (u32, u32)) -> (u32, u32) {
    let longest = size.0.max(size.1);
    let even = |side: u32| {
        let ratio = f64::from(LONG_EDGE) / f64::from(longest);
        let side = if longest > LONG_EDGE {
            (f64::from(side) * ratio).round_ties_even() as u32
        } else {
            side
        };
        (side - side % 2).max(2)
    };
    (even(size.0), even(size.1))
}

/// Which track: the one of this monitor, the only one, or the one where most
/// changed. With its monitor, and why.
pub fn choose_track(
    tracks: &[Json],
    index: &[Json],
    monitor: Option<u32>,
) -> Result<(u64, u32, String), String> {
    let of = |(at, track): (usize, &Json)| {
        let number = track["track"].as_u64().unwrap_or(at as u64);
        (number, track["monitor"].as_u64().unwrap_or(0) as u32)
    };
    let known: Vec<(u64, u32)> = tracks.iter().enumerate().map(of).collect();
    let names = |skip: Option<u64>| {
        let shown = known.iter().filter(|(track, _)| Some(*track) != skip);
        shown
            .map(|(_, monitor)| format!("monitor {monitor}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(wanted) = monitor {
        let found = known.iter().find(|(_, monitor)| *monitor == wanted);
        return found
            .map(|(track, _)| (*track, wanted, format!("monitor {wanted}")))
            .ok_or_else(|| {
                format!(
                    "monitor {wanted} is not in this recording (it has {})",
                    names(None)
                )
            });
    }
    let changed = |track: u64| {
        let is_change = |line: &&Json| {
            line["track"].as_u64().unwrap_or(0) == track
                && line["first"] != true
                && line["pixels"].as_u64().unwrap_or(0) > 0
        };
        index.iter().filter(is_change).count()
    };
    match known[..] {
        [] => Err("the recording names no track".into()),
        [(track, monitor)] => Ok((
            track,
            monitor,
            format!("monitor {monitor}, the only one recorded"),
        )),
        _ => {
            let most = known
                .iter()
                .max_by_key(|(track, _)| (changed(*track), std::cmp::Reverse(*track)));
            let (track, monitor) = *most.expect("there are several");
            Ok((
                track,
                monitor,
                format!(
                    "monitor {monitor}, where most changed ({} frames); also recorded: {} (pass \
                 `monitor` for another)",
                    changed(track),
                    names(Some(track))
                ),
            ))
        }
    }
}

/// Where a recording ends: its whole length, or its last frame.
#[must_use]
pub fn default_end(summary: &Json, index: &[Json], track: u64) -> f64 {
    let mine = index
        .iter()
        .filter(|line| line["track"].as_u64().unwrap_or(0) == track);
    let last = mine.map(ms).fold(0.0, f64::max);
    let time = |name: &str| summary[name].as_f64().filter(|ms| *ms > 0.0);
    // The clock of a clip begins before the clip was taken.
    let length = time("ended_wall_ms")
        .zip(time("started_wall_ms"))
        .filter(|_| summary["kind"] != "clip")
        .map_or(0.0, |(end, start)| end - start);
    last.max(length)
}

/// The most an export may take: its own limit, what is left for all recordings,
/// and what is free on the disk.
#[must_use]
pub fn room(cfg: &Config, used: u64, free: Option<u64>) -> u64 {
    let desktop = &cfg.desktop;
    let total = megabytes(desktop.recording_total_max_mb).saturating_sub(used);
    let floor = megabytes(desktop.recording_min_free_mb);
    let on_disk = free.map_or(u64::MAX, |free| free.saturating_sub(floor));
    megabytes(desktop.export_max_mb).min(total).min(on_disk)
}

/// A small private file, whole or not at all.
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// Runs the helper and ffmpeg: the number of pictures the helper wrote.
fn pipeline(plan: &Plan, output: &Path) -> Result<Json, String> {
    let failed = |error: io::Error| error.to_string();
    let command = |argv: &[String]| {
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        command
    };
    let mut helper = command(&plan.helper_argv())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let pictures = helper.stdout.take().map_or_else(Stdio::null, Stdio::from);
    let ffmpeg = command(&plan.ffmpeg_argv(output))
        .stdin(pictures)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let ffmpeg = match ffmpeg {
        Ok(ffmpeg) => ffmpeg,
        Err(error) => {
            let _ = helper.kill();
            let _ = helper.wait();
            return Err(failed(error));
        }
    };
    let mut stderr = helper.stderr.take();
    let said = thread::spawn(move || {
        let mut said = String::new();
        if let Some(stderr) = &mut stderr {
            let _ = stderr.read_to_string(&mut said);
        }
        said
    });
    let ffmpeg = ffmpeg.wait_with_output().map_err(failed)?;
    let status = helper.wait().map_err(failed)?;
    let said = said.join().unwrap_or_default();
    let last = |text: &str, or: &str| {
        let line = text.trim().lines().last().unwrap_or(or).to_owned();
        line.chars().take(300).collect::<String>()
    };
    if !status.success() {
        return Err(last(&said, "the helper failed"));
    }
    if !ffmpeg.status.success() {
        return Err(last(
            &String::from_utf8_lossy(&ffmpeg.stderr),
            "ffmpeg failed",
        ));
    }
    if fs::metadata(output).map_or(0, |info| info.len()) == 0 {
        return Err("ffmpeg wrote nothing".into());
    }
    let answer = said
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok());
    Ok(answer.unwrap_or_default())
}

/// Makes the file, in the job's own process, and writes how it went next to it.
/// The MP4 gets its name only when it is whole.
pub fn run(plan: &Plan) -> Json {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let began = Instant::now();
    let part = plan.path(".part.mp4");
    let mut result = json!({
        "state": "failed", "key": plan.key(), "encoder": plan.encoder,
        "planned": plan.pictures(),
    });
    let made = pipeline(plan, &part).and_then(|written| {
        fs::rename(&part, plan.output()).map_err(|error| error.to_string())?;
        Ok(written)
    });
    match made {
        Err(error) => {
            let _ = fs::remove_file(&part);
            result["error"] = error.into();
        }
        Ok(written) => {
            let count = |name: &str| written[name].as_u64().unwrap_or(0);
            result["state"] = "done".into();
            result["bytes"] = fs::metadata(plan.output())
                .map_or(0, |info| info.len())
                .into();
            result["pictures"] = count("pictures").into();
            result["decoded"] = count("decoded").into();
            result["truncated"] = (written["stopped_early"] == true).into();
        }
    }
    let short = |seconds: f64| (seconds * 100.0).round() / 100.0;
    result["seconds"] = short(began.elapsed().as_secs_f64()).into();
    let new = plan.path(".json.tmp");
    let written = write_private(&new, &result.to_string())
        .and_then(|()| fs::rename(&new, plan.path(".json")));
    if let Err(error) = written {
        eprintln!("the export's result was not written: {error}");
    }
    result
}

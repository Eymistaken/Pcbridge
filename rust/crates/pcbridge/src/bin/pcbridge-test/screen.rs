//! Pictures of the screen, recordings, text in pictures and links to them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pcbridge::desktop::capture::{self, Shot};
use pcbridge::desktop::export::{self, Plan};
use pcbridge::desktop::frames::{self, Areas, Rect, Scope, Wait};
use pcbridge::desktop::ocr::{self, Match, Word};
use pcbridge::desktop::provider::{Place, Wanted};
use pcbridge::desktop::recording;
use pcbridge::{picture, shots};
use serde_json::{Value as Json, json};

use crate::core::{config, one, value};
use crate::native::refused;
use crate::parts::Fake;
use crate::{Answer, Objects, give, take};

pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 7] = [
        "capture",
        "picture",
        "recording",
        "frames",
        "export",
        "ocr",
        "shots",
    ];
    let (module, method) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    Some(match module {
        "capture" => capture_call(method, args),
        "picture" => picture_call(method, args),
        "recording" => recording_call(method, args),
        "frames" => frames_call(method, args),
        "export" => export_call(method, args),
        "ocr" => ocr_call(method, args),
        _ => shots_call(objects, method, args),
    })
}

fn decoded(text: &str) -> Result<Vec<u8>, String> {
    STANDARD.decode(text).map_err(|error| error.to_string())
}

fn capture_call(method: &str, args: Json) -> Answer {
    match method {
        "capture" => {
            type Args = (
                String,
                PathBuf,
                u32,
                bool,
                Fake,
                Vec<PathBuf>,
                Vec<PathBuf>,
                Option<capture::Region>,
            );
            let (what, folder, long_edge, pointer, screen, copies, reserved, region): Args =
                take(args)?;
            let wanted = Wanted {
                what: &what,
                folder: &folder,
                long_edge,
                pointer,
                copies: &copies,
                reserved: &reserved,
                region,
            };
            give(capture::capture(&wanted, &screen).map_err(refused)?)
        }
        "to_global" => {
            type Args = (i32, i32, Option<String>, Option<String>, Vec<PathBuf>, f64);
            let (x, y, monitor, shot, folders, guard): Args = take(args)?;
            let place = Place {
                monitor: monitor.as_deref(),
                shot: shot.as_deref(),
                folders: &folders,
            };
            give(capture::to_global((x, y), place, guard).map_err(refused)?)
        }
        "region" => {
            type Args = ([i32; 4], Option<String>, Option<String>, Vec<PathBuf>);
            let (area, monitor, shot, folders): Args = take(args)?;
            let place = Place {
                monitor: monitor.as_deref(),
                shot: shot.as_deref(),
                folders: &folders,
            };
            give(capture::region(area, place).map_err(refused)?)
        }
        "load" => {
            let (id, folders): (String, Vec<PathBuf>) = take(args)?;
            give(capture::load(&id, &folders).map_err(refused)?)
        }
        "save_record" => {
            let (shot, folder): (Shot, Option<PathBuf>) = take(args)?;
            let saved = capture::save_record(&shot, folder.as_deref());
            give(saved.map_err(|error| error.to_string())?)
        }
        "shot" => {
            // What can be calculated from one.
            let (shot,): (Shot,) = take(args)?;
            Ok(json!({
                "label": shot.label(),
                "units": shot.units(),
                "age": shot.age(),
                "record": shot.record(),
                "legibility_note": capture::legibility_note(&shot),
                "oversize_note": capture::oversize_note(&shot),
            }))
        }
        "shot_to_global" => {
            let (shot, x, y): (Shot, i32, i32) = take(args)?;
            Ok(json!([shot.to_global(x, y), shot.covers(x, y)]))
        }
        "delivered" => {
            let (shot, brighten): (Shot, bool) = take(args)?;
            give(capture::delivered(&shot, brighten).map_err(refused)?)
        }
        "check_source_size" => {
            let (monitor, size) = take(args)?;
            give(capture::check_source_size(&monitor, size).map_err(refused)?)
        }
        "frame_area" => {
            let (region, size) = take(args)?;
            give(capture::frame_area(&region, size))
        }
        "publish" => {
            let (source, target): (PathBuf, PathBuf) = take(args)?;
            give(capture::publish(&source, &target).map_err(|error| error.to_string())?)
        }
        "sweep_staging" => {
            let (folder, now): (PathBuf, f64) = take(args)?;
            give(capture::sweep_staging(&folder, now))
        }
        "is_shot_id" => give(capture::is_shot_id(&one(args)?)),
        "set_max_pixels" => {
            let (pixels,) = take(args)?;
            capture::set_max_pixels(pixels);
            give(())
        }
        "max_pixels" => give(capture::max_pixels()),
        _ => Err(format!("the capture has no {method}")),
    }
}

fn picture_call(method: &str, args: Json) -> Answer {
    match method {
        "fitting" => {
            let (size, long_edge, max_pixels) = take(args)?;
            give(picture::fitting(size, long_edge, max_pixels))
        }
        "brighten" => {
            let (image, done) = picture::brighten(&picture::read(&decoded(&one(args)?)?)?);
            Ok(json!([STANDARD.encode(picture::png(&image)), done]))
        }
        "png_size" => give(picture::png_size(&decoded(&one(args)?)?)),
        _ => Err(format!("the pictures have no {method}")),
    }
}

fn recording_call(method: &str, args: Json) -> Answer {
    match method {
        "folder" => give(recording::folder(&config(value(args)?)?)),
        "is_id" => give(recording::is_id(&one(args)?)),
        "is_possible" => {
            let (kind,) = take(args)?;
            give(recording::is_possible(kind))
        }
        "default_fps" => {
            let (cfg, seconds): (Json, Option<u64>) = take(args)?;
            give(recording::default_fps(&config(cfg)?, seconds))
        }
        "read_index" => give(recording::read_index(&value::<PathBuf>(args)?)),
        "list" => give(recording::list(&config(value(args)?)?)),
        "find" => {
            let (cfg, id): (Json, String) = take(args)?;
            give(recording::find(&config(cfg)?, &id))
        }
        "free_bytes" => give(recording::free_bytes(&config(value(args)?)?)),
        "space" => {
            let space = recording::space(&config(value(args)?)?);
            Ok(json!({
                "params": space, "used": space.used, "free": space.free,
                "refusal": space.refusal,
            }))
        }
        "sweep" => {
            let (cfg, now): (Json, Option<f64>) = take(args)?;
            give(recording::sweep(&config(cfg)?, now))
        }
        "bytes_text" => {
            let (bytes,) = take(args)?;
            give(recording::bytes_text(bytes))
        }
        "end_text" => give(recording::end_text(&value(args)?)),
        "timeline" => {
            let (index,): (Vec<Json>,) = take(args)?;
            give(recording::timeline(&index))
        }
        "key_frames" => {
            let (index, count): (Vec<Json>, usize) = take(args)?;
            give(recording::key_frames(&index, count))
        }
        "describe" => {
            let (summary, bytes, frames): (Json, Option<u64>, Option<usize>) = take(args)?;
            give(recording::describe(&summary, bytes, frames))
        }
        _ => Err(format!("the recordings have no {method}")),
    }
}

fn frames_call(method: &str, args: Json) -> Answer {
    match method {
        "areas_of" => {
            let (entries, key): (Vec<Json>, String) = take(args)?;
            give(
                frames::areas_of(&entries, &key)
                    .into_iter()
                    .collect::<Vec<_>>(),
            )
        }
        "scope_for" => {
            let (areas, region, monitor): (Vec<(u32, Rect)>, Option<Rect>, Option<u32>) =
                take(args)?;
            give(frames::scope_for(
                &areas.into_iter().collect::<Areas>(),
                region,
                monitor,
            )?)
        }
        "changed" => {
            let (scope, line): (Scope, Json) = take(args)?;
            give(scope.changed(&line))
        }
        "window" => {
            let (index, start, end): (Vec<Json>, Option<f64>, Option<f64>) = take(args)?;
            give(frames::window(&index, start, end))
        }
        "at_times" => {
            let (index, times, scope): (Vec<Json>, Vec<f64>, Scope) = take(args)?;
            give(frames::at_times(&index, &times, &scope))
        }
        "in_range" => {
            let (index, scope, count): (Vec<Json>, Scope, usize) = take(args)?;
            give(frames::in_range(&index, &scope, count))
        }
        "changes" => {
            let (index, scope, count): (Vec<Json>, Scope, usize) = take(args)?;
            give(frames::changes(&index, &scope, count))
        }
        "bursts" => {
            let (index, scope): (Vec<Json>, Scope) = take(args)?;
            give(frames::bursts(&index, &scope))
        }
        "timeline" => {
            let (index, scope): (Vec<Json>, Scope) = take(args)?;
            give(frames::timeline(&index, &scope))
        }
        "clock" => give(frames::clock(&value(args)?)),
        "label" => give(frames::label(&value(args)?)),
        "crop" => {
            let (meta, region, size): (Json, Rect, (u32, u32)) = take(args)?;
            give(frames::crop(&meta, region, size)?)
        }
        "pixel_budget" => {
            let (count, most) = take(args)?;
            give(frames::pixel_budget(count, most))
        }
        "cut" => {
            let (png, meta, region): (String, Json, Option<Rect>) = take(args)?;
            let image = frames::cut(&decoded(&png)?, &meta, region)?;
            give(STANDARD.encode(picture::png(&image)))
        }
        "encode" => {
            let (png, edge, pixels, bytes): (String, u32, u64, usize) = take(args)?;
            let image = picture::read(&decoded(&png)?)?;
            let (data, size) = frames::encode(&image, edge, pixels, bytes);
            Ok(json!([STANDARD.encode(data), size]))
        }
        "sheet" => {
            let (cells,): (Vec<(String, String)>,) = take(args)?;
            let cells: Result<Vec<_>, String> = cells
                .into_iter()
                .map(|(png, label)| Ok((picture::read(&decoded(&png)?)?, label)))
                .collect();
            let sheet = frames::sheet(&cells?)?;
            Ok(json!([
                STANDARD.encode(sheet.png),
                sheet.size,
                sheet.columns
            ]))
        }
        "spent" => {
            let (mut spent, size, left): (frames::Spent, usize, usize) = take(args)?;
            let shown = json!([spent.has_room(size), spent.is_full(), spent.share(left)]);
            spent.take(size);
            Ok(json!([shown, spent]))
        }
        "wait_new" => {
            let (scope, until_start, quiet, now): (Scope, bool, u64, f64) = take(args)?;
            give(Wait::new(scope, until_start, quiet, now))
        }
        "wait_feed" => {
            let (mut wait, lines, now): (Wait, Vec<Json>, f64) = take(args)?;
            let done = wait.feed(&lines, now);
            Ok(json!([done, wait]))
        }
        _ => Err(format!("the frames have no {method}")),
    }
}

fn export_call(method: &str, args: Json) -> Answer {
    match method {
        "detect" => {
            let (setting, every, ffmpeg): (String, bool, Option<PathBuf>) = take(args)?;
            let found = export::detect_now(&setting, every, ffmpeg);
            Ok(json!({
                "found": found, "device": found.device(), "problem": found.problem(),
                "summary": found.summary(),
            }))
        }
        "plan" => {
            let (plan, output): (Plan, PathBuf) = take(args)?;
            Ok(json!({
                "key": plan.key(), "seconds": plan.seconds(), "pictures": plan.pictures(),
                "output": plan.output(), "helper_argv": plan.helper_argv(),
                "ffmpeg_argv": plan.ffmpeg_argv(&output), "finished": plan.finished(),
            }))
        }
        "forget" => {
            let (plan,): (Plan,) = take(args)?;
            plan.forget();
            give(())
        }
        "run" => {
            let (plan,): (Plan,) = take(args)?;
            give(export::run(&plan))
        }
        "out_size" => {
            let (size,) = take(args)?;
            give(export::out_size(size))
        }
        "choose_track" => {
            let (tracks, index, monitor): (Vec<Json>, Vec<Json>, Option<u32>) = take(args)?;
            give(export::choose_track(&tracks, &index, monitor)?)
        }
        "default_end" => {
            let (summary, index, track): (Json, Vec<Json>, u64) = take(args)?;
            give(export::default_end(&summary, &index, track))
        }
        "room" => {
            let (cfg, used, free): (Json, u64, Option<u64>) = take(args)?;
            give(export::room(&config(cfg)?, used, free))
        }
        _ => Err(format!("the export has no {method}")),
    }
}

fn ocr_call(method: &str, args: Json) -> Answer {
    let failed = |problem: ocr::Problem| json!({ "ocr": problem }).to_string();
    match method {
        "available" => give(ocr::available(&value::<String>(args)?).err()),
        "read" => {
            let (png, languages, seconds): (PathBuf, String, f64) = take(args)?;
            let words = ocr::read(&png, &languages, Duration::from_secs_f64(seconds));
            give(words.map_err(failed)?)
        }
        "parse" => {
            let (table, factor): (String, f64) = take(args)?;
            give(ocr::parse(&table, factor).map_err(failed)?)
        }
        "fold" => give(ocr::fold(&value::<String>(args)?)),
        "find" => {
            let (words, query): (Vec<Word>, String) = take(args)?;
            give(ocr::find(&words, &query))
        }
        "nearest_lines" => {
            let (words, query): (Vec<Word>, String) = take(args)?;
            give(ocr::nearest_lines(&words, &query))
        }
        "is_seen" => {
            let (matches,): (Vec<Match>,) = take(args)?;
            give(ocr::is_seen(&matches))
        }
        _ => Err(format!("the ocr has no {method}")),
    }
}

fn shots_call(objects: &Objects, method: &str, args: Json) -> Answer {
    let failed = |error: std::io::Error| error.to_string();
    if method == "new" {
        let cfg = Arc::new(config(value(args)?)?);
        return Ok(objects.keep(shots::Store::new(cfg).map_err(failed)?));
    }
    let (number, rest): (u64, Json) = take(args)?;
    let store = objects.get::<shots::Store>(number)?;
    match method {
        "folder" => give(&store.folder),
        "publish" => give(store.publish(&value::<PathBuf>(rest)?).map_err(failed)?),
        "find" => give(store.find(&value::<String>(rest)?)),
        "sweep" => give(store.sweep()),
        "counts" => give(store.counts()),
        _ => Err(format!("the shots have no {method}")),
    }
}

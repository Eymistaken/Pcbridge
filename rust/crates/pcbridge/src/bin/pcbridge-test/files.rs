//! The `fs_*` tools' reading and writing.

use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pcbridge::files::{self, Edit, Part, Wanted};
use serde_json::{Value as Json, json};

use crate::core::{one, path};
use crate::{Answer, Objects, give, take};

fn bytes(text: Option<String>) -> Result<Option<Vec<u8>>, String> {
    text.map(|text| STANDARD.decode(text).map_err(|error| error.to_string()))
        .transpose()
}

pub fn call(_: &mut Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    if !name.starts_with("files.") {
        return None;
    }
    let args = args.take()?;
    Some(answer(name, args))
}

fn answer(name: &str, args: Json) -> Answer {
    match name {
        "files.facts" => Ok(json!({
            "page_min": files::PAGE_MIN,
            "page_max": files::PAGE_MAX,
            "b64_page_max": files::B64_PAGE_MAX,
        })),
        "files.snapshot" => give(files::snapshot(&path(args)?)?),
        "files.read_page" => {
            let (path, wanted): (PathBuf, Wanted) = take(args)?;
            let page = files::read_page(&path, &wanted)?;
            let shown = [
                files::format_page(&page, false),
                files::format_page(&page, true),
            ];
            Ok(json!({ "page": page, "shown": shown }))
        }
        "files.fence_for" => give(files::fence_for(&one(args)?)),
        "files.number_lines" => {
            let (text, first, continues): (String, usize, bool) = take(args)?;
            give(files::number_lines(&text, first, continues))
        }
        "files.chunk_bytes" => {
            let (chars,): (usize,) = take(args)?;
            give(files::chunk_bytes(chars))
        }
        "files.read_chunk" => {
            let (path, cursor, chars): (PathBuf, Option<String>, usize) = take(args)?;
            let chunk = files::read_chunk(&path, cursor.as_deref(), chars)?;
            Ok(json!({
                "data": STANDARD.encode(&chunk.data),
                "start": chunk.start,
                "next_cursor": chunk.next_cursor,
                "shown": files::format_chunk(&chunk),
            }))
        }
        "files.write" => {
            type Args = (PathBuf, String, Option<String>, Option<String>);
            let (path, data, expected, before): Args = take(args)?;
            let (data, before) = (bytes(Some(data))?.unwrap_or_default(), bytes(before)?);
            give(files::write(
                &path,
                &data,
                expected.as_deref(),
                before.as_deref(),
            )?)
        }
        "files.apply_edits" => {
            let (path, edits): (PathBuf, Vec<Edit>) = take(args)?;
            let done = files::apply_edits(&path, &edits)?;
            Ok(json!({
                "before": STANDARD.encode(&done.before),
                "after": STANDARD.encode(&done.after),
                "replacements": done.replacements,
                "lines": done.lines,
                "diff": done.diff,
            }))
        }
        "files.trim_diff" => {
            let (diff, limit): (String, usize) = take(args)?;
            give(files::trim_diff(&diff, limit))
        }
        "files.image_preview" => {
            let path = path(args)?;
            let shown = files::image_preview(&path, &files::snapshot(&path)?)?;
            Ok(json!([STANDARD.encode(shown.data), shown.mime, shown.note]))
        }
        "files.staging_path" => give(files::staging_path(&path(args)?)),
        "files.decode_base64" => give(STANDARD.encode(files::decode_base64(&one(args)?)?)),
        "files.upload_chunk" => {
            let (path, data, part): (PathBuf, String, Part) = take(args)?;
            let data = bytes(Some(data))?.unwrap_or_default();
            give(files::upload_chunk(&path, &data, &part)?)
        }
        "files.search" => {
            let (root, query, limit): (PathBuf, String, usize) = take(args)?;
            give(files::search(&root, &query, limit))
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

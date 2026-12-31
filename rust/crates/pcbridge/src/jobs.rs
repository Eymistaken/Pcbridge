//! Background jobs.
//!
//! ```text
//! <state_dir>/jobs/<id>/meta.json    what it is
//!                      /out.log      what it printed
//!                      /exit_code    written when it ends
//! ```
//!
//! Everything is on disk, so a job can be followed after a restart. With
//! `use_scopes` each job runs in a systemd scope of its own: it then outlives
//! the daemon being restarted or crashing (measured), while an explicit
//! `pcbridge stop` still ends it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::executables::which;
use crate::oscompat::{self, pid_alive, reason};
use crate::shell::{join, quote};

/// Seconds since 1970.
#[must_use]
pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// What to run, and what to remember about it.
#[derive(Clone, Debug)]
pub struct Start<'a> {
    pub kind: &'a str,
    pub argv: &'a [String],
    pub cwd: &'a Path,
    pub label: &'a str,
    /// How the output is read: `claude_stream_json`, `agy_json` or `plain`.
    pub parser: &'a str,
    /// Seconds; 0 is no limit. A default limit once closed a browser that was
    /// opened through `shell_run_background`.
    pub timeout: i64,
    pub env: BTreeMap<String, String>,
    pub extra: Map<String, Json>,
    /// Some programs print only to a terminal; they get a fake one.
    pub pty: bool,
}

impl<'a> Start<'a> {
    #[must_use]
    pub fn new(kind: &'a str, argv: &'a [String], cwd: &'a Path) -> Self {
        Self {
            kind,
            argv,
            cwd,
            label: "",
            parser: "plain",
            timeout: 0,
            env: BTreeMap::new(),
            extra: Map::new(),
            pty: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Listed {
    pub job_id: String,
    pub kind: Json,
    pub label: Json,
    pub status: String,
    pub started: Json,
    pub elapsed_seconds: f64,
    pub cwd: Json,
}

pub struct Jobs {
    pub dir: PathBuf,
    pub use_scopes: AtomicBool,
}

/// How a job is doing: its record with `status` (`running`, `finished`,
/// `failed`, `timeout` or `vanished`), `exit_code` and `elapsed_seconds`.
pub type Status = Map<String, Json>;

impl Jobs {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            use_scopes: AtomicBool::new(false),
        })
    }

    #[must_use]
    pub fn job_dir(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    fn exit_file(&self, id: &str) -> PathBuf {
        self.job_dir(id).join("exit_code")
    }

    pub fn read_meta(&self, id: &str) -> Result<Status, String> {
        let unknown = || format!("job not found: {id}");
        // An id is a name and never a path.
        if id.is_empty() || id.contains('/') || id.starts_with('.') {
            return Err(unknown());
        }
        let text = match fs::read_to_string(self.job_dir(id).join("meta.json")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(unknown()),
            other => other.map_err(|error| reason(&error))?,
        };
        serde_json::from_str(&text)
            .map_err(|error| format!("the record of {id} is damaged: {error}"))
    }

    fn write_meta(&self, id: &str, meta: &Status) -> io::Result<()> {
        let text = serde_json::to_string_pretty(meta)?;
        fs::write(self.job_dir(id).join("meta.json"), text)
    }

    /// Starts it and returns its id.
    pub fn start(&self, job: Start) -> Result<String, String> {
        let unwritable = |error: io::Error| {
            format!(
                "Cannot write the job record under {} ({}); the job was NOT started. Free disk \
                 space or fix the permissions of pcbridge's state directory, then try again.",
                self.dir.display(),
                reason(&error)
            )
        };
        let mut random = [0; 3];
        getrandom::fill(&mut random).map_err(|error| error.to_string())?;
        let time = chrono::Local::now();
        let [a, b, c] = random;
        let id = format!("{}-{a:02x}{b:02x}{c:02x}", time.format("%Y%m%d-%H%M%S"));
        let folder = self.job_dir(&id);
        // Proved before anything runs: a job without a record is one that no
        // tool can see or stop.
        let probe = folder.join(".write-probe");
        fs::create_dir_all(&folder)
            .and_then(|()| fs::write(&probe, [b'x'; 4096]))
            .and_then(|()| fs::remove_file(&probe))
            .map_err(unwritable)?;

        let command = join(job.argv);
        let line = if job.pty {
            format!("script -qec {} /dev/null", quote(&command))
        } else {
            command.clone()
        };
        let log = quote(&folder.join("out.log").to_string_lossy());
        let exit = quote(&self.exit_file(&id).to_string_lossy());
        let wrapper = format!("{line} > {log} 2>&1; printf %s $? > {exit}");
        let scoped =
            self.use_scopes.load(Ordering::Relaxed) && which("systemd-run", None).is_some();
        let scope = scoped.then(|| format!("pcbridge-job-{id}.scope"));
        let mut process = match &scope {
            None => Command::new("bash"),
            Some(scope) => {
                let mut process = Command::new("systemd-run");
                process.args(["--user", "--scope", "--quiet", "--collect"]);
                process.arg(format!("--unit={scope}")).args(["--", "bash"]);
                process
            }
        };
        if std::env::var_os("TERM").is_none() {
            process.env("TERM", "dumb");
        }
        process
            .args(["-lc", &wrapper])
            .env("PCBRIDGE_JOB_ID", &id)
            .envs(&job.env)
            .current_dir(job.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is safe to call between fork and exec.
        unsafe {
            process.pre_exec(|| Ok(rustix::process::setsid().map(drop)?));
        }
        let mut child = process.spawn().map_err(|error| {
            let _ = fs::remove_dir_all(&folder);
            format!(
                "the job could not start in {}: {}",
                job.cwd.display(),
                reason(&error)
            )
        })?;
        let pid = child.id();
        // Without someone waiting for it, it would stay a zombie.
        thread::spawn(move || child.wait());

        let started = now();
        let deadline = (job.timeout > 0).then_some(started + job.timeout as f64);
        let mut meta = Map::new();
        let mut add = |key: &str, value: Json| meta.insert(key.into(), value);
        add("id", id.as_str().into());
        add("kind", job.kind.into());
        add("label", job.label.into());
        add("argv", job.argv.into());
        add("command", command.into());
        add("cwd", job.cwd.to_string_lossy().into());
        add(
            "parser",
            if job.parser.is_empty() {
                "plain"
            } else {
                job.parser
            }
            .into(),
        );
        add("pid", pid.into());
        add("started_at", started.into());
        add(
            "started_at_h",
            time.format("%Y-%m-%d %H:%M:%S").to_string().into(),
        );
        add("timeout", job.timeout.max(0).into());
        add("pty", job.pty.into());
        add("scope", scope.into());
        add("deadline", deadline.into());
        meta.extend(job.extra);
        if let Err(error) = self.write_meta(&id, &meta) {
            let _ = oscompat::end_group(pid as i32, false, true);
            return Err(unwritable(error));
        }
        Ok(id)
    }

    fn exit_code(&self, id: &str) -> Option<i64> {
        let text = fs::read_to_string(self.exit_file(id)).ok()?;
        let text = text.trim();
        Some(if text.is_empty() {
            0
        } else {
            text.parse().unwrap_or(-1)
        })
    }

    pub fn status(&self, id: &str) -> Result<Status, String> {
        let mut meta = self.read_meta(id)?;
        let pid = meta.get("pid").and_then(Json::as_i64).unwrap_or(0) as i32;
        let alive = self.exit_code(id).is_none() && pid_alive(pid);
        // Looked at again: it may have ended between the two.
        let (status, code) = match self.exit_code(id) {
            Some(code) => (if code == 0 { "finished" } else { "failed" }, Some(code)),
            None if !alive => ("vanished", None),
            None => {
                let deadline = meta.get("deadline").and_then(Json::as_f64);
                if deadline.is_some_and(|deadline| now() > deadline) {
                    self.cancel(id)?;
                    ("timeout", None)
                } else {
                    ("running", None)
                }
            }
        };
        if code.is_some() && !meta.contains_key("finished_at") {
            let ended = fs::metadata(self.exit_file(id)).and_then(|info| info.modified());
            let ended = ended
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
            meta.insert(
                "finished_at".into(),
                ended.map(|time| time.as_secs_f64()).into(),
            );
            let _ = self.write_meta(id, &meta);
        }
        let end = meta
            .get("finished_at")
            .and_then(Json::as_f64)
            .unwrap_or_else(now);
        let start = meta.get("started_at").and_then(Json::as_f64).unwrap_or(end);
        meta.insert("status".into(), status.into());
        meta.insert("exit_code".into(), code.into());
        let elapsed = ((end - start) * 10.0).round() / 10.0;
        meta.insert("elapsed_seconds".into(), elapsed.into());
        Ok(meta)
    }

    #[must_use]
    pub fn read_log(&self, id: &str) -> String {
        let log = fs::read(self.job_dir(id).join("out.log")).unwrap_or_default();
        // A program on a fake terminal ends its lines with both.
        String::from_utf8_lossy(&log)
            .replace("\r\n", "\n")
            .replace('\r', "\n")
    }

    /// The newest first.
    #[must_use]
    pub fn list(&self, limit: usize, only_running: bool) -> Vec<Listed> {
        let entries = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let mut ids: Vec<String> = entries
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        let jobs = ids
            .iter()
            .filter_map(|id| self.status(id).ok())
            .filter_map(|mut meta| {
                let status = meta["status"].as_str()?.to_owned();
                let mut take = |key: &str| meta.remove(key).unwrap_or_default();
                Some(Listed {
                    job_id: take("id").as_str()?.to_owned(),
                    kind: take("kind"),
                    label: take("label"),
                    status,
                    started: take("started_at_h"),
                    elapsed_seconds: take("elapsed_seconds").as_f64()?,
                    cwd: take("cwd"),
                })
            });
        jobs.filter(|job| !only_running || job.status == "running")
            .take(limit)
            .collect()
    }

    #[must_use]
    pub fn running(&self) -> usize {
        self.list(200, true).len()
    }

    pub fn cancel(&self, id: &str) -> Result<&'static str, String> {
        let meta = self.read_meta(id)?;
        let pid = meta.get("pid").and_then(Json::as_i64).unwrap_or(0) as i32;
        if !pid_alive(pid) {
            return Ok("the job was not running");
        }
        let _ = oscompat::end_group(pid, false, false);
        let end = Instant::now() + Duration::from_secs(3);
        while pid_alive(pid) && Instant::now() < end {
            thread::sleep(Duration::from_millis(50));
        }
        if pid_alive(pid) {
            let _ = oscompat::end_group(pid, true, false);
        }
        let exit = self.exit_file(id);
        if !exit.exists() {
            fs::write(exit, "130").map_err(|error| reason(&error))?;
        }
        Ok("job stopped")
    }

    /// Its status when it ends, or after so many seconds.
    pub fn wait(&self, id: &str, seconds: f64) -> Result<Status, String> {
        let end = Instant::now() + Duration::from_secs_f64(seconds.max(0.0));
        loop {
            let status = self.status(id)?;
            let left = end.saturating_duration_since(Instant::now());
            if status["status"] != "running" || left.is_zero() {
                return Ok(status);
            }
            thread::sleep(left.min(Duration::from_millis(250)));
        }
    }
}

/// What a job's output says.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    pub session_id: Option<String>,
    pub steps: Vec<String>,
    pub final_answer: Option<String>,
    pub is_error: bool,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub num_turns: Option<i64>,
    pub total_tokens: Option<i64>,
    /// The model that really ran, when the output names it.
    pub actual_model: Option<String>,
    pub warnings: Vec<String>,
    /// The last lines that were no JSON.
    pub unparsed: Vec<String>,
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1B(?:[@-Z\\-_]|\[[0-?]*[ -/]*[@-~])|\r").expect("the pattern is valid")
});
static SESSION_ID: LazyLock<Regex> = LazyLock::new(|| {
    let id = "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}";
    let pattern = format!(r"(?:conversation[_ -]?id|session[_ -]?id)\D{{0,4}}({id})");
    Regex::new(&pattern).expect("the pattern is valid")
});

/// The text without colors and carriage returns.
#[must_use]
pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

/// The end of a long text.
#[must_use]
pub fn tail_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(count - limit).collect();
    format!("…(truncated)…\n{tail}")
}

/// On one line, and not longer than `limit`.
fn short(value: &Json, limit: usize) -> String {
    let text = value
        .as_str()
        .map_or_else(|| crate::json::line(value), String::from);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit - 1).chain(['…']).collect()
}

fn string(value: &Json, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(String::from)
}

/// `claude -p --output-format stream-json --verbose`.
fn parse_claude(text: &str) -> Summary {
    let mut out = Summary::default();
    let mut used: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        // Agents mix plain lines, such as a notice of an update, into it.
        let event = Some(line).filter(|line| line.starts_with('{'));
        let Some(event) = event.and_then(|line| serde_json::from_str::<Json>(line).ok()) else {
            out.unparsed.push(strip_ansi(line));
            continue;
        };
        let blocks = event["message"]["content"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        match event["type"].as_str().unwrap_or_default() {
            "system" if event["subtype"] == "init" => {
                out.session_id = string(&event, "session_id").or(out.session_id);
                out.actual_model = string(&event, "model").or(out.actual_model);
                out.steps.push(format!(
                    "· session started (model: {}, directory: {})",
                    event["model"].as_str().unwrap_or("?"),
                    event["cwd"].as_str().unwrap_or("?")
                ));
            }
            "assistant" => {
                out.steps.extend(
                    blocks
                        .iter()
                        .filter_map(|block| match block["type"].as_str()? {
                            "text" => {
                                let text = block["text"].as_str()?.trim();
                                (!text.is_empty())
                                    .then(|| format!("· {}", short(&text.into(), 400)))
                            }
                            "tool_use" => Some(format!(
                                "→ tool: {} ({})",
                                block["name"].as_str().unwrap_or("?"),
                                short(&block["input"], 120)
                            )),
                            _ => None,
                        }),
                )
            }
            "user" => {
                let results = blocks.iter().filter(|block| block["type"] == "tool_result");
                out.steps.extend(results.map(|block| {
                    let content = &block["content"];
                    let body = content.as_array().map(|parts| {
                        let parts = parts.iter().filter_map(|part| part["text"].as_str());
                        Json::from(parts.collect::<Vec<_>>().join(" "))
                    });
                    format!("← result: {}", short(body.as_ref().unwrap_or(content), 120))
                }));
            }
            "result" => {
                out.session_id = string(&event, "session_id").or(out.session_id);
                out.final_answer = event["result"].as_str().map(String::from);
                out.cost_usd = event["total_cost_usd"].as_f64();
                out.duration_ms = event["duration_ms"].as_f64().map(|ms| ms as i64);
                out.num_turns = event["num_turns"].as_i64();
                out.is_error = event["is_error"] == true || event["subtype"] != "success";
                // Its keys are the models that really ran, to compare with the
                // one that was asked for.
                let models = event["modelUsage"].as_object();
                used = models.map_or(used, |models| models.keys().cloned().collect());
            }
            _ => {}
        }
    }
    used.retain(|model| !model.is_empty());
    if !used.is_empty() {
        out.actual_model = Some(used.join(", "));
    }
    let old = out.unparsed.len().saturating_sub(20);
    out.unparsed.drain(..old);
    out
}

/// What a CLI prints when the model or the effort was not taken. A job on the
/// wrong model must not look like a success.
fn model_warnings(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    [
        (
            "using the default model instead",
            "The CLI ignored the requested model and fell back to its default.",
        ),
        (
            "requires --effort",
            "The model needed an effort as well; the call was refused.",
        ),
        (
            "invalid model selection",
            "Invalid model/effort combination — the CLI refused the call.",
        ),
    ]
    .into_iter()
    .filter(|(needle, _)| text.contains(needle))
    .map(|(_, warning)| warning.into())
    .collect()
}

fn plain(text: &str) -> Summary {
    let id = SESSION_ID.captures(text).map(|found| found[1].to_owned());
    Summary {
        session_id: id,
        final_answer: Some(text.into()),
        warnings: model_warnings(text),
        ..Summary::default()
    }
}

/// `agy -p --output-format json`: one object at the end, or none when it
/// failed or still runs.
fn parse_agy(text: &str) -> Summary {
    let lines = text.lines().rev().map(str::trim);
    let objects = lines.filter(|line| line.starts_with('{') && line.ends_with('}'));
    let object = objects
        .filter_map(|line| serde_json::from_str::<Json>(line).ok())
        .next();
    let Some(object) = object else {
        let out = plain(text);
        return Summary {
            is_error: !out.warnings.is_empty(),
            ..out
        };
    };
    let warnings = model_warnings(text);
    let status = object["status"].as_str().unwrap_or_default().to_uppercase();
    let seconds = &object["duration_seconds"];
    let seconds = seconds.as_f64().or_else(|| seconds.as_str()?.parse().ok());
    Summary {
        session_id: string(&object, "conversation_id"),
        final_answer: object["response"].as_str().map(String::from),
        is_error: !warnings.is_empty() || !(status.is_empty() || status == "SUCCESS"),
        num_turns: object["num_turns"].as_i64(),
        duration_ms: seconds.map(|seconds| (seconds * 1000.0) as i64),
        total_tokens: object["usage"]["total_tokens"].as_i64(),
        warnings,
        ..Summary::default()
    }
}

#[must_use]
pub fn summarize(text: &str, parser: &str) -> Summary {
    match parser {
        "claude_stream_json" => parse_claude(text),
        "agy_json" => parse_agy(&strip_ansi(text)),
        _ => plain(&strip_ansi(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_never_leaves_the_jobs_folder() {
        let jobs = Jobs {
            dir: "/tmp".into(),
            use_scopes: AtomicBool::new(false),
        };
        for id in ["", "..", "../etc", "/etc", ".hidden"] {
            assert_eq!(jobs.read_meta(id), Err(format!("job not found: {id}")));
        }
    }
}

//! Jobs, the audit log, sessions and staying awake.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use pcbridge::jobs::{self, Jobs, Start};
use pcbridge::power::{self, KeepAwake, Method, World};
use pcbridge::session::{self, Entered, PerSession, Session};
use pcbridge::{audit, sysinfo};
use serde_json::{Map, Value as Json, json};

use crate::core::one;
use crate::{Answer, Asked, Objects, give, held, take};

#[derive(serde::Deserialize)]
struct NewJob {
    kind: String,
    argv: Vec<String>,
    cwd: PathBuf,
    label: String,
    parser: String,
    timeout: i64,
    env: BTreeMap<String, String>,
    extra: Map<String, Json>,
    pty: bool,
}

/// A computer the test makes up.
#[derive(serde::Deserialize)]
struct Pretended {
    desktop: Asked,
    installed: Asked,
    argv: Asked,
    now: Asked,
    confirmed: Asked,
}

impl World for Pretended {
    fn desktop(&self) -> String {
        self.desktop.ask(json!([]))
    }
    fn installed(&self, program: &str) -> bool {
        self.installed.ask(json!([program]))
    }
    fn argv(&self, method: &Method) -> Vec<String> {
        self.argv.ask(json!([method.argv]))
    }
    fn now(&self) -> f64 {
        self.now.ask(json!([]))
    }
    fn confirmed(&self, method: &Method) -> bool {
        self.confirmed.ask(json!([method]))
    }
}

pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 8] = [
        "jobs",
        "Jobs",
        "audit",
        "session",
        "PerSession",
        "power",
        "KeepAwake",
        "sysinfo",
    ];
    let (module, _) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    Some(match module {
        "Jobs" => jobs_call(objects, name, args),
        "PerSession" | "session" => session_call(objects, name, args),
        "KeepAwake" | "power" => power_call(objects, name, args),
        _ => plain_call(name, args),
    })
}

fn plain_call(name: &str, args: Json) -> Answer {
    match name {
        "jobs.strip_ansi" => give(jobs::strip_ansi(&one(args)?)),
        "jobs.tail_chars" => {
            let (text, limit): (String, usize) = take(args)?;
            give(jobs::tail_chars(&text, limit))
        }
        "jobs.summarize" => {
            let (text, parser): (String, String) = take(args)?;
            give(jobs::summarize(&text, &parser))
        }
        "audit.record" => {
            let (event, fields): (String, Json) = take(args)?;
            give(audit::record(&event, fields))
        }
        "audit.write_line" => {
            let (path, line, limit): (PathBuf, String, i64) = take(args)?;
            audit::write_line(&path, &line, limit);
            give(())
        }
        "sysinfo.facts" => {
            let facts = sysinfo::facts();
            Ok(json!({
                "host": facts.host,
                "uptime": facts.uptime,
                "load": facts.load,
                "memory": facts.memory,
                "disks": facts.disks,
            }))
        }
        "sysinfo.gpu" => give(sysinfo::gpu()),
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn jobs_call(objects: &Objects, name: &str, args: Json) -> Answer {
    if name == "Jobs.new" {
        let jobs = Jobs::new(crate::core::path(args)?).map_err(|error| error.to_string())?;
        return Ok(objects.keep(jobs));
    }
    let (number, rest): (u64, Vec<Json>) = take(args)?;
    let jobs = objects.get::<Jobs>(number)?;
    let id = rest.first().and_then(Json::as_str).unwrap_or_default();
    match name {
        "Jobs.start" => {
            let job: NewJob = take(rest[0].clone())?;
            let start = Start {
                label: &job.label,
                parser: &job.parser,
                timeout: job.timeout,
                env: job.env,
                extra: job.extra,
                pty: job.pty,
                ..Start::new(&job.kind, &job.argv, &job.cwd)
            };
            give(jobs.start(start)?)
        }
        "Jobs.use_scopes" => {
            jobs.use_scopes
                .store(take(rest[0].clone())?, Ordering::Relaxed);
            give(())
        }
        "Jobs.read_meta" => give(jobs.read_meta(id)?),
        "Jobs.status" => give(jobs.status(id)?),
        "Jobs.read_log" => give(jobs.read_log(id)),
        "Jobs.cancel" => give(jobs.cancel(id)?),
        "Jobs.wait" => give(jobs.wait(id, take(rest[1].clone())?)?),
        "Jobs.list" => give(jobs.list(take(rest[0].clone())?, take(rest[1].clone())?)),
        _ => Err(format!("nothing answers to {name}")),
    }
}

/// A session that the test is in.
#[derive(serde::Deserialize)]
pub struct Given {
    key: String,
    transport: String,
    client: String,
    env: BTreeMap<String, String>,
}

/// What a call sees inside of a session, or outside of one.
pub fn within(given: Option<Given>) -> Option<Entered> {
    given.map(|given| {
        session::enter(Arc::new(Session {
            key: given.key,
            transport: given.transport,
            client: given.client,
            env: given.env,
            ..Session::default()
        }))
    })
}

fn session_call(objects: &Objects, name: &str, args: Json) -> Answer {
    match name {
        "session.allowed_variable" => give(session::allowed_variable(&one(args)?)),
        "session.ended" => {
            session::ended(&one(args)?);
            give(())
        }
        "session.seen" => {
            let (given, default): (Option<Given>, String) = take(args)?;
            let _entered = within(given);
            Ok(json!({
                "key": session::key(),
                "transport": session::transport(&default),
                "client_name": session::client_name(),
                "job_env": session::job_env(),
            }))
        }
        "PerSession.new" => {
            let (limit,): (usize,) = take(args)?;
            Ok(objects.keep(PerSession::<Json>::new(limit)))
        }
        _ => {
            let (number, key, value): (u64, String, Json) = take(args)?;
            let map = objects.get::<Arc<PerSession<Json>>>(number)?;
            match name {
                "PerSession.set" => {
                    map.with_key(&key, Json::default, |old| *old = value);
                    give(())
                }
                "PerSession.get" => give(map.get_key(&key)),
                "PerSession.len" => give(map.len()),
                _ => Err(format!("nothing answers to {name}")),
            }
        }
    }
}

fn power_call(objects: &Objects, name: &str, args: Json) -> Answer {
    match name {
        "power.facts" => Ok(json!({
            "retry_s": power::RETRY_S,
            "confirm_after_s": power::CONFIRM_AFTER_S,
        })),
        "power.method_for" => {
            let (desktop, which, skip): (String, Option<Asked>, Vec<String>) = take(args)?;
            let installed = |program: &str| match which {
                Some(asked) => asked.ask(json!([program])),
                None => pcbridge::executables::which(program, None).is_some(),
            };
            let skip: Vec<&str> = skip.iter().map(String::as_str).collect();
            give(power::method_for(&desktop, &installed, &skip))
        }
        "power.probe" => {
            let result = power::probe(&one(args)?);
            Ok(json!([
                result.is_ok(),
                result.unwrap_or_else(|error| error)
            ]))
        }
        "KeepAwake.new" => {
            let (world,): (Pretended,) = take(args)?;
            Ok(objects.keep(Mutex::new(KeepAwake::new(Box::new(world)))))
        }
        "KeepAwake.close" => {
            let (number,): (u64,) = take(args)?;
            give(objects.drop(number))
        }
        _ => {
            let (number, rest): (u64, Vec<Json>) = take(args)?;
            let keep = objects.get::<Mutex<KeepAwake>>(number)?;
            let mut keep = held(&keep);
            match name {
                "KeepAwake.update" => {
                    keep.update(take(rest[0].clone())?, take(rest[1].clone())?);
                    give(())
                }
                "KeepAwake.held" => give(keep.alive()),
                "KeepAwake.status" => give(keep.status()),
                _ => Err(format!("nothing answers to {name}")),
            }
        }
    }
}

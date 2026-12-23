//! The native helper's client, and what says who may act.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pcbridge::desktop::errors::Error;
use pcbridge::desktop::lease::{Lease, Store, Token};
use pcbridge::desktop::policy;
use pcbridge::desktop::session::{self, Vars};
use pcbridge::native::{self, Client, Entry, Registry, Settings};
use pcbridge_core::protocol::{read_frame, write_frame};
use serde_json::{Map, Value as Json, json};

use crate::core::{one, path};
use crate::{Answer, Asked, Objects, give, take};

/// A stream that is the test's own, to read or write a few bytes at a time.
struct Stream(Asked);

impl Read for Stream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let data: String = self.0.ask(json!([out.len()]));
        let data = STANDARD.decode(data).map_err(io::Error::other)?;
        out[..data.len()].copy_from_slice(&data);
        Ok(data.len())
    }
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(self.0.ask(json!([STANDARD.encode(data)])))
    }
    fn flush(&mut self) -> io::Result<()> {
        let () = self.0.ask(json!([null]));
        Ok(())
    }
}

/// A desktop error as text that the test can read back.
pub fn refused(error: Box<Error>) -> String {
    json!({ "desktop": error }).to_string()
}

pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 7] = [
        "Client", "Registry", "native", "Store", "lease", "policy", "desk",
    ];
    let (module, _) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    Some(match module {
        "Client" => client_call(objects, name, args),
        "Registry" => registry_call(name, args),
        "Store" | "lease" => lease_call(name, args),
        "desk" => session_call(name, args),
        _ => plain_call(name, args),
    })
}

fn client_call(objects: &Objects, name: &str, args: Json) -> Answer {
    if name == "Client.new" {
        type Args = (PathBuf, PathBuf, PathBuf, Vars, [f64; 3], usize);
        let (binary, state, runtime, environment, times, pending): Args = take(args)?;
        let [startup, timeout, shutdown] = times.map(Duration::from_secs_f64);
        return Ok(objects.keep(Client::new(Settings {
            environment: environment.into_iter().collect(),
            startup,
            timeout,
            shutdown,
            pending,
            ..Settings::new(binary, state, runtime)
        })));
    }
    let (number, rest): (u64, Vec<Json>) = take(args)?;
    let client = objects.get::<Client>(number)?;
    match name {
        "Client.request" => {
            type Args = (String, Json, String, f64);
            let (method, params, binary, timeout): Args = take(Json::Array(rest))?;
            let binary = STANDARD.decode(binary).map_err(|error| error.to_string())?;
            let timeout = Duration::from_secs_f64(timeout);
            let reply = client
                .request_with(&method, params, binary, timeout)
                .map_err(refused)?;
            Ok(json!([reply.result, STANDARD.encode(reply.binary)]))
        }
        "Client.start" => give(client.start().map_err(refused)?),
        "Client.handshake" => give(client.handshake()),
        "Client.pid" => give(client.pid()),
        "Client.is_running" => give(client.is_running()),
        "Client.said" => give(client.said()),
        "Client.close" => {
            client.close();
            give(())
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn registry_call(name: &str, args: Json) -> Answer {
    let (runtime, rest): (PathBuf, Vec<Json>) = take(args)?;
    let registry = Registry::new(&runtime);
    let entry = || take::<Entry>(rest[0].clone());
    match name {
        "Registry.folder" => give(&registry.folder),
        "Registry.register" => {
            let (pid, instance): (i32, String) = take(Json::Array(rest))?;
            give(
                registry
                    .register(pid, &instance)
                    .map_err(|error| error.to_string())?,
            )
        }
        "Registry.entries" => give(registry.entries()),
        "Registry.unregister" => {
            registry.unregister(&entry()?);
            give(())
        }
        "Registry.is_running" => give(entry()?.is_running()),
        "Registry.end" => give(entry()?.end(take(rest[1].clone())?)),
        "Registry.prune" => give(registry.prune()),
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn lease_call(name: &str, args: Json) -> Answer {
    if name == "lease.view" {
        // How a file with this in it is understood at this moment.
        let (raw, now): (Map<String, Json>, f64) = take(args)?;
        let lease = Lease::from(raw);
        return Ok(json!({
            "lease": lease,
            "active": lease.is_active(now),
            "native": lease.is_native_eligible(now),
            "token": lease.token(now),
        }));
    }
    let (folder, rest): (PathBuf, Vec<Json>) = take(args)?;
    let store = Store::new(&folder);
    let failed = |error: std::io::Error| error.to_string();
    match name {
        "Store.read" => give(store.read().raw),
        "Store.replace" => give(store.replace(&take(rest[0].clone())?).map_err(failed)?),
        "Store.grant" => {
            let (until, reason, by): (f64, String, String) = take(Json::Array(rest))?;
            give(store.grant(until, &reason, &by).map_err(failed)?.raw)
        }
        "Store.revoke" => {
            let (lease, left) = store.revoke().map_err(failed)?;
            Ok(json!([lease.raw, left]))
        }
        "Store.revoke_if" => {
            let token: Token = take(rest[0].clone())?;
            give(store.revoke_if(&token).map_err(failed)?)
        }
        "Store.touch" => {
            let (token, idle): (Token, i64) = take(Json::Array(rest))?;
            give(store.touch(&token, idle).map_err(failed)?)
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn session_call(name: &str, args: Json) -> Answer {
    let (vars,): (Option<Vars>,) = take(args)?;
    let own = vars.is_none();
    let mut vars = vars.unwrap_or_else(session::environment);
    match name {
        "desk.repair" => {
            let fixed = session::repair(&mut vars);
            Ok(json!([fixed, vars]))
        }
        "desk.describe" => give(session::describe(&vars)),
        "desk.support_note" => give(session::support_note(&vars)),
        "desk.kind" if own => give(session::kind()),
        "desk.kind" => give(session::kind_from(&vars)),
        "desk.summary" => {
            let kind = session::kind_from(&vars);
            give(if own {
                session::summary()
            } else {
                session::summary_of(&vars, kind)
            })
        }
        "desk.is_x11_session" => give(session::is_x11_session(&vars)),
        "desk.hyprland_instance" => give(session::hyprland_instance(&vars)),
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn plain_call(name: &str, args: Json) -> Answer {
    match name {
        "native.discover" => {
            let (spec,) = take(args)?;
            give(native::discover(&spec).map_err(refused)?)
        }
        "native.glibc_needed" => give(native::glibc_needed(&path(args)?)),
        "native.glibc_have" => give(native::glibc_have()),
        "native.glibc_shortfall" => {
            let (path, have): (PathBuf, Option<(u32, u32)>) = take(args)?;
            give(native::glibc_shortfall(
                &path,
                have.or_else(native::glibc_have),
            ))
        }
        "native.read_frame" => {
            let (stream,): (Asked,) = take(args)?;
            let frame = read_frame(&mut Stream(stream)).map_err(|error| error.to_string())?;
            give(frame.map(|frame| (frame.header, STANDARD.encode(frame.binary))))
        }
        "native.write_frame" => {
            let (stream, header, binary): (Asked, Json, String) = take(args)?;
            let binary = STANDARD.decode(binary).map_err(|error| error.to_string())?;
            let written = write_frame(&mut Stream(stream), &header, &binary);
            give(written.map_err(|error| error.to_string())?)
        }
        "native.packaged_path" => give(native::packaged_path()),
        "native.helper_environment" => {
            give(native::helper_environment().into_iter().collect::<Vars>())
        }
        "policy.check_text_target" => {
            let (role, target): (String, String) = take(args)?;
            give(policy::check_text_target(&role, &target).map_err(refused)?)
        }
        "policy.check_key_combo" => {
            let (keys, confirm): (String, bool) = take(args)?;
            give(policy::check_key_combo(&keys, confirm).map_err(refused)?)
        }
        "policy.is_close_combo" => give(policy::is_close_combo(&one(args)?)),
        "policy.click_target" => {
            let (action, args): (String, Json) = take(args)?;
            give(policy::click_target(&action, &args))
        }
        "policy.clicks" => give(policy::CLICKS),
        _ => Err(format!("nothing answers to {name}")),
    }
}

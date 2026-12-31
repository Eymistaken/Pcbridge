//! Config, settings, hashes, models, paths and processes.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pcbridge::config::{self, AgentSpec, Config, DesktopSpec};
use pcbridge::models::{self, Resolution};
use pcbridge::settings::{self, Editor, Setting};
use pcbridge::{executables, hashing, loginpw, oscompat, passphrase, paths, shell};
use serde_json::{Value as Json, json};
use toml::Value;

use crate::{Answer, Objects, give, held, take};

/// A config with its secrets, which it does not give out by itself.
#[derive(serde::Deserialize)]
struct Given {
    #[serde(flatten)]
    config: Config,
    password: String,
    static_token: String,
}

pub fn config(value: Json) -> Result<Config, String> {
    let given: Given = take(value)?;
    let (password, static_token) = (given.password, given.static_token);
    Ok(Config {
        password,
        static_token,
        ..given.config
    })
}

fn shown(config: &Config) -> Answer {
    let mut value = give(config)?;
    value["password"] = config.password.as_str().into();
    value["static_token"] = config.static_token.as_str().into();
    Ok(value)
}

fn io<T>(result: std::io::Result<T>) -> Result<T, String> {
    result.map_err(|error| oscompat::reason(&error))
}

#[expect(
    clippy::too_many_lines,
    reason = "one line for each function the tests call"
)]
pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 11] = [
        "hashing",
        "passphrase",
        "loginpw",
        "shell",
        "executables",
        "paths",
        "oscompat",
        "models",
        "config",
        "settings",
        "Editor",
    ];
    let (module, _) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    let answer = || -> Answer {
        match name {
            "hashing.hash_password" => give(hashing::hash_password(&one(args)?)),
            "hashing.is_password_hash" => give(hashing::is_password_hash(&one(args)?)),
            "hashing.verify_password" => {
                let (given, stored) = two(args)?;
                give(hashing::verify_password(&given, &stored))
            }
            "hashing.token_digest" => give(hashing::token_digest(&one(args)?)),
            "hashing.is_token_digest" => give(hashing::is_token_digest(&one(args)?)),
            "hashing.hash_token" => give(hashing::hash_token(&one(args)?)),
            "hashing.is_token_hash" => give(hashing::is_token_hash(&one(args)?)),
            "hashing.verify_token" => {
                let (given, stored) = two(args)?;
                give(hashing::verify_token(&given, &stored))
            }
            "hashing.is_hashed" => {
                let (key, value) = two(args)?;
                give(hashing::is_hashed(&key, &value))
            }
            "hashing.hash_secret" => {
                let (key, value) = two(args)?;
                give(hashing::hash_secret(&key, &value))
            }
            "hashing.plaintext_keys" => give(hashing::plaintext_keys(&one(args)?)),
            "hashing.harden_text" => {
                let (text, reuse): (String, Option<String>) = take(args)?;
                give(hashing::harden_text(&text, reuse.as_deref()))
            }
            "hashing.harden_file" => give(io(hashing::harden_file(&path(args)?))?),

            "passphrase.words" => give(passphrase::words()),
            "passphrase.generate" => {
                let (count,) = take(args)?;
                give(io(passphrase::generate(count))?)
            }
            "loginpw.user" => give(loginpw::user()),
            "loginpw.verify" => give(loginpw::verify(&one(args)?)?),
            "shell.argv" => {
                let (command, program) = two(args)?;
                give(shell::argv(&command, &program))
            }

            "executables.nvm_folders" => give(executables::nvm_folders()),
            "executables.well_known" => give(executables::WELL_KNOWN),
            "executables.find" => {
                let (name, path): (String, Option<String>) = take(args)?;
                give(executables::find(&name, path.as_deref().map(str::as_ref)))
            }
            "executables.not_found" => {
                let (agent, name, config): (String, String, PathBuf) = take(args)?;
                give(executables::not_found(&agent, &name, &config))
            }

            "paths.config_home" => give(paths::config_home()),
            "paths.config_file" => give(paths::config_file()),
            "paths.state_home" => give(paths::state_home()),
            "paths.cache_home" => give(paths::cache_home()),
            "paths.data_home" => give(paths::data_home()),
            "paths.runtime_base" => give(paths::runtime_base()),
            "paths.runtime_dir" => {
                let (create,) = take(args)?;
                give(paths::runtime_dir(create).map_err(|error| error.to_string())?)
            }
            "paths.socket_path" => give(paths::socket_path().map_err(|error| error.to_string())?),

            "oscompat.restrict" => give(io(oscompat::restrict(&path(args)?))?),
            "oscompat.is_mine" => give(oscompat::is_mine(&path(args)?)),
            "oscompat.private_problem" => give(oscompat::private_problem(&path(args)?)),
            "oscompat.write_private" => {
                let (path, text): (PathBuf, String) = take(args)?;
                give(io(oscompat::write_private(&path, &text))?)
            }
            "oscompat.sync_directory" => give(io(oscompat::sync_directory(&path(args)?))?),
            "oscompat.pid_alive" => give(oscompat::pid_alive(pid(args)?)),
            "oscompat.process_start_ticks" => give(io(oscompat::process_start_ticks(pid(args)?))?),
            "oscompat.process_started_at" => give(oscompat::process_started_at(pid(args)?)),
            "oscompat.process_is_mine" => give(oscompat::process_is_mine(pid(args)?)),
            "oscompat.end_group" => {
                let (pid, force, own_group) = take(args)?;
                give(io(oscompat::end_group(pid, force, own_group))?)
            }
            "oscompat.lock" => {
                let (path, exclusive): (PathBuf, bool) = take(args)?;
                let file = io(File::options().read(true).write(true).open(path))?;
                io(oscompat::lock(&file, exclusive, false))?;
                Ok(objects.keep(file))
            }
            "oscompat.unlock" => {
                let (number,): (u64,) = take(args)?;
                give(objects.drop(number))
            }

            "models.normalize" => give(models::normalize(&one(args)?)),
            "models.resolve" => {
                let (cfg, agent, model, effort): (Json, String, String, String) = take(args)?;
                give(models::resolve(&config(cfg)?, &agent, &model, &effort))
            }
            "models.headline" => {
                let (chosen,): (Resolution,) = take(args)?;
                give(chosen.headline())
            }
            "models.build_args" => {
                let (spec, chosen): (AgentSpec, Resolution) = take(args)?;
                give(models::build_args(&spec, &chosen))
            }
            "models.describe_agent" => {
                let (spec,): (AgentSpec,) = take(args)?;
                give(models::describe_agent(&spec))
            }
            "models.model_hint" => give(models::model_hint(&first_config(args)?)),
            "models.effort_hint" => give(models::effort_hint(&first_config(args)?)),

            "shell.quote" => give(shell::quote(&one(args)?)),

            _ if module == "config" => config_call(name, args),
            _ => settings_call(objects, name, args),
        }
    };
    Some(answer())
}

fn config_call(name: &str, args: Json) -> Answer {
    match name {
        // Everything about the format that the tests read.
        "config.facts" => Ok(json!({
            "version": config::VERSION,
            "exit_code": config::EXIT_CODE,
            "top_keys": config::TOP_KEYS,
            "section_keys": config::SECTION_KEYS,
            "bounds": config::BOUNDS,
            "agent": AgentSpec::settings(),
            "desktop": DesktopSpec::settings(),
        })),
        "config.locate" => {
            let (explicit,): (Option<String>,) = take(args)?;
            give(config::locate(explicit.as_deref())?)
        }
        "config.load" => {
            let (explicit, check_state): (Option<String>, bool) = take(args)?;
            shown(&config::load(explicit.as_deref(), check_state)?)
        }
        "config.load_hardened" => {
            let (explicit,): (Option<String>,) = take(args)?;
            let (config, keys) = config::load_hardened(explicit.as_deref())?;
            Ok(json!([shown(&config)?, keys]))
        }
        "config.unknown_keys" => {
            let (raw,): (toml::Table,) = take(args)?;
            give(config::unknown_keys(&raw))
        }
        "config.migrate_text" => {
            let done = config::migrate_text(&one(args)?)?;
            give((done.text, done.from))
        }
        "config.migrate" => {
            let (source, dest): (PathBuf, PathBuf) = take(args)?;
            give(config::migrate(&source, &dest)?)
        }
        "config.backup" => give(io(config::backup(&path(args)?))?),
        "config.keep_awake_now" => give(config::keep_awake_now(&path(args)?)),
        "config.password_now" => give(config::password_now(&path(args)?)),
        "config.places" => {
            let config = first_config(args)?;
            Ok(json!({
                "mcp_url": config.mcp_url(),
                "jobs_dir": config.jobs_dir(),
                "db_path": config.db_path(),
                "audit_log": config.audit_log(),
                "pointer_pos_file": config.pointer_file(),
                "agent_shot_path": config.agent_shot_path(),
                "shot_search_dirs": config.shot_folders(),
            }))
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn settings_call(objects: &Objects, name: &str, args: Json) -> Answer {
    match name {
        "settings.registry" => {
            let (agents,): (Vec<String>,) = take(args)?;
            give(settings::registry(&agents))
        }
        "settings.example" => give(settings::EXAMPLE),
        "settings.example_help" => give(&*settings::EXAMPLE_HELP),
        "settings.unit" => give(settings::unit(&one(args)?)),
        "settings.describe_bounds" => {
            let bounds = settings::bounds(&one(args)?);
            give(bounds.map_or_else(String::new, config::Bounds::describe))
        }
        "settings.in_bounds" => {
            let (key, value): (String, i64) = take(args)?;
            give(settings::bounds(&key).is_none_or(|bounds| bounds.contains(value)))
        }
        "settings.section_title" => {
            let (setting,): (Setting,) = take(args)?;
            give(setting.section_title())
        }
        "settings.parse_value" => {
            let (setting, typed): (Setting, String) = take(args)?;
            give(settings::parse_value(&setting, &typed)?)
        }
        "settings.format_value" => {
            let (setting, value): (Setting, Value) = take(args)?;
            give(settings::format_value(&setting, &value))
        }
        "settings.advice" => {
            let (restart,): (settings::Restart,) = take(args)?;
            give(restart.advice())
        }
        "Editor.open" => {
            let (path,): (Option<PathBuf>,) = take(args)?;
            let editor = Editor::open(path.as_deref())?;
            let shown = json!({
                "path": editor.path, "agents": editor.agents, "settings": editor.settings,
            });
            Ok(json!([objects.keep(Mutex::new(editor)), shown]))
        }
        _ => {
            let (number, rest): (u64, Vec<Json>) = take(args)?;
            let editor = objects.get::<Mutex<Editor>>(number)?;
            let mut editor = held(&editor);
            let key = rest.first().and_then(Json::as_str).unwrap_or_default();
            match name {
                "Editor.changed" => give(&editor.changed),
                "Editor.setting" => give(editor.setting(key)?),
                "Editor.is_set" => give(editor.is_set(key)?),
                "Editor.value" => give(editor.value(key)?),
                "Editor.default" => give(editor.default(key)?),
                "Editor.override_of" => give(editor.override_of(key)),
                "Editor.set" => give(editor.set(key, take(rest[1].clone())?)?),
                "Editor.reset" => give(editor.reset(key)?),
                "Editor.render" => give(editor.render()),
                "Editor.check" => shown(&editor.check(key)?),
                "Editor.restart_needed" => give(editor.restart_needed()),
                "Editor.save" => give(editor.save()?),
                _ => Err(format!("nothing answers to {name}")),
            }
        }
    }
}

/// The only argument, whatever it is.
pub fn value<T: serde::de::DeserializeOwned>(args: Json) -> Result<T, String> {
    take::<(T,)>(args).map(|(value,)| value)
}

pub fn one(args: Json) -> Result<String, String> {
    take::<(String,)>(args).map(|(text,)| text)
}

fn two(args: Json) -> Result<(String, String), String> {
    take(args)
}

pub fn path(args: Json) -> Result<PathBuf, String> {
    one(args).map(|text| Path::new(&text).into())
}

fn pid(args: Json) -> Result<i32, String> {
    take::<(i32,)>(args).map(|(pid,)| pid)
}

fn first_config(args: Json) -> Result<Config, String> {
    let (value,): (Json,) = take(args)?;
    config(value)
}

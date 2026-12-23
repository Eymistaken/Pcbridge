//! The safety gate, the monitors, the frame and what else shows a grant.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pcbridge::desktop::errors::Error;
use pcbridge::desktop::frame::{self, Owner};
use pcbridge::desktop::lease::Token;
use pcbridge::desktop::monitors::{self, Monitor};
use pcbridge::desktop::safety::{self, Gate, Lock, Session, State};
use pcbridge::desktop::session::Kind;
use pcbridge::desktop::watch::Watch;
use pcbridge::desktop::{a11y, hyprland, notice};
use pcbridge_core::LeaseToken;
use pcbridge_core::display::{self, DisplayState};
use pcbridge_core::evidence::{self, FrameRecord, FrameSession, IdleRecord, SessionDisplay};
use serde_json::{Value as Json, json};

use crate::core::{config, one, path};
use crate::daemon::{Given, within};
use crate::native::refused;
use crate::{Answer, Asked, Objects, give, held, take};

/// The session as a test makes it up.
#[derive(Clone, Copy, serde::Deserialize)]
struct Pretended {
    lock: Asked,
    idle: Asked,
}

impl State for Pretended {
    fn screen_lock(&self) -> Lock {
        self.lock.ask(json!([]))
    }
    fn idle_ms(&self) -> Option<u64> {
        self.idle.ask(json!([]))
    }
}

/// A gate and the config it was made with: the tests change theirs.
pub struct Kept {
    cfg: Json,
    state: Option<Pretended>,
    pub gate: Arc<Gate>,
}

fn new_gate(cfg: &Json, state: Option<Pretended>) -> Result<Arc<Gate>, String> {
    let state: Box<dyn State> = match state {
        Some(state) => Box::new(state),
        None => Box::new(Session),
    };
    Ok(Arc::new(Gate::new(Arc::new(config(cfg.clone())?), state)))
}

/// The gate with this number, for the config as it is now.
pub fn gate(objects: &Objects, number: u64, cfg: Json) -> Result<Arc<Gate>, String> {
    let kept = objects.get::<Mutex<Kept>>(number)?;
    let mut kept = held(&kept);
    if kept.cfg != cfg {
        kept.gate = new_gate(&cfg, kept.state)?;
        kept.cfg = cfg;
    }
    Ok(Arc::clone(&kept.gate))
}

pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 11] = [
        "Gate", "safety", "monitors", "frame", "Owner", "idle", "a11y", "notice", "hyprland",
        "backends", "Watch",
    ];
    let (module, _) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    Some(match module {
        "Gate" => gate_call(objects, name, args),
        "monitors" => monitors_call(name, args),
        "frame" | "Owner" | "idle" => frame_call(objects, name, args),
        _ => plain_call(objects, name, args),
    })
}

fn gate_call(objects: &Objects, name: &str, args: Json) -> Answer {
    if name == "Gate.new" {
        let (cfg, state): (Json, Option<Pretended>) = take(args)?;
        let gate = new_gate(&cfg, state)?;
        return Ok(objects.keep(Mutex::new(Kept { cfg, state, gate })));
    }
    let (number, cfg, session, rest): (u64, Json, Option<Given>, Vec<Json>) = take(args)?;
    let gate = gate(objects, number, cfg)?;
    let _entered = within(session);
    let token = || take::<Token>(rest[0].clone());
    let some_token = || take::<Option<Token>>(rest[0].clone());
    match name {
        "Gate.check" => {
            let (write, force) = take(Json::Array(rest))?;
            give(gate.check(write, force).map_err(refused)?)
        }
        "Gate.verify" => give(gate.verify(some_token()?.as_ref()).map_err(refused)?),
        "Gate.check_resources" => give(gate.check_resources(&token()?).map_err(refused)?),
        "Gate.unlock" => {
            let (minutes, reason, by): (Option<i64>, String, String) = take(Json::Array(rest))?;
            give(gate.unlock(minutes, &reason, &by).map_err(refused)?)
        }
        "Gate.lock" => give(gate.lock()),
        "Gate.touch" => {
            let token = some_token()?.or_else(|| gate.current_token());
            give(token.is_some_and(|token| gate.touch(&token)))
        }
        "Gate.grant_info" => give(gate.grant_info(&token()?).map_err(refused)?),
        "Gate.close" => {
            gate.close();
            give(())
        }
        "Gate.audit" => {
            let (event, fields): (String, Json) = take(Json::Array(rest))?;
            gate.audit(&event, fields);
            give(())
        }
        "Gate.facts" => Ok(json!({
            "current_token": gate.current_token(),
            "revoke_epoch": gate.revoke_epoch(),
            "remaining_seconds": gate.remaining_seconds(),
            "hard_remaining_seconds": gate.hard_remaining_seconds(),
            "is_unlocked": gate.is_unlocked(),
            "requires_frame": gate.needs_frame(),
        })),
        "Gate.watch" => {
            let (cleanup,): (Asked,) = take(Json::Array(rest))?;
            let cleanup = move || drop(cleanup.try_ask(json!([])));
            Ok(objects.keep(Watch::new(gate, Arc::new(cleanup))))
        }
        "Gate.has_frame" => {
            let (token, everywhere): (Option<Token>, bool) = take(Json::Array(rest))?;
            give(gate.has_frame(token.as_ref(), everywhere))
        }
        "Gate.status_line" => give(gate.status_line()),
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn monitors_call(name: &str, args: Json) -> Answer {
    match name {
        "monitors.list" => {
            let (cached,): (bool,) = take(args)?;
            give(if cached {
                monitors::list()
            } else {
                monitors::list_now()
            }?)
        }
        "monitors.forget" => {
            monitors::forget();
            give(())
        }
        "monitors.resolve_state" => {
            let (state,): (DisplayState,) = take(args)?;
            give(display::resolve(&state).map_err(|error| error.to_string())?)
        }
        "monitors.from_mutter" => {
            let (data,): (Json,) = take(args)?;
            let state = monitors::mutter_state(&data)?;
            give(display::resolve(&state).map_err(|error| error.to_string())?)
        }
        "monitors.from_kscreen" => {
            let (data,): (Json,) = take(args)?;
            let state = display::kscreen_state(&data)?;
            give(display::resolve(&state).map_err(|error| error.to_string())?)
        }
        "monitors.from_hyprland" => {
            let (data,): (Json,) = take(args)?;
            let state = display::hyprland_state(&data)?;
            give(display::resolve(&state).map_err(|error| error.to_string())?)
        }
        "monitors.from_native" => {
            let (reply,): (Option<Json>,) = take(args)?;
            give(monitors::from_native(reply.as_ref())?)
        }
        "monitors.parse_xrandr" => give(monitors::parse_xrandr(&one(args)?)?),
        "monitors.describe" => give(monitors::describe()),
        _ => {
            let (table, rest): (Vec<Monitor>, Vec<Json>) = take(args)?;
            match name {
                "monitors.topology_id" => give(monitors::topology_id(&table)),
                "monitors.canvas_size" => give(monitors::canvas_size(&table)),
                "monitors.platform_origin" => give(monitors::platform_origin(&table)),
                "monitors.find" => {
                    let (spec,): (String,) = take(Json::Array(rest))?;
                    give(monitors::find(&spec, &table)?)
                }
                "monitors.at" => {
                    let (x, y) = take(Json::Array(rest))?;
                    give(monitors::at(x, y, &table))
                }
                "monitors.describe_one" => give(monitors::describe_one(&table[0])),
                "monitors.pixels" => Ok(json!([
                    table[0].pixel_ratio(),
                    table[0].source_pixel_size()
                ])),
                _ => Err(format!("nothing answers to {name}")),
            }
        }
    }
}

fn frame_call(objects: &Objects, name: &str, args: Json) -> Answer {
    match name {
        "frame.matches" => {
            type Args = (FrameRecord, Token, String, String, String, u64);
            let (record, token, display, signature, x11, now): Args = take(args)?;
            let session = if x11.is_empty() {
                FrameSession::Wayland { display, signature }
            } else {
                FrameSession::X11 { display: x11 }
            };
            let token = LeaseToken::new(&token.grant_id, token.revoke_epoch);
            give(record.matches_session(&token, &session, now))
        }
        "frame.covers_outputs" => {
            let (record, table): (FrameRecord, Vec<Monitor>) = take(args)?;
            give(record.covers_outputs(&table))
        }
        "frame.read" => {
            let (state, token, binary, now): (PathBuf, Token, PathBuf, Option<u64>) = take(args)?;
            let Some(now) = now else {
                return give(frame::read(&state, &token, &binary));
            };
            let token = LeaseToken::new(&token.grant_id, token.revoke_epoch);
            let state = pcbridge::paths::resolve(&state);
            give(evidence::read_frame(
                &state,
                &token,
                &frame::session(),
                &binary,
                now,
            ))
        }
        "frame.is_visible" => {
            type Args = (PathBuf, Token, PathBuf, bool);
            let (state, token, binary, everywhere): Args = take(args)?;
            give(frame::is_visible(&state, &token, &binary, everywhere))
        }
        "frame.show_grants" => {
            // Until the test says that it has seen enough.
            let (state, binary, seconds): (PathBuf, PathBuf, f64) = take(args)?;
            let stop = Arc::<AtomicBool>::default();
            let ends = Arc::clone(&stop);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(seconds));
                ends.store(true, Ordering::Release);
            });
            frame::show_grants(&state, &binary, &stop);
            give(())
        }
        "idle.read" => {
            let (path, now): (Option<PathBuf>, Option<u64>) = take(args)?;
            give(frame::read_idle_ms(path.as_deref(), now))
        }
        "frame.writer_start_ticks" => give(evidence::writer_start_ticks(take::<(u32,)>(args)?.0)),
        "idle.file" => give(frame::idle_file()),
        "idle.matches" => {
            type Args = (IdleRecord, u64, String, String, String, u64);
            let (record, now, display, x11, signature, start): Args = take(args)?;
            let display = if x11.is_empty() {
                SessionDisplay::Wayland(&display)
            } else {
                SessionDisplay::X11(&x11)
            };
            give(record.matches_session(now, display, &signature, start))
        }
        "Owner.new" => {
            let (state, binary, on_exit): (PathBuf, PathBuf, Option<Asked>) = take(args)?;
            let on_exit = move |token: &Token| {
                if let Some(asked) = on_exit {
                    let _ = asked.try_ask(json!([token]));
                }
            };
            Ok(objects.keep(Owner::new(&state, binary, Arc::new(on_exit))))
        }
        _ => {
            let (number, rest): (u64, Vec<Json>) = take(args)?;
            let owner = objects.get::<Owner>(number)?;
            match name {
                "Owner.open" => {
                    let (token, seconds): (Token, f64) = take(Json::Array(rest))?;
                    let time = Duration::from_secs_f64(seconds);
                    give(owner.open(&token, time).map_err(refused)?)
                }
                "Owner.close" => {
                    owner.close();
                    give(())
                }
                _ => Err(format!("nothing answers to {name}")),
            }
        }
    }
}

fn plain_call(objects: &Objects, name: &str, args: Json) -> Answer {
    match name {
        "safety.is_screen_locked" => give(safety::is_screen_locked()),
        "safety.idle_ms" => give(safety::idle_ms()),
        "backends.of" => {
            let (kind,): (Kind,) = take(args)?;
            give(kind.backends())
        }
        "Watch.track" => {
            let (number, token): (u64, Option<Token>) = take(args)?;
            objects.get::<Watch>(number)?.track(token);
            give(())
        }
        "Watch.stop" => {
            let (number,): (u64,) = take(args)?;
            give(objects.drop(number))
        }
        "backends.current" => give(safety::desktop()),
        "a11y.is_enabled" => give(a11y::is_enabled()),
        "a11y.enable_for_grant" => give(a11y::enable_for_grant(&path(args)?)),
        "a11y.restore" => give(a11y::restore(&path(args)?)),
        "notice.show" => {
            let (title, body): (String, String) = take(args)?;
            notice::show(&title, &body);
            give(())
        }
        "notice.stays" => give(notice::stays()),
        "notice.is_shown" => give(notice::is_shown()),
        "notice.close" => give(notice::close()),
        "hyprland.query" => give(hyprland::query(&one(args)?)?),
        "hyprland.list" => give(hyprland::list(&one(args)?)?),
        "hyprland.bindings" => give(hyprland::bindings()),
        "hyprland.is_locked" => give(hyprland::is_locked()),
        "hyprland.focus_context" => give(hyprland::focus_context()?),
        "hyprland.focus_exact" => {
            let (address, stable, checkpoint): (String, String, Asked) = take(args)?;
            let checkpoint = || match checkpoint.try_ask(json!([])) {
                Ok(_) => Ok(()),
                Err(pcbridge::seam::Raised::Desktop(error)) => Err(error),
                Err(pcbridge::seam::Raised::Other(text)) => Err(Error::safety(
                    pcbridge::desktop::errors::Code::Revoked,
                    text,
                )),
            };
            match hyprland::focus_exact(&address, &stable, &checkpoint) {
                Ok(()) => give(()),
                Err(hyprland::FocusError::Refused(error)) => Err(refused(error)),
                Err(hyprland::FocusError::Failed(text)) => Err(text),
            }
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

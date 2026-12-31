//! The parts of the desktop runtime. A test's own object takes the place of any
//! of them (`Fake`); it is asked by the name of the method.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pcbridge::desktop::apps::{self, App, Entry, Front};
use pcbridge::desktop::capability::Capabilities;
use pcbridge::desktop::capture::{Region, Screen, Shot, Taken};
use pcbridge::desktop::errors::{Category, Code, Error, Result as Done};
use pcbridge::desktop::execution::{Guard, Lock as Execution};
use pcbridge::desktop::helper::{self, Bound, Create};
use pcbridge::desktop::input::NativeInput;
use pcbridge::desktop::lease::Token;
use pcbridge::desktop::monitors::Monitor;
use pcbridge::desktop::provider::{
    Capture, Grants, Helper, Input, Place, Recording, Tree, Wanted, Windows,
};
use pcbridge::desktop::runtime::{Parts, Runtime};
use pcbridge::desktop::safety::{Lock, State};
use pcbridge::desktop::share::{NativeCapture, Share, SharedScreen};
use pcbridge::desktop::tree::{self, Dump, NativeTree, Window};
use pcbridge::desktop::typing::{self, Clipboard, Saved};
use pcbridge::desktop::{focused, kwin, panelicon, tray, windows};
use pcbridge::native::Reply;
use pcbridge::seam::Raised;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};

use crate::core::{config, one, value};
use crate::daemon::{Given, within};
use crate::native::refused;
use crate::{Answer, Asked, Objects, give, take};

/// An object of the test.
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(transparent)]
pub struct Fake(Asked);

pub fn raised(raised: Raised) -> Box<Error> {
    match raised {
        Raised::Desktop(error) => error,
        Raised::Other(text) => Error::new(Code::ExecutionUnknown, Category::Execution, text),
    }
}

impl Fake {
    pub fn try_ask<T: DeserializeOwned>(self, method: &str, args: Json) -> Done<T> {
        let mut all = vec![json!(method)];
        all.extend(args.as_array().cloned().unwrap_or_default());
        let answer = self.0.try_ask(all).map_err(raised)?;
        Ok(serde_json::from_value(answer.clone())
            .unwrap_or_else(|error| panic!("{method} answered {answer}: {error}")))
    }

    fn ask<T: DeserializeOwned>(self, method: &str, args: Json) -> T {
        self.try_ask(method, args)
            .unwrap_or_else(|error| panic!("{method} raised {error}"))
    }
}

type Usable = Result<(), String>;

fn usable(why: Option<String>) -> Usable {
    why.map_or(Ok(()), Err)
}

impl State for Fake {
    fn screen_lock(&self) -> Lock {
        self.ask("screen_lock", json!([]))
    }
    fn idle_ms(&self) -> Option<u64> {
        self.ask("idle_ms", json!([]))
    }
}

impl Grants for Fake {
    fn is_enabled(&self) -> bool {
        self.ask("is_enabled", json!([]))
    }
    fn needs_frame(&self) -> bool {
        self.ask("needs_frame", json!([]))
    }
    fn check(&self, write: bool, force: bool) -> Done<Token> {
        self.try_ask("check", json!([write, force]))
    }
    fn verify(&self, token: Option<&Token>) -> Done<()> {
        self.try_ask("verify", json!([token]))
    }
    fn check_resources(&self, token: &Token) -> Done<()> {
        self.try_ask("check_resources", json!([token]))
    }
    fn admitted(&self) -> Option<Token> {
        self.ask("admitted", json!([]))
    }
    fn current_token(&self) -> Option<Token> {
        self.ask("current_token", json!([]))
    }
    fn touch(&self, token: Option<&Token>) -> bool {
        self.ask("touch", json!([token]))
    }
    fn unlock(&self, minutes: Option<i64>, reason: &str, by: &str) -> Done<(String, Token)> {
        self.try_ask("unlock", json!([minutes, reason, by]))
    }
    fn grant_info(&self, token: &Token) -> Done<Json> {
        self.try_ask("grant_info", json!([token]))
    }
    fn lock(&self) -> String {
        self.ask("lock", json!([]))
    }
    fn revoke_epoch(&self) -> u64 {
        self.ask("revoke_epoch", json!([]))
    }
    fn remaining_seconds(&self) -> u64 {
        self.ask("remaining_seconds", json!([]))
    }
    fn hard_remaining_seconds(&self) -> u64 {
        self.ask("hard_remaining_seconds", json!([]))
    }
    fn is_unlocked(&self) -> bool {
        self.ask("is_unlocked", json!([]))
    }
    fn status_line(&self) -> String {
        self.ask("status_line", json!([]))
    }
    fn audit(&self, event: &str, fields: Json) {
        self.ask("audit", json!([event, fields]))
    }
    fn close(&self) -> Done<()> {
        self.try_ask("close", json!([]))
    }
    fn state_dir(&self) -> Option<PathBuf> {
        self.ask("state_dir", json!([]))
    }
}

fn reply((result, binary): (Json, String)) -> Reply {
    Reply {
        result,
        binary: STANDARD.decode(binary).expect("it is base64"),
    }
}

impl Helper for Fake {
    fn request(
        &self,
        method: &str,
        params: Json,
        binary: Vec<u8>,
        timeout: Duration,
    ) -> Done<Reply> {
        let args = json!([
            method,
            params,
            STANDARD.encode(binary),
            timeout.as_secs_f64()
        ]);
        self.try_ask("request", args).map(reply)
    }
    fn start(&self) -> Done<()> {
        self.try_ask("start", json!([]))
    }
    fn has(&self, feature: &str) -> Option<bool> {
        self.ask("has", json!([feature]))
    }
    fn is_running(&self) -> bool {
        self.ask("is_running", json!([]))
    }
    fn close(&self) {
        self.ask("close", json!([]))
    }
}

impl Screen for Fake {
    fn is_open(&self) -> bool {
        self.ask("is_open", json!([]))
    }
    fn set_pointer(&self, shown: bool) {
        self.ask("set_pointer", json!([shown]))
    }
    fn frame(&self, connector: &str) -> Done<Taken> {
        let (png, at): (String, Option<f64>) = self.try_ask("frame", json!([connector]))?;
        Ok(Taken {
            png: STANDARD.decode(png).expect("it is base64"),
            at,
        })
    }
    fn guard(&self, what: &str) -> Done<Option<Box<dyn Fn() -> Done<()>>>> {
        let guard: Option<Asked> = self.try_ask("guard", json!([what]))?;
        Ok(guard.map(|guard| -> Box<dyn Fn() -> Done<()>> {
            Box::new(move || guard.try_ask(json!([])).map(drop).map_err(raised))
        }))
    }
}

impl SharedScreen for Fake {
    fn open(&self, pointer: bool) -> Done<Json> {
        self.try_ask("open", json!([pointer]))
    }
    fn close(&self) -> Done<()> {
        self.try_ask("close", json!([]))
    }
    fn keep_history(&self, wait: bool) {
        self.ask("keep_history", json!([wait]))
    }
    fn recording(&self, what: Recording) -> Done<(Json, Vec<u8>)> {
        let done = self.try_ask("recording", recording_words(&what))?;
        let Reply { result, binary } = reply(done);
        Ok((result, binary))
    }
}

/// A question as the test's object gets it: a name and its arguments.
fn recording_words(what: &Recording) -> Json {
    match what {
        Recording::Start(params) => json!(["record_start", params]),
        Recording::Status => json!(["record_status"]),
        Recording::Stop => json!(["record_stop"]),
        Recording::Frame(id, number) => json!(["record_frame", id, number]),
        Recording::History => json!(["buffer_status"]),
        Recording::Index { after, limit } => json!(["buffer_index", after, limit]),
        Recording::HistoryFrame(number) => json!(["buffer_frame", number]),
        Recording::Clip { seconds, space } => json!(["buffer_clip", seconds, space]),
    }
}

fn recording_from(name: &str, args: Json) -> Result<Recording, String> {
    Ok(match name {
        "record_start" => Recording::Start(value(args)?),
        "record_status" => Recording::Status,
        "record_stop" => Recording::Stop,
        "record_frame" => {
            let (id, number) = take(args)?;
            Recording::Frame(id, number)
        }
        "buffer_status" => Recording::History,
        "buffer_index" => {
            let (after, limit) = take(args)?;
            Recording::Index { after, limit }
        }
        "buffer_frame" => Recording::HistoryFrame(value(args)?),
        "buffer_clip" => {
            let (seconds, space) = take(args)?;
            Recording::Clip { seconds, space }
        }
        _ => return Err(format!("no recording has {name}")),
    })
}

impl Capture for Fake {
    fn token(&self) -> Json {
        self.ask("token", json!([]))
    }
    fn probe(&self) -> Capabilities {
        self.ask("probe", json!([]))
    }
    fn start(&self, pointer: Option<bool>) -> Done<Json> {
        self.try_ask("start", json!([pointer]))
    }
    fn close(&self) -> Done<()> {
        self.try_ask("close", json!([]))
    }
    fn is_open(&self) -> bool {
        self.ask("is_open", json!([]))
    }
    fn available(&self) -> Usable {
        usable(self.ask("available", json!([])))
    }
    fn backend(&self) -> String {
        self.ask("backend", json!([]))
    }
    fn capture(&self, wanted: &Wanted) -> Done<Vec<Shot>> {
        let args = json!([
            wanted.what,
            wanted.folder,
            wanted.long_edge,
            wanted.pointer,
            wanted.copies,
            wanted.reserved,
            wanted.region,
        ]);
        self.try_ask("capture", args)
    }
    fn monitors(&self) -> Done<Vec<Monitor>> {
        self.try_ask("monitors", json!([]))
    }
    fn to_global(&self, at: (i32, i32), place: Place, guard_age: f64) -> Done<(i32, i32)> {
        let args = json!([
            at.0,
            at.1,
            place.monitor,
            place.shot,
            place.folders,
            guard_age
        ]);
        self.try_ask("to_global", args)
    }
    fn region(&self, area: [i32; 4], place: Place) -> Done<Region> {
        self.try_ask(
            "region",
            json!([area, place.monitor, place.shot, place.folders]),
        )
    }
    fn load_shot(&self, id: &str, folders: &[PathBuf]) -> Done<Shot> {
        self.try_ask("load_shot", json!([id, folders]))
    }
    fn keep_history(&self, wait: bool) {
        self.ask("keep_history", json!([wait]))
    }
    fn recording(&self, what: Recording) -> Done<(Json, Vec<u8>)> {
        SharedScreen::recording(self, what)
    }
}

impl Input for Fake {
    fn token(&self) -> Json {
        self.ask("token", json!([]))
    }
    fn probe(&self) -> Capabilities {
        self.ask("probe", json!([]))
    }
    fn available(&self) -> Usable {
        usable(self.ask("available", json!([])))
    }
    fn ensure(&self, keyboard: bool, pointer: bool, relative: bool) -> Done<f64> {
        self.try_ask("ensure", json!([keyboard, pointer, relative]))
    }
    fn position(&self) -> Done<Option<(i32, i32)>> {
        self.try_ask("position", json!([]))
    }
    fn move_to(&self, x: i32, y: i32, smooth: Option<bool>) -> Done<(i32, i32)> {
        self.try_ask("move_to", json!([x, y, smooth]))
    }
    fn move_by(&self, dx: i32, dy: i32) -> Done<(i32, i32)> {
        self.try_ask("move_by", json!([dx, dy]))
    }
    fn click(&self, button: &str, count: u32, hold_ms: Option<i64>) -> Done<()> {
        self.try_ask("click", json!([button, count, hold_ms]))
    }
    fn drag(&self, from: (i32, i32), to: (i32, i32), button: &str) -> Done<()> {
        self.try_ask("drag", json!([from.0, from.1, to.0, to.1, button]))
    }
    fn scroll(&self, amount: i32, horizontal: bool) -> Done<()> {
        self.try_ask("scroll", json!([amount, horizontal]))
    }
    fn button(&self, button: &str, down: bool) -> Done<()> {
        self.try_ask("button", json!([button, down]))
    }
    fn key(&self, combo: &str) -> Done<()> {
        self.try_ask("key", json!([combo]))
    }
    fn hold_key(&self, combo: &str, down: bool) -> Done<()> {
        self.try_ask("hold_key", json!([combo, down]))
    }
    fn type_text(&self, text: &str, raw: bool, restore: bool) -> Done<String> {
        self.try_ask("type_text", json!([text, raw, restore]))
    }
    fn held(&self) -> Done<Vec<String>> {
        self.try_ask("held", json!([]))
    }
    fn release_all(&self) -> Done<Vec<String>> {
        self.try_ask("release_all", json!([]))
    }
    fn auto_released(&self) -> Done<Vec<String>> {
        self.try_ask("auto_released", json!([]))
    }
    fn close(&self) -> Done<()> {
        self.try_ask("close", json!([]))
    }
}

impl Windows for Fake {
    fn token(&self) -> Json {
        self.ask("token", json!([]))
    }
    fn available(&self) -> Usable {
        usable(self.ask("available", json!([])))
    }
    fn focused(&self) -> Done<(String, String)> {
        self.try_ask("focused", json!([]))
    }
    fn focused_identity(&self) -> Option<Done<String>> {
        if !self.ask::<bool>("has_identity", json!([])) {
            return None;
        }
        Some(self.try_ask("focused_identity", json!([])))
    }
    fn list(&self) -> Done<Vec<Window>> {
        self.try_ask("list", json!([]))
    }
    fn describe(&self, windows: &[Window]) -> String {
        self.ask("describe", json!([windows]))
    }
}

impl Tree for Fake {
    fn probe(&self) -> Capabilities {
        self.ask("probe", json!([]))
    }
    fn dump(&self, target: &str, interactive_only: bool, max_nodes: u32) -> Done<Dump> {
        self.try_ask("dump", json!([target, interactive_only, max_nodes]))
    }
    fn click(&self, node: &str, action: &str) -> Done<Json> {
        self.try_ask("click", json!([node, action]))
    }
    fn set_text(&self, node: &str, text: &str) -> Done<Json> {
        self.try_ask("set_text", json!([node, text]))
    }
    fn close(&self) -> Done<()> {
        self.try_ask("close", json!([]))
    }
}

impl Clipboard for Fake {
    fn save(&self) -> Done<Option<Saved>> {
        let saved: Option<(String, String)> = self.try_ask("save", json!([]))?;
        Ok(saved.map(|(mime, data)| Saved {
            mime,
            data: STANDARD.decode(data).expect("base64"),
        }))
    }
    fn put(&self, text: &str) -> Done<()> {
        self.try_ask("put", json!([text]))
    }
    fn restore(&self, saved: Option<&Saved>) -> Done<()> {
        let saved = saved.map(|saved| (&saved.mime, STANDARD.encode(&saved.data)));
        self.try_ask("restore", json!([saved]))
    }
}

/// How helpers are made: by the test, or as they are for this config.
fn create(maker: Option<Asked>, cfg: &pcbridge::config::Config) -> Create {
    match maker {
        None => helper::create(cfg),
        Some(maker) => Box::new(move || {
            let helper: Fake = serde_json::from_value(maker.try_ask(json!([])).map_err(raised)?)
                .expect("a number of an object");
            Ok(Arc::new(helper))
        }),
    }
}

/// One helper for one grant, with the test's own helpers.
fn bound_call(objects: &Objects, method: &str, args: Json) -> Answer {
    if method == "new" {
        let (maker,): (Asked,) = take(args)?;
        let make = move || {
            let helper = maker.try_ask(json!([])).map_err(raised)?;
            let helper: Fake = serde_json::from_value(helper).expect("a number of an object");
            Ok(Arc::new(helper) as Arc<dyn Helper>)
        };
        return Ok(objects.keep(Bound::new(Box::new(make))));
    }
    let (number, rest): (u64, Json) = take(args)?;
    let bound = objects.get::<Bound>(number)?;
    match method {
        "for_grant" => {
            let (token, retire): (Token, Option<Asked>) = take(rest)?;
            let retire = |_: &dyn Helper| {
                if let Some(retire) = retire {
                    drop(retire.try_ask(json!([])));
                }
            };
            give(bound.for_grant(&token, retire).map(drop).map_err(refused)?)
        }
        "close" => {
            bound.close();
            give(())
        }
        "live" => give(bound.live().is_some()),
        _ => Err(format!("the helper of a grant has no {method}")),
    }
}

pub fn call(objects: &Objects, name: &str, args: &mut Option<Json>) -> Option<Answer> {
    const MODULES: [&str; 14] = [
        "bound",
        "share",
        "screen",
        "input",
        "tree",
        "runtime",
        "typing",
        "apps",
        "windows",
        "focused",
        "kwin",
        "panelicon",
        "tray",
        "execution",
    ];
    let (module, method) = name
        .split_once('.')
        .filter(|(module, _)| MODULES.contains(module))?;
    let args = args.take()?;
    Some(match module {
        "bound" => bound_call(objects, method, args),
        "share" => share_call(objects, method, args),
        "screen" => screen_call(objects, method, args),
        "input" => input_call(objects, method, args),
        "tree" => tree_call(objects, method, args),
        "runtime" => runtime_call(objects, method, args),
        "apps" | "windows" | "focused" => apps_call(name, args),
        "execution" => execution_call(method, args),
        _ => plain_call(name, args),
    })
}

/// The config, the gate and how helpers are made.
type NewPart = (Json, Fake, Option<Asked>);

fn answered((answer, binary): (Json, Vec<u8>)) -> Answer {
    Ok(json!([answer, STANDARD.encode(binary)]))
}

fn share_call(objects: &Objects, method: &str, args: Json) -> Answer {
    if method == "new" {
        let (cfg, gate, maker): NewPart = take(args)?;
        let cfg = Arc::new(config(cfg)?);
        let create = create(maker, &cfg);
        return Ok(objects.keep(Share::new(cfg, Arc::new(gate), create)));
    }
    let (number, rest): (u64, Json) = take(args)?;
    let share = objects.get::<Share>(number)?;
    match method {
        "open" => give(SharedScreen::open(&*share, value(rest)?).map_err(refused)?),
        "close" => give(SharedScreen::close(&*share).map_err(refused)?),
        "is_open" => give(share.is_open()),
        "set_pointer" => {
            share.set_pointer(value(rest)?);
            give(())
        }
        "frame" => {
            let connector: String = value(rest)?;
            let taken = share.frame(&connector).map_err(refused)?;
            Ok(json!([STANDARD.encode(taken.png), taken.at]))
        }
        "guarded" => {
            // The guard, and `work` between its first and its last look.
            let (what, work): (String, Asked) = take(rest)?;
            let guard = share.guard(&what).map_err(refused)?;
            let look = || guard.as_ref().map_or(Ok(()), |guard| guard());
            look().map_err(refused)?;
            drop(work.try_ask(json!([])));
            give(look().map(|()| guard.is_some()).map_err(refused)?)
        }
        "keep_history" => {
            SharedScreen::keep_history(&*share, value(rest)?);
            give(())
        }
        name => {
            let what = recording_from(name, rest)?;
            answered(SharedScreen::recording(&*share, what).map_err(refused)?)
        }
    }
}

fn screen_call(objects: &Objects, method: &str, args: Json) -> Answer {
    if method == "new" {
        let (cfg, share): (Json, Fake) = take(args)?;
        return Ok(objects.keep(NativeCapture::new(Arc::new(config(cfg)?), Box::new(share))));
    }
    let (number, rest): (u64, Json) = take(args)?;
    let screen = objects.get::<NativeCapture>(number)?;
    match method {
        "token" => give(screen.token()),
        "probe" => give(screen.probe()),
        "start" => give(screen.start(value(rest)?).map_err(refused)?),
        "close" => give(screen.close().map_err(refused)?),
        "is_open" => give(screen.is_open()),
        "available" => give(screen.available().err()),
        "backend" => give(screen.backend()),
        "capture" => {
            type Args = (
                String,
                PathBuf,
                u32,
                bool,
                Vec<PathBuf>,
                Vec<PathBuf>,
                Option<Region>,
            );
            let (what, folder, long_edge, pointer, copies, reserved, region): Args = take(rest)?;
            let wanted = Wanted {
                what: &what,
                folder: &folder,
                long_edge,
                pointer,
                copies: &copies,
                reserved: &reserved,
                region,
            };
            give(screen.capture(&wanted).map_err(refused)?)
        }
        "keep_history" => {
            screen.keep_history(value(rest)?);
            give(())
        }
        name => {
            let what = recording_from(name, rest)?;
            answered(screen.recording(what).map_err(refused)?)
        }
    }
}

fn input_call(objects: &Objects, method: &str, args: Json) -> Answer {
    if method == "new" {
        let (cfg, gate, maker): NewPart = take(args)?;
        let cfg = Arc::new(config(cfg)?);
        let create = create(maker, &cfg);
        return Ok(objects.keep(NativeInput::new(cfg, Arc::new(gate), create)));
    }
    let (number, rest): (u64, Json) = take(args)?;
    let input = objects.get::<NativeInput>(number)?;
    match method {
        "token" => give(input.token()),
        "probe" => give(input.probe()),
        "available" => give(input.available().err()),
        "ensure" => {
            let (keyboard, pointer, relative) = take(rest)?;
            give(input.ensure(keyboard, pointer, relative).map_err(refused)?)
        }
        "position" => give(input.position().map_err(refused)?),
        "move_to" => {
            let (x, y, smooth) = take(rest)?;
            give(input.move_to(x, y, smooth).map_err(refused)?)
        }
        "move_by" => {
            let (dx, dy) = take(rest)?;
            give(input.move_by(dx, dy).map_err(refused)?)
        }
        "click" => {
            let (button, count, hold): (String, u32, Option<i64>) = take(rest)?;
            give(input.click(&button, count, hold).map_err(refused)?)
        }
        "drag" => {
            let (x, y, to_x, to_y, button): (i32, i32, i32, i32, String) = take(rest)?;
            give(input.drag((x, y), (to_x, to_y), &button).map_err(refused)?)
        }
        "scroll" => {
            let (amount, horizontal) = take(rest)?;
            give(input.scroll(amount, horizontal).map_err(refused)?)
        }
        "button" => {
            let (button, down): (String, bool) = take(rest)?;
            give(input.button(&button, down).map_err(refused)?)
        }
        "key" => give(input.key(&value::<String>(rest)?).map_err(refused)?),
        "hold_key" => {
            let (combo, down): (String, bool) = take(rest)?;
            give(input.hold_key(&combo, down).map_err(refused)?)
        }
        "type_text" => {
            let (text, raw, restore): (String, bool, bool) = take(rest)?;
            give(input.type_text(&text, raw, restore).map_err(refused)?)
        }
        "held" => give(input.held().map_err(refused)?),
        "release_all" => give(input.release_all().map_err(refused)?),
        "auto_released" => give(input.auto_released().map_err(refused)?),
        "close" => give(input.close().map_err(refused)?),
        "clipboard_save" => {
            let saved = input.save().map_err(refused)?;
            give(saved.map(|saved| (saved.mime, STANDARD.encode(saved.data))))
        }
        "clipboard_put" => give(input.put(&value::<String>(rest)?).map_err(refused)?),
        "clipboard_restore" => {
            let saved: Option<(String, String)> = value(rest)?;
            let saved = saved.map(|(mime, data)| Saved {
                mime,
                data: STANDARD.decode(data).expect("base64"),
            });
            give(input.restore(saved.as_ref()).map_err(refused)?)
        }
        _ => Err(format!("the input has no {method}")),
    }
}

fn tree_call(objects: &Objects, method: &str, args: Json) -> Answer {
    match method {
        "new" => {
            let (cfg, gate, maker): NewPart = take(args)?;
            let cfg = Arc::new(config(cfg)?);
            let create = create(maker, &cfg);
            return Ok(objects.keep(NativeTree::new(cfg, Arc::new(gate), create)));
        }
        "read_dump" => return give(tree::read_dump(value(args)?).map_err(refused)?),
        "read_windows" => return give(tree::read_windows(&value::<Json>(args)?).map_err(refused)?),
        "describe" => return give(value::<Dump>(args)?.describe()),
        "describe_windows" => {
            return give(tree::describe_windows(&value::<Vec<Window>>(args)?));
        }
        "find" => {
            let (dump, id): (Dump, String) = take(args)?;
            return give(dump.find(&id).map_err(refused)?);
        }
        _ => {}
    }
    let (number, session, rest): (u64, Option<Given>, Json) = take(args)?;
    let _entered = within(session);
    let tree = objects.get::<NativeTree>(number)?;
    match method {
        "token" => give(Windows::token(&*tree)),
        "probe" => give(tree.probe()),
        "available" => give(tree.available().err()),
        "focused" => give(tree.focused().map_err(refused)?),
        "list" => give(tree.list().map_err(refused)?),
        "dump" => {
            let (target, interactive_only, max_nodes): (String, bool, u32) = take(rest)?;
            give(
                tree.dump(&target, interactive_only, max_nodes)
                    .map_err(refused)?,
            )
        }
        "click" => {
            let (node, action): (String, String) = take(rest)?;
            give(tree.click(&node, &action).map_err(refused)?)
        }
        "set_text" => {
            let (node, text): (String, String) = take(rest)?;
            give(tree.set_text(&node, &text).map_err(refused)?)
        }
        "close" => give(tree.close().map_err(refused)?),
        _ => Err(format!("the tree has no {method}")),
    }
}

#[derive(serde::Deserialize)]
struct NewRuntime {
    gate: Fake,
    capture: Fake,
    input: Fake,
    tree: Fake,
    windows: Option<Fake>,
    state: Fake,
    lock: Option<PathBuf>,
    limit: i64,
}

fn runtime_call(objects: &Objects, method: &str, args: Json) -> Answer {
    if method == "new" {
        let (new,): (NewRuntime,) = take(args)?;
        return Ok(objects.keep(Runtime::with(Parts {
            gate: Arc::new(new.gate),
            capture: Arc::new(new.capture),
            input: Arc::new(new.input),
            tree: Arc::new(new.tree),
            windows: new
                .windows
                .map(|windows| Arc::new(windows) as Arc<dyn Windows>),
            state: Arc::new(new.state),
            lock: new.lock.map(Execution::new),
            limit: new.limit,
        })));
    }
    if method == "write" {
        // The body of the test's `with`; it gets questions to the guard.
        let (number, (tool,), body): (u64, (String,), Asked) = take(args)?;
        let runtime = objects.get::<Arc<Runtime>>(number)?;
        let done = runtime.write(&tool, |guard| while_guarded(guard, body));
        return give(done.map_err(refused)?);
    }
    let (number, rest): (u64, Json) = take(args)?;
    let runtime = objects.get::<Arc<Runtime>>(number)?;
    match method {
        "capabilities" => give(runtime.capabilities(value(rest)?)),
        "record" => {
            let (name, capability): (String, _) = take(rest)?;
            runtime.record(&name, capability);
            give(())
        }
        "forget_capabilities" => {
            runtime.forget_capabilities();
            give(())
        }
        "start_capture" => give(runtime.start_capture(value(rest)?).map_err(refused)?),
        "stop_capture" => give(runtime.stop_capture().map_err(refused)?),
        "follow_grant" => {
            runtime.follow_grant();
            give(())
        }
        "close_if_ended" => {
            runtime.close_if_ended();
            give(())
        }
        "touch" => give(runtime.touch()),
        "release" => {
            runtime.release();
            give(())
        }
        "close" => {
            runtime.close();
            give(())
        }
        _ => Err(format!("the runtime has no {method}")),
    }
}

/// Lets the test work under this guard. It answers with what it wants to know
/// until it is done: `["before", action]`, `["check"]`, or nothing.
fn while_guarded(guard: &Guard, body: Asked) -> Done<()> {
    let mut said = json!({ "waited": guard.waited() });
    loop {
        let next = body.try_ask(json!([said])).map_err(raised)?;
        let answer = match next[0].as_str() {
            Some("before") => guard.before(next[1].as_str().unwrap_or_default()),
            Some("check") => guard.check(),
            _ => return Ok(()),
        };
        said = json!({ "error": answer.err() });
    }
}

fn execution_call(method: &str, args: Json) -> Answer {
    match method {
        "hold" => {
            type Args = (PathBuf, String, f64, Option<Asked>, i64, Asked);
            let (folder, tool, wait, verify, limit, body): Args = take(args)?;
            let slot = Execution::new(folder).hold(&tool, wait).map_err(refused)?;
            let verify = move || {
                verify.map_or(Ok(()), |verify| {
                    verify.try_ask(json!([])).map(drop).map_err(raised)
                })
            };
            let guard = Guard::new(Box::new(verify), Some(slot), limit);
            give(while_guarded(&guard, body).map_err(refused)?)
        }
        "guard" => {
            let (verify, body): (Asked, Asked) = take(args)?;
            let verify = move || verify.try_ask(json!([])).map(drop).map_err(raised);
            let guard = Guard::new(Box::new(verify), None, 0);
            give(while_guarded(&guard, body).map_err(refused)?)
        }
        _ => Err(format!("the execution has no {method}")),
    }
}

fn apps_call(name: &str, args: Json) -> Answer {
    match name {
        "apps.plain" => give(apps::plain(&one(args)?)),
        "apps.installed" => give(apps::installed()),
        "apps.find" => {
            let (name, all): (String, Vec<Entry>) = take(args)?;
            give(apps::find(&name, &all))
        }
        "apps.resolve" => {
            let (name, all): (String, Vec<Entry>) = take(args)?;
            give(apps::resolve(&name, all))
        }
        "apps.is_app" => {
            let (entry, app): (Entry, String) = take(args)?;
            give(entry.is_app(&app))
        }
        "apps.is_shown" => {
            let (app, name, title): (App, String, String) = take(args)?;
            give(app.is_shown(&name, &title))
        }
        "apps.blocked_launch" => {
            let (command, blocked): (String, Vec<String>) = take(args)?;
            give(apps::blocked_launch(&command, &blocked))
        }
        "apps.in_own_scope" => {
            let (name, argv): (String, Vec<String>) = take(args)?;
            give(apps::in_own_scope(&name, argv))
        }
        "apps.launch" => {
            let (app, windows, deadline): (App, Fake, Option<f64>) = take(args)?;
            give(apps::launch(&app, &windows, deadline).map_err(refused)?)
        }
        "apps.bring_to_front" => {
            type Args = (String, Fake, Fake, Option<f64>, Option<Asked>);
            let (target, input, windows, deadline, checkpoint): Args = take(args)?;
            let check =
                checkpoint.map(|asked| move || asked.try_ask(json!([])).map(drop).map_err(raised));
            let front = Front {
                input: &input,
                windows: &windows,
                deadline,
                checkpoint: check.as_ref().map(|check| check as &dyn Fn() -> Done<()>),
            };
            give(apps::bring_to_front(&target, &front).map_err(refused)?)
        }
        "windows.list" => give(windows::Hyprland.list().map_err(refused)?),
        "windows.focused" => give(windows::Hyprland.focused().map_err(refused)?),
        "windows.identity" => give(
            windows::Hyprland
                .focused_identity()
                .expect("it has one")
                .map_err(refused)?,
        ),
        "windows.available" => give(windows::Hyprland.available().err()),
        "windows.describe" => give(windows::Hyprland.describe(&value::<Vec<Window>>(args)?)),
        "windows.activate" => {
            let (target, app, check, deadline): (String, App, Asked, Option<f64>) = take(args)?;
            let check = move || check.try_ask(json!([])).map(drop).map_err(raised);
            give(windows::activate(&target, &app, &check, deadline).map_err(refused)?)
        }
        "focused.can_activate" => give(focused::can_activate()),
        "focused.activate" => give(focused::activate(&value::<String>(args)?)),
        "focused.window" => give(focused::window()),
        "focused.hint" => give(focused::hint()),
        "focused.extension_tells_frames" => give(focused::extension_tells_frames()),
        "focused.gnome_frame" => give(focused::gnome_frame()?),
        "focused.region" => {
            // The region, then `work`, then whether it is still true.
            let (work,): (Option<Asked>,) = take(args)?;
            let (region, check) = focused::region().map_err(refused)?;
            if let Some(work) = work {
                drop(work.try_ask(json!([])));
                check.map_or(Ok(()), |check| check()).map_err(refused)?;
            }
            give(region)
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

fn plain_call(name: &str, args: Json) -> Answer {
    match name {
        "typing.type_text" => {
            type Args = (String, bool, bool, Asked, Fake);
            let (text, raw, restore, press, clipboard): Args = take(args)?;
            let press = |combo: &str| press.try_ask(json!([combo])).map(drop).map_err(raised);
            give(typing::type_text(&text, raw, restore, &press, &clipboard).map_err(refused)?)
        }
        "typing.click_hold" => give(typing::click_hold(value(args)?).map_err(refused)?),
        "kwin.entry" => give(kwin::entry(&value::<PathBuf>(args)?)),
        "kwin.folders" => give(kwin::folders()),
        "kwin.allowing_file" => give(kwin::allowing_file(&value::<PathBuf>(args)?)),
        "kwin.allow" => {
            give(kwin::allow(&value::<PathBuf>(args)?).map_err(|error| error.to_string())?)
        }
        "panelicon.mode" => give(panelicon::mode()?),
        "panelicon.set_mode" => give(panelicon::set_mode(&value::<String>(args)?)?),
        "panelicon.running_version" => give(panelicon::running_version()),
        "panelicon.is_supported" => give(panelicon::is_supported(
            value::<Option<String>>(args)?.as_deref(),
        )),
        "tray.in_terminal" => give(tray::in_terminal(&value::<Vec<String>>(args)?)),
        "tray.act" => {
            let (word, gate): (String, Fake) = take(args)?;
            tray::act(&word, &gate);
            give(())
        }
        _ => Err(format!("nothing answers to {name}")),
    }
}

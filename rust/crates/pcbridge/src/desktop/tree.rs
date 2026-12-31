//! The accessibility tree: what is in a window, by a short id each.
//!
//! The native helper reads and acts; the ids and the text for the model are
//! made here. An id is short because the model copies it, and says nothing about
//! the place: a new tab elsewhere in the window must not change the id of the
//! same button.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use sha2::{Digest as _, Sha256};

use super::capability::{Capabilities, Capability, State};
use super::errors::{Category, Code, Error, Result};
use super::helper::{Bound, Create, ready, token};
use super::lease::Token;
use super::provider::{SharedGrants, Tree, Windows};
use super::{focused, policy};
use crate::config::Config;
use crate::session::PerSession;
use crate::text::hex;

const BACKEND: &str = "linux.atspi.native";
/// The helper gives up earlier than this, and then says why.
const TIMEOUT: Duration = Duration::from_secs(20);
const SHORTEST_ID: usize = 4;
const NO_ACTION: &str = "no action";
const KEYBOARD_ONLY: &str = "editable by keyboard only";

fn some<'de, D, T>(from: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::deserialize(from).map(Option::unwrap_or_default)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    #[serde(deserialize_with = "some")]
    pub role: String,
    #[serde(deserialize_with = "some")]
    pub name: String,
    pub states: Vec<String>,
    pub actions: Vec<String>,
    /// The text can be written: the application has the interface for it.
    pub editable: bool,
    pub depth: u32,
    /// The object the helper acts on. Never shown.
    #[serde(rename = "ref")]
    pub reference: String,
    /// What the model calls it.
    pub id: String,
    digest: String,
}

impl Node {
    /// A field that the application calls editable without the interface to
    /// write it (Qt Quick, measured): only typing works.
    fn is_keyboard_only(&self) -> bool {
        !self.editable && self.states.iter().any(|state| state == "editable")
    }

    fn describe(&self) -> String {
        let mut text = format!("#{} {}", self.id, self.role);
        if !self.name.is_empty() {
            text += &format!(" \"{}\"", self.name);
        }
        let hidden = ["sensitive", "enabled", "editable"];
        let mut flags: Vec<&str> = self.states.iter().map(String::as_str).collect();
        flags.retain(|state| !hidden.contains(state));
        if self.editable {
            flags.push("editable");
        } else if self.is_keyboard_only() {
            flags.push(KEYBOARD_ONLY);
        } else if self.actions.is_empty() {
            flags.push(NO_ACTION);
        }
        if !flags.is_empty() {
            text += &format!(" [{}]", flags.join(", "));
        }
        text
    }
}

/// What was in a window at one moment. An action names it by `snapshot`, and
/// the helper touches only what it listed there itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dump {
    #[serde(deserialize_with = "some")]
    pub app: String,
    #[serde(deserialize_with = "some")]
    pub window: String,
    pub nodes: Vec<Node>,
    pub truncated: bool,
    pub snapshot: String,
    pub app_pid: i32,
    /// How many applications have this name.
    pub same_name: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    #[serde(deserialize_with = "some")]
    pub app: String,
    #[serde(rename = "window", alias = "title", deserialize_with = "some")]
    pub title: String,
    #[serde(deserialize_with = "some")]
    pub role: String,
    pub active: bool,
    pub children: u32,
    pub app_pid: i32,
    #[serde(rename = "ref")]
    pub reference: String,
    /// Hyprland's: another window at the same address has another one.
    pub stable_id: String,
}

fn invalid() -> Box<Error> {
    Error::new(
        Code::InvalidFrame,
        Category::Ipc,
        "The native accessibility helper returned an invalid answer.",
    )
    .action("check_native_protocol")
    .backend(BACKEND)
}

/// Gives each node the shortest beginning of its hash that no other one has.
/// Four digits alone are the same for two nodes in most lists of 400.
fn name_nodes(nodes: &mut [Node]) -> Result<()> {
    let mut seen: HashMap<(String, String), u32> = HashMap::new();
    for node in &mut *nodes {
        if node.role.is_empty() {
            node.role = "?".into();
        }
        let times = seen
            .entry((node.role.clone(), node.name.clone()))
            .or_default();
        let key = format!("{}\0{}\0{times}", node.role, node.name);
        node.digest = hex(&Sha256::digest(key));
        *times += 1;
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by(|a, b| nodes[*a].digest.cmp(&nodes[*b].digest));
    let mut needed = vec![SHORTEST_ID; nodes.len()];
    for pair in order.windows(2) {
        let (a, b) = (&nodes[pair[0]].digest, &nodes[pair[1]].digest);
        let same = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
        if same == a.len() {
            return Err(refused(
                Code::ElementAmbiguous,
                "Two nodes got the same id; the list cannot be trusted.",
            ));
        }
        for at in pair {
            needed[*at] = needed[*at].max(same + 1);
        }
    }
    for (node, length) in nodes.iter_mut().zip(needed) {
        node.id = node.digest[..length].into();
    }
    Ok(())
}

/// The helper's answer to `accessibility.dump`.
pub fn read_dump(answer: Json) -> Result<Dump> {
    let mut dump: Dump = serde_json::from_value(answer).map_err(|_| invalid())?;
    name_nodes(&mut dump.nodes)?;
    if dump.app.is_empty() {
        dump.app = "?".into();
    }
    if dump.snapshot.is_empty() {
        let mut random = [0; 6];
        let _ = getrandom::fill(&mut random);
        dump.snapshot = hex(&random);
    }
    Ok(dump)
}

/// The helper's answer to `accessibility.windows`, without the services that
/// have no window.
pub fn read_windows(answer: &Json) -> Result<Vec<Window>> {
    let windows = answer["windows"].as_array().cloned().unwrap_or_default();
    let windows: std::result::Result<Vec<Window>, _> =
        windows.into_iter().map(serde_json::from_value).collect();
    let mut windows = windows.map_err(|_| invalid())?;
    for window in &mut windows {
        window.title = window.title.trim().into();
        let app = window.app.trim();
        window.app = if app.is_empty() { "?" } else { app }.into();
    }
    windows.retain(|window| !window.title.is_empty() || window.active);
    Ok(windows)
}

impl Dump {
    /// The node with this id, or with the longer one of an earlier list.
    pub fn find(&self, id: &str) -> Result<&Node> {
        let id = id.trim().trim_start_matches('#').to_lowercase();
        if let Some(node) = self.nodes.iter().find(|node| node.id == id) {
            return Ok(node);
        }
        let long = id.len() >= SHORTEST_ID;
        let fits = self
            .nodes
            .iter()
            .filter(|node| long && node.digest.starts_with(&id));
        let fits: Vec<&Node> = fits.collect();
        match fits[..] {
            [node] => Ok(node),
            [] => Err(refused(
                Code::ElementStale,
                format!(
                    "#{id} is not known. Get a current list with ui_dump first (ids belong to \
                     that list)."
                ),
            )),
            _ => {
                let shown: Vec<_> = fits
                    .iter()
                    .take(4)
                    .map(|node| format!("#{}", node.id))
                    .collect();
                Err(refused(
                    Code::ElementAmbiguous,
                    format!(
                        "#{id} matches more than one element in this list ({}). Use the full id \
                         from the list.",
                        shown.join(", ")
                    ),
                ))
            }
        }
    }

    /// The list for the model.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut lines = vec![if self.window.is_empty() {
            format!("**{}**", self.app)
        } else {
            format!("**{}** — {}", self.app, self.window)
        }];
        if self.same_name > 1 {
            lines.push(format!(
                "Note: {} applications with this name are open; this list is the one with pid {} \
                 (the focused one, if it was).",
                self.same_name, self.app_pid
            ));
        }
        lines.push(String::new());
        if self.nodes.is_empty() {
            lines.push(
                "This window publishes no accessibility tree (it came back empty). Chromium-based \
                 browsers (Helium, Chrome, Brave) and some Electron applications give no content \
                 without `--force-renderer-accessibility`. Use screen_capture to see the screen."
                    .into(),
            );
            return lines.join("\n");
        }
        lines.extend(
            self.nodes
                .iter()
                .map(|node| format!("  {}", node.describe())),
        );
        let count = |is: &dyn Fn(&Node) -> bool| self.nodes.iter().filter(|node| is(node)).count();
        lines.push(String::new());
        lines.push(format!(
            "{} node(s) · {} clickable · {} editable",
            self.nodes.len(),
            count(&|node| !node.actions.is_empty()),
            count(&|node| node.editable)
        ));
        if count(&Node::is_keyboard_only) > 0 {
            lines.push(format!(
                "A field marked \"{KEYBOARD_ONLY}\" takes no ui_set_text: focus it (ui_click, or \
                 `mouse` where it offers no action), then type with `keyboard`."
            ));
        }
        if self.truncated {
            lines.push(
                "⚠️ The list was cut short. Narrow it with target set to one application.".into(),
            );
        }
        lines.push(
            "To click use ui_click(\"#id\"); to type into a text field ui_set_text(\"#id\", \
             \"...\")."
                .into(),
        );
        lines.join("\n")
    }
}

#[must_use]
pub fn describe_windows(windows: &[Window]) -> String {
    if windows.is_empty() {
        return "No open window is visible. AT-SPI only shows applications that publish an \
                accessibility tree; some Chromium-based applications do not appear at all without \
                `--force-renderer-accessibility`. Use screen_capture to look at the screen."
            .into();
    }
    let line = |window: &Window| {
        let mark = if window.active { "▸ " } else { "  " };
        let title = if window.title.is_empty() { "" } else { " — " };
        format!("{mark}{}{title}{}", window.app, window.title)
    };
    let lines: Vec<String> = windows.iter().map(line).collect();
    format!(
        "{}\n\n{} window(s) · ▸ focused\nNOTE: only applications that publish an accessibility \
         tree are listed; an open application may be missing here.",
        lines.join("\n"),
        windows.len()
    )
}

/// An error about an element, with what helps against it.
fn refused(code: Code, message: impl Into<String>) -> Box<Error> {
    let error = |category: Category| Error::new(code, category, message).backend(BACKEND);
    match code {
        // Another try with the same id does not help; a new list does.
        Code::ElementStale | Code::ElementAmbiguous | Code::TargetMismatch => {
            error(Category::Accessibility).retry().action(
                "Find the target again: refresh the list with ui_dump or look at the open windows \
                 with window_list.",
            )
        }
        Code::Timeout => error(Category::Execution)
            .retry()
            .action("The application may be hung; look with screen_capture."),
        Code::ExecutionUnknown => error(Category::Execution)
            .state("unknown")
            .action("Before repeating, look at the result with ui_dump or screen_capture."),
        Code::ActionUnsupported => error(Category::Accessibility).action(
            "This element does not offer that action; look at a screenshot and pick another way.",
        ),
        // The field was written: the same text changes nothing.
        Code::TextMismatch => error(Category::Accessibility).action(
            "The field did not take the text as given; look with ui_dump and try a text the field \
             accepts.",
        ),
        _ => error(Category::Accessibility).action("Refresh the accessibility tree and try again."),
    }
}

/// The tree through the native helper of the open grant.
pub struct NativeTree {
    cfg: Arc<Config>,
    gate: SharedGrants,
    helper: Bound,
    /// Each client's own: `#1b72` is a node of the list that this client got.
    last: Arc<PerSession<Dump>>,
}

impl NativeTree {
    #[must_use]
    pub fn new(cfg: Arc<Config>, gate: SharedGrants, create: Create) -> Self {
        Self {
            cfg,
            gate,
            helper: Bound::new(create),
            last: PerSession::new(64),
        }
    }

    fn request(
        &self,
        token: &Token,
        method: &str,
        mut params: Json,
        text: Option<&str>,
        may_hint: bool,
    ) -> Result<Json> {
        let acts = params.get("snapshot").is_some();
        let helper = self.helper.for_grant(token, |_| ())?;
        params["grant_id"] = token.grant_id.as_str().into();
        params["revoke_epoch"] = token.revoke_epoch.into();
        if may_hint {
            // Its features come with the start; a helper that does not start
            // says so below.
            let _ = helper.start();
            // An older one refuses what it does not know.
            let hint = helper.has("accessibility.focus_hint") == Some(true);
            if let Some(hint) = hint.then(focused::hint).flatten() {
                params["focus"] = hint;
            }
        }
        let binary = text.unwrap_or_default().as_bytes().to_vec();
        let reply = helper.request(method, params, binary, TIMEOUT);
        let feature = if acts {
            "accessibility.action"
        } else {
            "accessibility.read"
        };
        let reply = reply.map_err(|error| match error.code {
            Code::Unsupported if helper.has(feature) != Some(true) => Error::new(
                Code::BackendUnavailable,
                Category::Capability,
                format!(
                    "The native helper does not know this accessibility method ({method}; an \
                     older build). Rebuild it with `scripts/build-native.sh`."
                ),
            )
            .action("scripts/build-native.sh")
            .backend(BACKEND),
            // It was sent and may have happened: never again.
            _ if acts && error.execution_state.as_deref() == Some("unknown") => refused(
                Code::ExecutionUnknown,
                "The native helper did not answer the action; it may or may not have happened. \
                 Not repeated: look at the result with ui_dump or screen_capture first.",
            ),
            Code::ElementStale
            | Code::ElementAmbiguous
            | Code::TargetMismatch
            | Code::Timeout
            | Code::ActionUnsupported
            | Code::TextMismatch
            | Code::ExecutionUnknown => refused(error.code, error.message.clone()),
            _ => error,
        })?;
        if reply.result["ok"] == true {
            Ok(reply.result)
        } else {
            Err(invalid())
        }
    }

    fn token(&self) -> Result<Token> {
        token(&*self.gate, "the accessibility tree is not read", BACKEND)
    }

    fn act(&self, id: &str, method: &str, more: &Json, text: Option<&str>) -> Result<Json> {
        let no_list = "ui_dump has not been called yet; the ids come from its list.";
        let dump = self
            .last
            .get()
            .ok_or_else(|| refused(Code::ElementStale, no_list))?;
        let node = dump.find(id)?;
        let title = format!("{} \"{}\"", node.role, node.name);
        if text.is_some() {
            policy::check_text_target(&node.role, &node.name)?;
            if node.is_keyboard_only() {
                return Err(refused(
                    Code::ActionUnsupported,
                    format!(
                        "{title} is {KEYBOARD_ONLY}: the application offers no EditableText \
                         interface, so ui_set_text cannot write it. Focus it, then type with \
                         `keyboard`."
                    ),
                ));
            }
        } else if node.actions.is_empty() {
            return Err(refused(
                Code::ActionUnsupported,
                format!(
                    "{title} offers no action. Not trying a coordinate click -- the positions \
                     AT-SPI reports are wrong on this system. Look with screen_capture and use \
                     `mouse`."
                ),
            ));
        }
        let mut params = json!({ "snapshot": dump.snapshot, "ref": node.reference });
        if let (Some(params), Some(more)) = (params.as_object_mut(), more.as_object()) {
            params.extend(more.clone());
        }
        let mut done = self.request(&self.token()?, method, params, text, false)?;
        done["snapshot"] = dump.snapshot.into();
        Ok(done)
    }
}

impl Windows for NativeTree {
    fn token(&self) -> Json {
        json!(ready(&self.cfg).err())
    }
    fn available(&self) -> std::result::Result<(), String> {
        ready(&self.cfg)
    }
    fn focused(&self) -> Result<(String, String)> {
        // The grant of now: this is also asked after the call's own ended.
        let token = self.gate.current_token().map_or_else(|| self.token(), Ok)?;
        let answer = self.request(&token, "accessibility.focused", json!({}), None, true)?;
        let text = |name: &str| answer[name].as_str().unwrap_or_default().to_owned();
        let app = text("app");
        Ok((
            if app.is_empty() { "?".into() } else { app },
            text("window"),
        ))
    }
    fn list(&self) -> Result<Vec<Window>> {
        let token = self.gate.current_token().map_or_else(|| self.token(), Ok)?;
        read_windows(&self.request(&token, "accessibility.windows", json!({}), None, true)?)
    }
    fn describe(&self, windows: &[Window]) -> String {
        describe_windows(windows)
    }
}

impl Tree for NativeTree {
    fn probe(&self) -> Capabilities {
        let mut found = Capabilities::new();
        let ready = ready(&self.cfg);
        let limited = "Only accessibility-visible applications are listed.";
        for (name, state, note) in [
            ("accessibility.read", State::Supported, ""),
            ("accessibility.action", State::Supported, ""),
            ("window.list", State::Degraded, limited),
        ] {
            let capability = match &ready {
                Ok(()) => Capability::new(state, BACKEND, "os.accessibility").note(note),
                Err(why) => Capability::new(State::Unavailable, BACKEND, "os.accessibility")
                    .because(Code::DependencyMissing)
                    .note(why),
            };
            found.insert(name.into(), capability);
        }
        found
    }

    fn dump(&self, target: &str, interactive_only: bool, max_nodes: u32) -> Result<Dump> {
        let params = json!({
            "target": target, "interactive_only": interactive_only, "max_nodes": max_nodes,
        });
        let focused = ["", "focused", "odak", "aktif"];
        let may_hint = focused.contains(&target.trim().to_lowercase().as_str());
        let answer = self.request(&self.token()?, "accessibility.dump", params, None, may_hint)?;
        let dump = read_dump(answer)?;
        self.last.with(Dump::default, |last| last.clone_from(&dump));
        Ok(dump)
    }

    fn click(&self, node: &str, action: &str) -> Result<Json> {
        self.act(
            node,
            "accessibility.act",
            &json!({ "action": action }),
            None,
        )
    }

    fn set_text(&self, node: &str, text: &str) -> Result<Json> {
        self.act(node, "accessibility.set_text", &json!({}), Some(text))
    }

    fn close(&self) -> Result<()> {
        self.helper.close();
        Ok(())
    }
}

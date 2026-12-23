//! Turns "opus 5, high" into an agent, a model and an effort it accepts.
//!
//! Pure: it reads nothing and starts nothing. The rules are in `config.toml`,
//! so a new CLI needs no change here.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::config::{AgentSpec, Config};

/// From low to high. A level an agent does not accept becomes the next lower
/// one that it does.
pub const EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultracode"];

/// Free text as a key to compare: `Gemini 3.6 Flash`, `gemini-3.6-flash` and
/// `gemini_3_6_flash` are one, and so are `Opus5` and `opus 5`.
#[must_use]
pub fn normalize(text: &str) -> String {
    let mut out = String::new();
    let mut last = ' ';
    for c in text.to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { ' ' };
        let border = (last.is_ascii_alphabetic() && c.is_ascii_digit())
            || (last.is_ascii_digit() && c.is_ascii_alphabetic());
        if border || (c != ' ' && last == ' ' && !out.is_empty()) {
            out.push(' ');
        }
        if c != ' ' {
            out.push(c);
        }
        last = c;
    }
    out
}

/// What a request came to. With an `error` the job must not start.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub agent: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

impl Resolution {
    /// `agent: claude · model: opus · effort: high`.
    #[must_use]
    pub fn headline(&self) -> String {
        let model = self.model.as_deref().unwrap_or("(CLI default)");
        let mut out = format!("agent: {} · model: {model}", self.agent);
        if let Some(effort) = &self.effort {
            let _ = write!(out, " · effort: {effort}");
        }
        out
    }

    fn refused(agent: &str, error: String) -> Self {
        Self {
            agent: agent.into(),
            error: Some(error),
            ..Self::default()
        }
    }
}

/// Every effort the agent accepts with some model.
#[must_use]
pub fn agent_efforts(spec: &AgentSpec) -> Vec<String> {
    let mut seen = spec.efforts.clone();
    for effort in spec.model_efforts.values().flatten() {
        if !seen.contains(effort) {
            seen.push(effort.clone());
        }
    }
    seen
}

/// The name the config uses for this text. An alias wins over a model and a
/// model over an effort: who wrote the alias meant it.
fn canonical(spec: &AgentSpec, text: &str) -> Option<String> {
    let key = normalize(text);
    let known = |key: &str| {
        let models = spec.known_models();
        let efforts = agent_efforts(spec);
        let standard = EFFORTS.iter().map(|effort| (*effort).to_owned());
        let names = standard.chain(efforts).chain(models);
        names.filter(|name| normalize(name) == key).next_back()
    };
    let mut alias = spec.aliases.iter().rev();
    match alias.find(|(name, _)| normalize(name) == key) {
        Some((_, name)) => known(&normalize(name)).or_else(|| Some(name.clone())),
        None => known(&key),
    }
}

fn enabled_names(cfg: &Config) -> String {
    let enabled = cfg.agents.iter().filter(|(_, spec)| spec.enabled);
    or_dash(enabled.map(|(name, _)| name.as_str()))
}

/// `a, b, c`, or `-` for none.
pub fn or_dash<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    if names.is_empty() {
        "-".into()
    } else {
        names.join(", ")
    }
}

fn list(names: &[String]) -> String {
    or_dash(names.iter().map(String::as_str))
}

/// The nearest lower effort the agent accepts, and a note when it changed.
fn clamp(effort: &str, allowed: &[String]) -> (String, Option<String>) {
    if allowed.iter().any(|name| name == effort) {
        return (effort.into(), None);
    }
    let ordered: Vec<&str> = EFFORTS
        .into_iter()
        .filter(|effort| allowed.iter().any(|name| name == effort))
        .collect();
    let Some(highest) = ordered.last() else {
        let used = allowed[0].clone();
        let note = format!("'{effort}' is not defined for this agent; '{used}' was used.");
        return (used, Some(note));
    };
    let rank = |effort: &str| EFFORTS.iter().position(|name| *name == effort);
    let Some(wanted) = rank(effort) else {
        let note = format!("'{effort}' is not a known level; '{highest}' was used.");
        return ((*highest).into(), Some(note));
    };
    let lower = ordered.iter().rev().find(|name| rank(name) < Some(wanted));
    let used = lower.unwrap_or(&ordered[0]);
    let note = format!(
        "'{effort}' is not available for this agent (accepted: {}); '{used}' was used.",
        ordered.join(", ")
    );
    ((*used).into(), Some(note))
}

/// The agent a request names or means, or why there is none.
fn pick_agent(cfg: &Config, agent: &str, model: &str) -> Result<String, Resolution> {
    if !agent.is_empty() {
        let same = |name: &&String| *name == agent;
        let alike = |name: &&String| normalize(name) == normalize(agent);
        let names = || cfg.agents.keys();
        let Some(name) = names().find(same).or_else(|| names().find(alike)) else {
            let error = format!(
                "'{agent}' is not defined. Available agents: {}",
                enabled_names(cfg)
            );
            return Err(Resolution::refused(agent, error));
        };
        if !cfg.agents[name].enabled {
            let error = format!(
                "'{name}' is disabled in config.toml. Enabled: {}",
                enabled_names(cfg)
            );
            return Err(Resolution::refused(name, error));
        }
        return Ok(name.clone());
    }
    if model.is_empty() {
        return Ok(cfg.default_agent.clone());
    }
    let enabled = || cfg.agents.iter().filter(|(_, spec)| spec.enabled);
    let knows = |spec: &AgentSpec| {
        canonical(spec, model).is_some_and(|name| spec.known_models().contains(&name))
    };
    let hits: Vec<&String> = enabled()
        .filter(|(_, spec)| knows(spec))
        .map(|(name, _)| name)
        .collect();
    if let Some(first) = hits.first() {
        let default = hits.iter().find(|name| **name == &cfg.default_agent);
        return Ok((*default.unwrap_or(first)).clone());
    }
    if !enabled().any(|(_, spec)| spec.chooses()) {
        // No agent has models to choose from: the request is ignored later,
        // with a note.
        return Ok(cfg.default_agent.clone());
    }
    let menu: Vec<String> = enabled()
        .filter(|(_, spec)| !spec.models.is_empty())
        .map(|(name, spec)| format!("  {name}: {}", spec.models.join(", ")))
        .collect();
    let error = format!(
        "'{model}' is in no agent's model list.\nSelectable models:\n{}\nFor a restricted model, \
         name the agent explicitly too.",
        menu.join("\n")
    );
    Err(Resolution::refused(&cfg.default_agent, error))
}

/// The agent, the model and the effort this request means.
#[must_use]
pub fn resolve(cfg: &Config, agent: &str, model: &str, effort: &str) -> Resolution {
    let (model, effort) = (model.trim(), effort.trim());
    let name = match pick_agent(cfg, agent.trim(), model) {
        Ok(name) => name,
        Err(refused) => return refused,
    };
    let refused = |error: String| Resolution::refused(&name, error);
    let Some(spec) = cfg.agents.get(&name) else {
        let names = enabled_names(cfg);
        return refused(format!(
            "'{name}' is not defined. Available agents: {names}"
        ));
    };
    let mut notes = Vec::new();
    if !spec.chooses() {
        if !model.is_empty() || !effort.is_empty() {
            notes.push(format!(
                "model/effort selection is not configured for '{name}' (no model_args in \
                 config.toml); the request was ignored."
            ));
        }
        return Resolution {
            agent: name,
            notes,
            ..Resolution::default()
        };
    }

    let mut chosen = Some(spec.default_model.clone()).filter(|model| !model.is_empty());
    if !model.is_empty() {
        let known = canonical(spec, model).filter(|name| spec.known_models().contains(name));
        let Some(known) = known else {
            let mut error = format!(
                "'{model}' is not a valid model for {name}.\nSelectable: {}",
                list(&spec.models)
            );
            if !spec.restricted_models.is_empty() {
                let _ = write!(
                    error,
                    "\nOnly when asked for by name: {}",
                    spec.restricted_models.join(", ")
                );
            }
            return refused(error);
        };
        if spec.blocked_models.contains(&known) {
            return refused(format!(
                "'{known}' is disabled and can never be chosen (config.toml -> blocked_models). \
                 Available: {}",
                list(&spec.models)
            ));
        }
        chosen = Some(known);
    } else if let Some(model) = chosen
        .as_ref()
        .filter(|m| spec.restricted_models.contains(m))
    {
        return refused(format!(
            "Configuration error: the default model of '{name}', '{model}', is restricted. A \
             default can never be a restricted model."
        ));
    }

    let allowed = spec.efforts_for(chosen.as_deref());
    let mut level = if effort.is_empty() {
        let own = chosen
            .as_ref()
            .and_then(|model| spec.model_effort.get(model));
        let own = own
            .filter(|effort| !effort.is_empty())
            .unwrap_or(&spec.default_effort);
        Some(own.clone()).filter(|effort| !effort.is_empty())
    } else {
        Some(canonical(spec, effort).unwrap_or_else(|| normalize(effort)))
    };
    if let Some(wanted) = level.clone() {
        if allowed.is_empty() {
            // Some models take no effort flag at all.
            if !effort.is_empty() {
                notes.push(format!(
                    "'{}' does not accept --effort; the requested '{wanted}' was ignored.",
                    chosen.as_deref().unwrap_or("None")
                ));
            }
            level = None;
        } else {
            let (used, note) = clamp(&wanted, allowed);
            level = Some(used);
            notes.extend(note);
        }
    }
    if let (true, Some(model), false, None) = (
        spec.effort_required_with_model,
        &chosen,
        allowed.is_empty(),
        &level,
    ) {
        return refused(format!(
            "'{name}' needs an effort together with a model, but none could be resolved. Valid \
             levels for '{model}': {}. (The CLI fails a call without effort.)",
            allowed.join(", ")
        ));
    }
    Resolution {
        agent: name,
        model: chosen,
        effort: level,
        notes,
        error: None,
    }
}

/// The choice as the flags of the agent's own program.
#[must_use]
pub fn build_args(spec: &AgentSpec, chosen: &Resolution) -> Vec<String> {
    let fill = |args: &[String], name: &str, value: &Option<String>| -> Vec<String> {
        let Some(value) = value.as_ref().filter(|value| !value.is_empty()) else {
            return Vec::new();
        };
        args.iter().map(|arg| arg.replace(name, value)).collect()
    };
    let mut out = fill(&spec.model_args, "{model}", &chosen.model);
    out.extend(fill(&spec.effort_args, "{effort}", &chosen.effort));
    out
}

/// The lines `list_agents` shows for one agent, so a client does not have to
/// guess its models.
#[must_use]
pub fn describe_agent(spec: &AgentSpec) -> Vec<String> {
    if !spec.chooses() {
        return vec!["  - model selection: not configured (the CLI uses its own default)".into()];
    }
    let ticks = |names: &[String]| {
        let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
        names.join(", ")
    };
    let own = |model: &str| {
        spec.model_effort
            .get(model)
            .filter(|effort| !effort.is_empty())
    };
    let default = Some(&spec.default_model).filter(|model| !model.is_empty());
    let mut line = format!(
        "  - default: `{}`",
        default.map_or("(CLI default)", String::as_str)
    );
    let effort = own(&spec.default_model).unwrap_or(&spec.default_effort);
    if !effort.is_empty() {
        let _ = write!(line, " · effort `{effort}`");
    }
    let mut out = vec![line];
    if !spec.models.is_empty() {
        out.push("  - models:".into());
    }
    for model in &spec.models {
        let efforts = spec.efforts_for(Some(model));
        let efforts = if efforts.is_empty() {
            "no effort".into()
        } else {
            efforts.join(", ")
        };
        let default = own(model).map_or(String::new(), |effort| format!(" (default {effort})"));
        out.push(format!("    - `{model}` — effort: {efforts}{default}"));
    }
    if !spec.restricted_models.is_empty() {
        let names = ticks(&spec.restricted_models);
        out.push(format!("  - only when asked for by name: {names}"));
    }
    if !spec.blocked_models.is_empty() {
        out.push(format!(
            "  - blocked (never chosen): {}",
            ticks(&spec.blocked_models)
        ));
    }
    if spec.effort_required_with_model {
        out.push("  - note: this agent needs an effort whenever a model is given".into());
    }
    out
}

fn hint(cfg: &Config, names: impl Fn(&AgentSpec) -> Vec<String>) -> String {
    let enabled = cfg.agents.iter().filter(|(_, spec)| spec.enabled);
    let parts: Vec<String> = enabled
        .map(|(name, spec)| (name, names(spec)))
        .filter(|(_, names)| !names.is_empty())
        .map(|(name, names)| format!("{name}: {}", names.join(" | ")))
        .collect();
    parts.join("; ")
}

/// What `agent_run`'s `model` takes.
#[must_use]
pub fn model_hint(cfg: &Config) -> String {
    hint(cfg, |spec| spec.models.clone())
}

/// What `agent_run`'s `effort` takes.
#[must_use]
pub fn effort_hint(cfg: &Config) -> String {
    hint(cfg, agent_efforts)
}

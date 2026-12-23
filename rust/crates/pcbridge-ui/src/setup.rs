//! `pcbridge setup` as a screen: what it shows, and what each key does.
//!
//! It decides nothing about the computer. Python finds the facts, makes the
//! plan and does the work; this draws them and sends back what was chosen.

use std::collections::VecDeque;
use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::page::{Button, Page, buttons, pad};
use crate::protocol::{Facts, Finished, In, Item, Out, PathOffer, Plan};
use crate::scenery::{Bridge, FIXED_BASE, LOGO_HEIGHT, LOGO_WIDTH, NARROW, Sky, logo};
use crate::style::{
    ACCENT, ACCENT_LIGHT, BANNER, BOX, DIM, ERROR, INPUT, MUTED, OK, PANEL, RULE, RUNNING,
    SELECTION, SPINNER, TEXT, TRACK, WARNING, bold, cut, span,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Do {
    Primary,
    Back,
    Quit,
    Copy,
    Log,
    Path(bool),
    NixosCheck,
    NixosSkip,
    Tick(usize),
    Plank(usize),
}

struct Task {
    key: String,
    title: String,
    state: State,
    started: Option<Instant>,
    seconds: f64,
    live: String,
    lines: Vec<(State, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Wait,
    Run,
    Sudo,
    Ok,
    Warn,
    Fail,
}

pub struct Setup {
    facts: Facts,
    plan: Plan,
    tasks: Vec<Task>,
    log: VecDeque<String>,
    log_open: bool,
    finished: Option<Finished>,
    /// The step shown, as a place in `facts.steps`.
    at: usize,
    cursor: usize,
    scroll: u16,
    /// The cursor moved: scroll to it.
    follow: bool,
    most_scroll: u16,
    copied: bool,
    nixos: Nixos,
    path_answer: Option<bool>,
    path_result: Option<(bool, String, String)>,
    hits: Vec<(Rect, Do)>,
    born: Instant,
    entered: Instant,
    installing: Option<Instant>,
    install_seconds: u64,
    toast: Option<Instant>,
    /// Text for the terminal's clipboard, for `main` to send.
    pub clipboard: Option<String>,
    pub out: Vec<Out>,
}

#[derive(Default)]
struct Nixos {
    done: bool,
    busy: Option<Instant>,
    line: String,
    result: Option<(bool, String)>,
}

fn frames(since: Instant) -> u64 {
    (since.elapsed().as_millis() / 100) as u64
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

impl Setup {
    #[must_use]
    pub fn new(facts: Facts) -> Self {
        let now = Instant::now();
        Self {
            facts,
            plan: Plan::default(),
            tasks: Vec::new(),
            log: VecDeque::new(),
            log_open: false,
            finished: None,
            at: 0,
            cursor: 0,
            scroll: 0,
            follow: false,
            most_scroll: 0,
            copied: false,
            nixos: Nixos::default(),
            path_answer: None,
            path_result: None,
            hits: Vec::new(),
            born: now,
            entered: now,
            installing: None,
            install_seconds: 0,
            toast: None,
            clipboard: None,
            out: Vec::new(),
        }
    }

    #[must_use]
    pub fn step(&self) -> &str {
        self.facts
            .steps
            .get(self.at)
            .map_or("welcome", String::as_str)
    }

    /// Whether anything on the screen moves by itself now.
    #[must_use]
    pub fn moving(&self) -> bool {
        self.facts.motion || self.busy()
    }

    fn busy(&self) -> bool {
        self.installing.is_some() || self.nixos.busy.is_some()
    }

    fn before_install(&self) -> bool {
        matches!(self.step(), "welcome" | "parts" | "clients" | "review")
    }

    fn go(&mut self, key: &str) {
        if let Some(at) = self.facts.steps.iter().position(|step| step == key) {
            self.at = at;
            self.entered = Instant::now();
            (self.cursor, self.scroll, self.copied) = (0, 0, false);
        }
    }

    fn go_by(&mut self, by: isize) {
        if let Some(key) = self
            .at
            .checked_add_signed(by)
            .and_then(|at| self.facts.steps.get(at))
        {
            self.go(&key.clone());
        }
    }

    fn list(&mut self) -> &mut [Item] {
        match self.step() {
            "parts" => &mut self.facts.optional,
            "clients" => &mut self.facts.clients,
            _ => &mut [],
        }
    }

    fn tell_choices(&mut self) {
        let on = |items: &[Item]| {
            let ticked = items.iter().filter(|item| item.on);
            ticked.map(|item| item.key.clone()).collect()
        };
        self.out.push(Out::Choices {
            optional: on(&self.facts.optional),
            clients: on(&self.facts.clients),
        });
    }

    // -- what Python says ---------------------------------------------------

    pub fn hear(&mut self, message: In) {
        match message {
            In::Plan(plan) => self.plan = plan,
            In::Steps { steps } => {
                self.tasks = steps
                    .into_iter()
                    .map(|(key, title)| Task::new(key, title))
                    .collect();
            }
            In::Line { kind, text } => self.line(&kind, &text),
            In::Release { .. } => self.set_running(State::Sudo),
            In::Resume => self.set_running(State::Run),
            In::Finished(finished) => self.finish(*finished),
            In::Nixos {
                ok,
                text,
                by_hand,
                notes,
                undo,
            } => {
                self.nixos.busy = None;
                self.nixos.done = ok;
                self.nixos.result = Some((ok, text));
                if let Some(finished) = &mut self.finished {
                    finished.nixos_adds = false;
                    if let Some(by_hand) = by_hand {
                        finished.nixos_how = by_hand;
                    }
                    (finished.notes, finished.undo) = (notes, undo);
                }
            }
            In::Path {
                ok,
                text,
                more,
                notes,
            } => {
                self.path_result = Some((ok, text, more));
                if let Some(finished) = &mut self.finished {
                    finished.notes = notes;
                }
            }
            In::Facts(_) | In::Key { .. } | In::Click { .. } | In::Screen => {}
        }
    }

    fn running(&mut self) -> Option<&mut Task> {
        self.tasks
            .iter_mut()
            .find(|task| matches!(task.state, State::Run | State::Sudo))
    }

    fn set_running(&mut self, state: State) {
        if let Some(task) = self.running() {
            task.state = state;
        }
    }

    fn line(&mut self, kind: &str, text: &str) {
        if self.nixos.busy.is_some() {
            if kind == "out" {
                self.nixos.line = text.trim().into();
            }
            return;
        }
        let state = match kind {
            "step" => {
                let (key, title) = text.split_once('\t').unwrap_or((text, text));
                if let Some(task) = self.running() {
                    task.end();
                }
                let at = self.tasks.iter().position(|task| task.key == key);
                let at = at.unwrap_or_else(|| {
                    self.tasks.push(Task::new(key.into(), title.into()));
                    self.tasks.len() - 1
                });
                self.tasks[at].state = State::Run;
                self.tasks[at].started = Some(Instant::now());
                self.note(format!("── {title}"));
                return;
            }
            "ok" => State::Ok,
            "warn" => State::Warn,
            "fail" => State::Fail,
            _ => {
                let text = text.trim();
                if !text.is_empty() {
                    let indent = if kind == "out" { "    " } else { "" };
                    self.note(format!("{indent}{text}"));
                    if let Some(task) = self.running() {
                        task.live = text.into();
                    }
                }
                return;
            }
        };
        self.note(format!("{} {text}", state.glyph()));
        if let Some(task) = self.running() {
            task.live = text.into();
            task.lines.push((state, text.into()));
        }
    }

    fn note(&mut self, line: String) {
        self.log.push_back(line);
        if self.log.len() > 400 {
            self.log.pop_front();
        }
    }

    fn finish(&mut self, finished: Finished) {
        let error = finished.error.clone();
        if let Some(task) = self.running() {
            if !error.is_empty() {
                task.lines.push((State::Fail, error));
            }
            task.end();
        }
        self.install_seconds = self
            .installing
            .take()
            .map_or(0, |since| since.elapsed().as_secs());
        self.finished = Some(finished);
    }

    // -- keys and clicks ----------------------------------------------------

    pub fn key(&mut self, key: &str) {
        match key {
            "enter" => self.act(Do::Primary),
            "escape" => self.act(Do::Back),
            "q" | "ctrl+c" | "ctrl+q" => self.act(Do::Quit),
            "l" => self.act(Do::Log),
            "c" => self.act(Do::Copy),
            "y" | "n" => self.act(Do::Path(key == "y")),
            "s" => self.act(Do::NixosSkip),
            "space" => self.act(Do::Tick(self.cursor)),
            "up" | "k" | "down" | "j" => {
                let down = matches!(key, "down" | "j");
                let count = self.list().len();
                if count > 0 {
                    self.cursor = (self.cursor + if down { 1 } else { count - 1 }) % count;
                    self.follow = true;
                } else {
                    self.scroll_by(if down { 1 } else { -1 });
                }
            }
            "pagedown" => self.scroll_by(8),
            "pageup" => self.scroll_by(-8),
            _ => {}
        }
    }

    pub fn scroll_by(&mut self, rows: i16) {
        self.scroll = self
            .scroll
            .saturating_add_signed(rows)
            .min(self.most_scroll);
    }

    pub fn click(&mut self, x: u16, y: u16) {
        let hit = self
            .hits
            .iter()
            .find(|(area, _)| area.contains((x, y).into()));
        if let Some((_, action)) = hit {
            self.act(*action);
        }
    }

    fn act(&mut self, action: Do) {
        let step = self.step().to_owned();
        match action {
            Do::Primary => self.primary(&step),
            Do::Back => {
                if matches!(step.as_str(), "parts" | "clients" | "review") {
                    self.go_by(-1);
                }
            }
            Do::Quit => {
                if self.busy() {
                    self.toast = Some(Instant::now());
                } else {
                    let how = if self.before_install() {
                        "stopped"
                    } else {
                        "done"
                    };
                    self.out.push(Out::Exit { how });
                }
            }
            Do::Log => self.log_open ^= step == "install",
            Do::Copy => {
                let text = match step.as_str() {
                    "review" => self.plan.command.clone(),
                    "nixos" if !self.nixos.done => self.facts.snippet.clone(),
                    _ => return,
                };
                if !text.is_empty() {
                    self.clipboard = Some(text);
                    self.copied = true;
                }
            }
            Do::Path(yes) => {
                if step == "path" && self.path_answer.is_none() {
                    self.path_answer = Some(yes);
                    self.out.push(Out::Path { yes });
                }
            }
            Do::NixosCheck => {
                if step == "nixos" && !self.nixos.done && self.nixos.busy.is_none() {
                    self.out.push(Out::NixosCheck);
                }
            }
            Do::NixosSkip => {
                if step == "nixos" && !self.nixos.done && self.nixos.busy.is_none() {
                    self.nixos.done = true;
                    self.nixos.result = None;
                }
            }
            Do::Tick(at) => {
                if let Some(item) = self.list().get_mut(at) {
                    if !item.locked {
                        item.on = !item.on;
                    }
                    self.cursor = at;
                    self.tell_choices();
                }
            }
            Do::Plank(at) => {
                if self.before_install() && at < self.at {
                    self.go(&self.facts.steps[at].clone());
                }
            }
        }
    }

    fn primary(&mut self, step: &str) {
        match step {
            "welcome" | "parts" | "clients" => self.go_by(1),
            "review" if self.installing.is_none() && self.finished.is_none() => {
                self.installing = Some(Instant::now());
                self.go("install");
                self.out.push(Out::Install);
            }
            "install" => {
                let Some(finished) = &self.finished else {
                    return;
                };
                let next = if finished.nixos {
                    "nixos"
                } else if finished.path.is_some() {
                    "path"
                } else {
                    "done"
                };
                self.go(next);
            }
            "nixos" if self.nixos.busy.is_some() => {}
            "nixos" if self.nixos.done => {
                let path = self.finished.as_ref().is_some_and(|f| f.path.is_some());
                self.go(if path { "path" } else { "done" });
            }
            "nixos" if self.finished.as_ref().is_some_and(|f| f.nixos_adds) => {
                self.nixos.busy = Some(Instant::now());
                self.nixos.line.clear();
                self.out.push(Out::NixosAdd);
            }
            "nixos" => self.act(Do::NixosCheck),
            "path" if self.path_answer.is_some() => self.go("done"),
            "done" => self.out.push(Out::Exit { how: "open" }),
            _ => {}
        }
    }

    // -- drawing ------------------------------------------------------------

    fn installed(&self) -> f64 {
        if self.tasks.is_empty() {
            return 0.0;
        }
        let part = |task: &Task| match task.state {
            State::Wait => 0.0,
            State::Run | State::Sudo => 0.5,
            _ => 1.0,
        };
        self.tasks.iter().map(part).sum::<f64>() / self.tasks.len() as f64
    }

    pub fn draw(&mut self, buf: &mut Buffer) {
        let area = buf.area;
        let (wide, short) = (area.width >= NARROW, area.height < 30);
        self.hits.clear();
        if area.width < 30 || area.height < 14 {
            buf.set_line(
                0,
                0,
                &Line::from(span("Make this window larger.", MUTED)),
                area.width,
            );
            return;
        }
        let step = self.step().to_owned();
        let (name, title) = names(&step);
        let labels: Vec<&str> = self.facts.steps.iter().map(|key| names(key).0).collect();
        let head = Line::from(vec![
            bold("  pcbridge", ACCENT),
            bold(" setup", TEXT),
            span(format!("  {}", self.facts.version), DIM),
        ]);
        buf.set_line(0, 0, &head, area.width);
        let place = format!("{title} · step {} of {}  ", self.at + 1, labels.len());
        let right = area.width.saturating_sub(place.width() as u16);
        buf.set_line(right, 0, &Line::from(span(place, MUTED)), area.width);

        let done = name == "ready";
        let bridge = Bridge {
            labels: &labels,
            index: self.at,
            fill: if step == "install" {
                self.installed()
            } else {
                0.5
            },
            done: done.then(|| frames(self.entered)),
            frame: frames(self.born),
            motion: self.facts.motion,
        };
        let top = Rect::new(0, 1, area.width, 5);
        for (at, plank) in bridge.draw(buf, top).into_iter().enumerate() {
            self.hits.push((plank, Do::Plank(at)));
        }
        let rule = Line::from(span("─".repeat(area.width.into()), RULE));
        buf.set_line(0, 6, &rule, area.width);

        let gutter = if wide { 4 } else { 2 };
        let button_row = area.bottom() - if short { 2 } else { 3 };
        let first = if short { 7 } else { 8 };
        let body = Rect::new(gutter, first, area.width - 2 * gutter, button_row - first);
        let mut page = Page::new(body.width);
        let row = self.page(&step, &mut page, wide);
        if std::mem::take(&mut self.follow) {
            self.scroll = page.follow(self.scroll, body.height);
        }
        let (most, hits) = page.show(buf, body, self.scroll);
        self.most_scroll = most;
        self.scroll = self.scroll.min(most);
        self.hits.extend(hits);
        self.hits.extend(buttons(buf, gutter, button_row, &row));

        let progress = if step == "install" {
            self.installed()
        } else {
            0.0
        };
        let last = (labels.len() - 1).max(1) as f64;
        let sky = Sky {
            base: self.facts.base.unwrap_or(FIXED_BASE),
            level: if done {
                1.01
            } else {
                0.28 + 0.72 * (self.at as f64 + progress) / last
            },
            bright: done,
            motion: self.facts.motion,
            seconds: self.born.elapsed().as_secs_f64(),
        };
        bridge.shooting_star(buf, top);
        sky.draw(buf, Rect::new(0, 1, area.width, 1), 0.05);
        self.stars_below(buf, body, button_row, &sky);
        self.keys(buf, &step, wide);
    }

    /// Stars only below the last line of text and in the gutters, so that no
    /// sentence has one inside.
    #[allow(clippy::unused_self)]
    fn stars_below(&self, buf: &mut Buffer, body: Rect, button_row: u16, sky: &Sky) {
        let used = (body.top()..button_row)
            .rev()
            .find(|y| (body.left()..body.right()).any(|x| buf[(x, *y)].symbol() != " "))
            .map_or(body.top(), |y| y + 2);
        let width = buf.area.width;
        let height = button_row.saturating_sub(used);
        sky.draw(buf, Rect::new(0, used, width, height), 0.03);
        let above = used.min(button_row) - 7;
        for x in [0, width - body.left() + 1] {
            sky.draw(buf, Rect::new(x, 7, body.left() - 1, above), 0.03);
        }
    }

    fn keys(&self, buf: &mut Buffer, step: &str, wide: bool) {
        let y = buf.area.bottom() - 1;
        let row = Rect::new(0, y, buf.area.width, 1);
        buf.set_style(row, Style::new().bg(PANEL));
        if self
            .toast
            .is_some_and(|since| since.elapsed().as_secs() < 4)
        {
            let text = " Setup is still running; it stops by itself when the steps are done.";
            buf.set_line(0, y, &Line::from(span(text, WARNING)), row.width);
            return;
        }
        let list = !match step {
            "parts" => &self.facts.optional,
            _ => &self.facts.clients,
        }
        .is_empty();
        let adds = self.finished.as_ref().is_some_and(|f| f.nixos_adds);
        let log = if self.log_open {
            "hide the output"
        } else {
            "show the output"
        };
        let mut keys: Vec<(&str, &str)> = match step {
            "welcome" => vec![("⏎", "start"), ("q", "quit")],
            "parts" | "clients" if list => {
                vec![
                    ("↑↓", "move"),
                    ("space", "tick"),
                    ("⏎", "next"),
                    ("esc", "back"),
                ]
            }
            "parts" | "clients" => vec![("⏎", "next"), ("esc", "back")],
            "review" if self.plan.command.is_empty() => vec![("⏎", "install"), ("esc", "back")],
            "review" => vec![("⏎", "install"), ("c", "copy the command"), ("esc", "back")],
            "install" if self.finished.is_some() => vec![("l", log), ("⏎", "continue")],
            "install" => vec![("l", log)],
            "nixos" if self.nixos.done => vec![("⏎", "continue")],
            "nixos" if self.nixos.busy.is_some() => vec![],
            "nixos" => vec![
                ("⏎", if adds { "add the lines" } else { "check" }),
                ("c", "copy the lines"),
                ("s", "skip"),
            ],
            "path" if self.path_answer.is_none() => vec![("y", "add the line"), ("n", "leave it")],
            "path" => vec![("⏎", "continue")],
            _ => vec![("⏎", "open pcbridge"), ("q", "exit")],
        };
        if self.most_scroll > 0 {
            keys.push(("pgdn", "more"));
        }
        let mut line = Line::from(Span::raw(" "));
        for (key, label) in keys {
            line.spans.push(bold(key, ACCENT));
            line.spans.push(span(format!(" {label}   "), MUTED));
        }
        buf.set_line(0, y, &line, row.width);
        if wide {
            let text = "the mouse works too";
            buf.set_line(row.width - 21, y, &Line::from(span(text, DIM)), 19);
        }
    }

    /// Fills the page of a step and returns its buttons.
    fn page(&self, step: &str, page: &mut Page<Do>, wide: bool) -> Vec<Button<Do>> {
        let button = |label, key, action, primary| Button {
            label,
            key,
            action,
            primary,
        };
        match step {
            "welcome" => {
                self.welcome(page, wide);
                vec![
                    button("Start", "⏎", Do::Primary, true),
                    button("Quit", "q", Do::Quit, false),
                ]
            }
            "parts" | "clients" | "review" => {
                match step {
                    "parts" => self.parts(page, wide),
                    "clients" => self.clients(page),
                    _ => self.review(page, wide),
                }
                let next = if step == "review" { "Install" } else { "Next" };
                let mut row = vec![
                    button(next, "⏎", Do::Primary, true),
                    button("Back", "esc", Do::Back, false),
                ];
                if step == "review" && !self.plan.command.is_empty() {
                    let label = if self.copied {
                        "✓ Copied"
                    } else {
                        "Copy the command"
                    };
                    row.push(button(label, "c", Do::Copy, false));
                }
                row
            }
            "install" => {
                self.install(page);
                let log = if self.log_open {
                    "Hide the output"
                } else {
                    "Show the output"
                };
                let mut row = vec![button(log, "l", Do::Log, false)];
                if self.finished.is_some() {
                    row.push(button("Continue", "⏎", Do::Primary, true));
                }
                row
            }
            "nixos" => {
                let adds = self.finished.as_ref().is_some_and(|f| f.nixos_adds);
                self.nixos_page(page);
                if self.nixos.done {
                    return vec![button("Continue", "⏎", Do::Primary, true)];
                }
                if self.nixos.busy.is_some() {
                    return Vec::new();
                }
                let mut row = Vec::new();
                if adds {
                    row.push(button("Add them for me", "⏎", Do::Primary, true));
                }
                row.push(button(
                    "I ran it: check",
                    if adds { "" } else { "⏎" },
                    Do::NixosCheck,
                    !adds,
                ));
                let label = if self.copied {
                    "✓ Copied"
                } else {
                    "Copy the lines"
                };
                row.push(button(label, "c", Do::Copy, false));
                row.push(button("Skip", "s", Do::NixosSkip, false));
                row
            }
            "path" => {
                if let Some(offer) = self.finished.as_ref().and_then(|f| f.path.as_ref()) {
                    self.path(page, offer);
                }
                if self.path_answer.is_some() {
                    return vec![button("Continue", "⏎", Do::Primary, true)];
                }
                vec![
                    button("Add the line", "y", Do::Path(true), true),
                    button("Leave my files alone", "n", Do::Path(false), false),
                ]
            }
            _ => {
                self.done(page, wide);
                vec![
                    button("Open pcbridge", "⏎", Do::Primary, true),
                    button("Exit", "q", Do::Quit, false),
                ]
            }
        }
    }

    fn spinner(&self) -> &'static str {
        SPINNER[(frames(self.born) % 10) as usize]
    }

    fn welcome(&self, page: &mut Page<Do>, wide: bool) {
        let (motion, base) = (self.facts.motion, self.facts.base);
        let millis = self.entered.elapsed().as_millis() as usize;
        let reveal = if motion {
            millis * 60 / 1000
        } else {
            usize::MAX
        };
        let shown = millis / 100;
        page.columns(
            if wide { LOGO_WIDTH + 2 } else { 0 },
            !wide,
            |page| {
                if wide {
                    page.draw(LOGO_HEIGHT, |buf, x, y| logo(buf, x, y, base, reveal));
                }
                page.text(span(
                    "Lets your coding agents use this computer: terminals, files, background jobs and, \
                     when you allow it, the desktop.",
                    TEXT,
                ));
                page.text(vec![
                    span("About a minute. Nothing on this computer changes before you press ", MUTED),
                    span("Install", ACCENT_LIGHT),
                    span(".", MUTED),
                ]);
            },
            |page| {
                page.gap();
                page.text(bold("Looking at this computer", MUTED));
                for (i, (key, value, good)) in self.facts.probes.iter().enumerate() {
                    let start = 4 + i * 5;
                    if motion && shown < start {
                        break;
                    }
                    let name = span(pad(key, 9), MUTED);
                    if motion && shown < start + 4 {
                        let spin = span(format!("{} ", self.spinner()), ACCENT);
                        page.text(vec![spin, name, span("checking…", MUTED)]);
                        continue;
                    }
                    let mark = if *good { span("✓ ", OK) } else { span("▲ ", WARNING) };
                    page.text(vec![mark, name, span(value.clone(), TEXT)]);
                }
            },
        );
    }

    fn parts(&self, page: &mut Page<Do>, wide: bool) {
        page.text(bold("Choose what to install", TEXT));
        page.text(vec![
            span(
                "Click a row, or move with ↑↓ and tick with space. You can run ",
                MUTED,
            ),
            span("pcbridge setup", ACCENT_LIGHT),
            span(" again later.", MUTED),
        ]);
        page.gap();
        page.text(bold("Needed · always installed", MUTED));
        for (name, what, how) in &self.facts.needed {
            let mut line = vec![
                span("  ◆  ", DIM),
                span(pad(name, 24), TEXT),
                span(
                    cut(what, usize::from(page.width()).saturating_sub(29)),
                    MUTED,
                ),
            ];
            if wide && !how.is_empty() {
                line.push(span(format!("  · {how}"), DIM));
            }
            page.single(line, None);
        }
        page.gap();
        page.text(bold("Optional", MUTED));
        if self.facts.optional.is_empty() {
            page.text(span(
                "  ○  Nothing optional on this computer: OCR reads the screen, and desktop control is \
                 not available here.",
                MUTED,
            ));
        }
        self.checklist(page, &self.facts.optional);
        page.gap();
        page.text(span(self.plan.note.clone(), MUTED));
    }

    fn checklist(&self, page: &mut Page<Do>, items: &[Item]) {
        let width = usize::from(page.width());
        for (at, item) in items.iter().enumerate() {
            let (from, here) = (page.y, at == self.cursor);
            let back = here.then_some(SELECTION);
            let mut line = vec![span(if here { "❯ " } else { "  " }, ACCENT)];
            line.extend(match (item.locked, item.on) {
                (true, _) => vec![span("[◆]", DIM)],
                (_, true) => vec![span("[", OK), bold("✓", OK), span("]", OK)],
                _ => vec![span("[ ]", MUTED)],
            });
            line.push(if item.locked {
                span(format!(" {}", item.title), MUTED)
            } else {
                bold(format!(" {}", item.title), TEXT)
            });
            let used: usize = line.iter().map(Span::width).sum();
            let tag = if item.tag.is_empty() {
                String::new()
            } else {
                format!(" {} ", item.tag)
            };
            let room = width.saturating_sub(used + tag.width() + 4);
            if !item.desc.is_empty() && item.desc.width() <= room {
                line.push(span(
                    format!("  {}", item.desc),
                    if item.sub.is_empty() { DIM } else { MUTED },
                ));
            }
            if !tag.is_empty() {
                let used: usize = line.iter().map(Span::width).sum();
                line.push(Span::raw(
                    " ".repeat(width.saturating_sub(used + tag.width()).max(2)),
                ));
                line.push(if item.tag == "Recommended" {
                    let style = Style::new().fg(BOX).bg(OK).add_modifier(Modifier::BOLD);
                    Span::styled(tag, style)
                } else {
                    span(tag, MUTED)
                });
            }
            page.single(line, back);
            if !item.sub.is_empty() {
                page.single(span(format!("      {}", item.sub), DIM), back);
            }
            page.click(from, Do::Tick(at));
            if here {
                page.cursor = Some((from, page.y));
            }
        }
    }

    fn clients(&self, page: &mut Page<Do>) {
        page.text(bold("Connect your coding agents", TEXT));
        page.text(span(
            "pcbridge adds itself to each ticked client's MCP settings; the file is backed up first. \
             Unticked clients are left as they are.",
            MUTED,
        ));
        page.gap();
        page.text(bold("Found on this computer", MUTED));
        if self.facts.clients.is_empty() {
            page.text(span(
                "  ○  No MCP client found. Install one, then run pcbridge connect NAME.",
                MUTED,
            ));
        }
        self.checklist(page, &self.facts.clients);
        page.gap();
        page.text(bold("Not found", MUTED));
        let missing: Vec<String> = self
            .facts
            .missing
            .iter()
            .map(|name| format!("· {name}"))
            .collect();
        let missing = if missing.is_empty() {
            "· none".into()
        } else {
            missing.join("   ")
        };
        page.text(span(format!("  {missing}"), DIM));
        page.gap();
        let ticked: Vec<&str> = self
            .facts
            .clients
            .iter()
            .filter(|item| item.on)
            .map(|item| item.title.trim())
            .collect();
        page.text(if ticked.is_empty() {
            span(
                "▲ Nothing ticked: pcbridge runs, but no agent sees it until you connect one \
                 (pcbridge connect NAME).",
                WARNING,
            )
        } else {
            span(
                format!("{} ticked: {}.", ticked.len(), ticked.join(", ")),
                MUTED,
            )
        });
        page.text(vec![
            span(
                "claude.ai and your phone connect later, through remote access: ",
                MUTED,
            ),
            span("pcbridge", ACCENT_LIGHT),
            span(" → Connections.", MUTED),
        ]);
    }

    fn review(&self, page: &mut Page<Do>, wide: bool) {
        page.text(bold("Ready to install", TEXT));
        page.text(span(
            "This is everything setup will do. Nothing has changed yet.",
            MUTED,
        ));
        page.gap();
        for (at, (text, meta)) in self.plan.items.iter().enumerate() {
            let number = span(format!("{:>3}  ", at + 1), ACCENT_LIGHT);
            if wide && !meta.is_empty() && text.width() < 46 {
                page.text(vec![
                    number,
                    span(pad(text, 46), TEXT),
                    span(meta.clone(), MUTED),
                ]);
            } else {
                page.text(vec![number, span(text.clone(), TEXT)]);
                if wide && !meta.is_empty() {
                    page.text(span(format!("     {meta}"), MUTED));
                }
            }
        }
        if !self.plan.command.is_empty() {
            page.gap();
            let line = vec![span("$ ", DIM), span(self.plan.command.clone(), BANNER)];
            page.boxed(&[line.into()], BOX);
        }
        page.gap();
        for note in &self.plan.notes {
            page.text(vec![span("◇  ", ACCENT), span(note.clone(), MUTED)]);
        }
    }

    fn install(&self, page: &mut Page<Do>) {
        let trouble = self
            .tasks
            .iter()
            .filter(|task| matches!(task.state, State::Warn | State::Fail))
            .count();
        let (title, end) = match &self.finished {
            None => ("Installing", None),
            Some(done) if !done.error.is_empty() => (
                "Setup stopped",
                Some(span(format!("✕  Setup stopped: {}", done.error), ERROR)),
            ),
            Some(done) if !done.ready => (
                "Installed, with a problem",
                Some(span(
                    "▲  Installed, but the readiness check failed; the last screen says what to do.",
                    WARNING,
                )),
            ),
            Some(_) if trouble > 0 => {
                let steps = if trouble == 1 {
                    "step needs"
                } else {
                    "steps need"
                };
                let text = format!(
                    "▲  Installed; {trouble} {steps} attention (listed on the last screen)."
                );
                ("Installed", Some(span(text, WARNING)))
            }
            Some(_) => ("Installed", Some(span("✓  Everything is installed.", OK))),
        };
        let seconds = self
            .installing
            .map_or(self.install_seconds, |since| since.elapsed().as_secs());
        let time = clock(seconds);
        let room = usize::from(page.width()).saturating_sub(time.width());
        page.single(vec![bold(pad(title, room), TEXT), span(time, MUTED)], None);
        page.text(vec![
            span("Every step shows here as it runs. Press ", MUTED),
            span("l", ACCENT_LIGHT),
            span(" for the full output.", MUTED),
        ]);
        page.gap();
        let frame = frames(self.born);
        for task in &self.tasks {
            let back = matches!(task.state, State::Run | State::Sudo).then_some(RUNNING);
            page.single(task.row(page.width().into(), frame), back);
        }
        if self.log_open {
            page.gap();
            let last = self.log.len().saturating_sub(9);
            let mut lines: Vec<Line<'static>> = self
                .log
                .iter()
                .skip(last)
                .map(|line| Line::from(span(cut(line, usize::from(page.width()) - 2), DIM)))
                .collect();
            if lines.is_empty() {
                lines.push(span("nothing yet", DIM).into());
            }
            page.boxed(&lines, BOX);
        }
        if let Some(end) = end {
            page.gap();
            page.text(end);
        }
    }

    fn nixos_page(&self, page: &mut Page<Do>) {
        page.text(bold(
            "One more thing for NixOS: the keyboard and pointer",
            TEXT,
        ));
        page.text(vec![
            span(
                "Desktop control types and clicks through /dev/uinput, which only ",
                MUTED,
            ),
            span(self.facts.configuration.clone(), TEXT),
            span(" can give. These lines do it:", MUTED),
        ]);
        page.gap();
        let lines: Vec<Line<'static>> = self
            .facts
            .snippet
            .lines()
            .map(|line| Line::from(span(line.to_owned(), BANNER)))
            .collect();
        page.boxed(&lines, BOX);
        let how = self.finished.as_ref().map_or("", |f| f.nixos_how.as_str());
        if !how.is_empty() && !self.nixos.done {
            page.gap();
            page.text(span(how.to_owned(), MUTED));
        }
        page.gap();
        if let Some(since) = self.nixos.busy {
            let time = clock(since.elapsed().as_secs());
            page.text(vec![
                span(format!("{}  ", self.spinner()), ACCENT),
                span(format!("Rebuilding NixOS  {time}"), TEXT),
            ]);
            let line = cut(&self.nixos.line, usize::from(page.width()) - 3);
            page.single(span(format!("   {line}"), DIM), None);
        } else if let Some((ok, text)) = &self.nixos.result {
            let (mark, end) = if *ok {
                (span("✓  ", OK), ": keyboard and pointer control can work.")
            } else {
                (span("✕  ", ERROR), ".")
            };
            page.text(vec![mark, span(format!("{}{end}", sentence(text)), TEXT)]);
        } else if self.nixos.done {
            page.text(vec![
                span("○  ", DIM),
                span(
                    "Skipped. Keyboard and pointer control do not work until the lines are in; \
                     `pcbridge doctor` shows them again.",
                    TEXT,
                ),
            ]);
        }
    }

    fn path(&self, page: &mut Page<Do>, offer: &PathOffer) {
        page.text(vec![
            bold("One more thing: make ", TEXT),
            bold("pcbridge", ACCENT_LIGHT),
            bold(" a command you can type", TEXT),
        ]);
        page.text(vec![
            span(format!("On {} ", offer.system), MUTED),
            span(offer.folder.clone(), TEXT),
            span(" is not on PATH, so typing ", MUTED),
            span("pcbridge", TEXT),
            span(" in a new terminal finds nothing.", MUTED),
        ]);
        page.text(vec![
            span("Setup can add one line to ", MUTED),
            span(offer.file.clone(), TEXT),
            span(
                format!(", the file of your login shell ({}):", offer.shell),
                MUTED,
            ),
        ]);
        page.gap();
        let line = vec![
            span(offer.line.clone(), BANNER),
            span(format!("   {}", offer.mark), DIM),
        ];
        page.boxed(&[line.into()], BOX);
        page.text(span(
            "The file is backed up first and listed in ROLLBACK.md, so it can be undone.",
            DIM,
        ));
        page.gap();
        if self.path_answer == Some(false) {
            page.text(vec![span("○  ", DIM), span("Nothing was changed.", TEXT)]);
            page.text(span(
                format!(
                    "To do it yourself later, add the line above to {}. Until then, run {}/pcbridge.",
                    offer.file, offer.folder
                ),
                MUTED,
            ));
        } else if let Some((ok, text, more)) = &self.path_result {
            let mark = if *ok {
                span("✓  ", OK)
            } else {
                span("✕  ", ERROR)
            };
            page.text(vec![mark, span(sentence(text), TEXT)]);
            page.text(span(more.clone(), MUTED));
        }
    }

    fn done(&self, page: &mut Page<Do>, wide: bool) {
        let Some(outcome) = &self.finished else {
            return;
        };
        let since = frames(self.entered);
        let crossing =
            Bridge::crossing(self.facts.steps.len(), page.width() + 8, self.facts.motion);
        page.text(if !outcome.error.is_empty() {
            Line::from(bold("✕  Setup stopped before the end", ERROR))
        } else if !outcome.ready {
            bold(
                "▲  pcbridge is installed, but the readiness check failed",
                WARNING,
            )
            .into()
        } else {
            let colors = [ACCENT_LIGHT, WARNING, OK, ACCENT];
            let shift = if self.facts.motion {
                (since / 3) as usize
            } else {
                0
            };
            let star = |text: &'static str, at: usize| span(text, colors[(shift + at) % 4]);
            Line::from(vec![
                star("✦ ", 0),
                bold("pcbridge is ready", OK),
                star(" ✧", 1),
                star(" ·", 2),
                star(" ✦", 3),
            ])
        });
        page.text(span(
            "It runs in the background and starts at login. This window can close.",
            MUTED,
        ));
        page.gap();
        page.columns(
            if wide { 46 } else { 0 },
            !wide,
            |page| {
                page.text(bold("Connected", MUTED));
                for (at, (name, status)) in outcome.clients.iter().enumerate() {
                    let name = pad(name, 22);
                    if self.facts.motion && since < crossing + 3 + at as u64 * 5 {
                        let spin = span(format!("{}  ", self.spinner()), ACCENT);
                        page.single(
                            vec![spin, span(name, TEXT), span("connecting…", MUTED)],
                            None,
                        );
                        continue;
                    }
                    page.single(
                        match status.as_str() {
                            "ok" => vec![span("✓  ", OK), span(name, TEXT), span("connected", OK)],
                            "skip" => vec![
                                span("○  ", DIM),
                                span(name, MUTED),
                                span("not installed", DIM),
                            ],
                            _ => vec![
                                span("▲  ", WARNING),
                                span(name, TEXT),
                                span("not changed", WARNING),
                            ],
                        },
                        None,
                    );
                }
                page.text(if outcome.clients.is_empty() {
                    vec![
                        span("○  ", DIM),
                        span("none yet: ", MUTED),
                        span("pcbridge connect NAME", ACCENT_LIGHT),
                    ]
                } else {
                    vec![span(
                        "A client that was already open sees pcbridge after you restart it.",
                        DIM,
                    )]
                });
            },
            |page| self.next_steps(page, outcome),
        );
    }

    fn next_steps(&self, page: &mut Page<Do>, outcome: &Finished) {
        page.text(bold("Next", MUTED));
        let mut step = |before: &str, code: &str, after: &str| {
            let mut line = vec![span("›  ", ACCENT), span(before.to_owned(), TEXT)];
            if !code.is_empty() {
                let style = Style::new().fg(ACCENT_LIGHT).bg(INPUT);
                line.push(Span::raw(" "));
                line.push(Span::styled(code.to_owned(), style));
                line.push(span(format!(" {after}"), TEXT));
            }
            page.text(line);
        };
        step("Type", "pcbridge", "to check and change anything.");
        match outcome.desktop {
            Some(true) => step(
                "Desktop control is on. Turn it off in",
                "pcbridge",
                "→ Settings.",
            ),
            Some(false) => step(
                "Desktop control is off. Turn it on in",
                "pcbridge",
                "→ Settings.",
            ),
            None => {}
        }
        step(
            "Remote access for claude.ai and your phone:",
            "pcbridge",
            "→ Connections.",
        );
        if !outcome.ready {
            step("See what is missing:", "pcbridge doctor", "");
        }
        if self.path_answer == Some(true) {
            step(
                "Open a new terminal first, so the PATH change applies.",
                "",
                "",
            );
        }
        if !outcome.error.is_empty() || !outcome.notes.is_empty() {
            page.gap();
        }
        if !outcome.error.is_empty() {
            let text = "Run pcbridge setup again; pcbridge doctor shows what is missing.";
            page.text(vec![span("▲  ", WARNING), span(text, TEXT)]);
        }
        for note in &outcome.notes {
            page.text(vec![span("▲  ", WARNING), span(note.clone(), TEXT)]);
        }
        if !outcome.undo.is_empty() {
            page.gap();
            page.text(span(format!("◇  Undo: {}", outcome.undo), DIM));
        }
    }
}

/// A step's name under its plank, and its title.
fn names(step: &str) -> (&'static str, &'static str) {
    match step {
        "welcome" => ("hello", "Welcome"),
        "parts" => ("parts", "Components"),
        "clients" => ("clients", "Clients"),
        "review" => ("review", "Review"),
        "install" => ("install", "Installing"),
        "nixos" => ("nixos", "configuration.nix"),
        "path" => ("path", "Shell PATH"),
        _ => ("ready", "Ready"),
    }
}

impl State {
    const fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "✓",
            Self::Warn => "▲",
            Self::Fail => "✕",
            Self::Sudo => "◇",
            Self::Run | Self::Wait => "○",
        }
    }
}

impl Task {
    fn new(key: String, title: String) -> Self {
        Self {
            key,
            title,
            state: State::Wait,
            started: None,
            seconds: 0.0,
            live: String::new(),
            lines: Vec::new(),
        }
    }

    fn end(&mut self) {
        let has = |state| self.lines.iter().any(|(kind, _)| *kind == state);
        self.state = if has(State::Fail) {
            State::Fail
        } else if has(State::Warn) {
            State::Warn
        } else {
            State::Ok
        };
        self.seconds = self.started.map_or(0.0, |at| at.elapsed().as_secs_f64());
        let of = |state| {
            self.lines
                .iter()
                .rev()
                .find(move |(kind, _)| *kind == state)
        };
        self.live = if self.key == "clients" && self.state == State::Ok {
            // A client that is not installed, and "none chosen", are ok lines
            // too, not connections.
            let done = |text: &str| {
                text.split_once(": ")
                    .is_some_and(|(_, how)| how != "client not installed")
            };
            match self.lines.iter().filter(|(_, text)| done(text)).count() {
                0 => "none connected".into(),
                n => format!("{n} connected"),
            }
        } else {
            of(self.state)
                .or(self.lines.last())
                .map_or_else(|| "done".into(), |(_, text)| text.clone())
        };
    }

    /// State, name, a bar, the time and what it did last.
    fn row(&self, width: usize, frame: u64) -> Line<'static> {
        let (bar, name) = if width >= 86 { (24, 23) } else { (10, 22) };
        let active = matches!(self.state, State::Run | State::Sudo);
        let color = match self.state {
            State::Wait => DIM,
            State::Run => ACCENT,
            State::Ok => OK,
            State::Warn | State::Sudo => WARNING,
            State::Fail => ERROR,
        };
        let glyph = if self.state == State::Run {
            SPINNER[(frame % 10) as usize]
        } else {
            self.state.glyph()
        };
        let mut line = vec![
            span(format!(" {glyph} "), color),
            span(
                pad(&cut(&self.title, name - 1), name),
                if self.state == State::Wait {
                    MUTED
                } else {
                    TEXT
                },
            ),
        ];
        if self.state == State::Run {
            // A short light runs to and fro.
            let (light, way) = (6, bar - 6);
            let at = frame as usize % (2 * way);
            let at = if at <= way { at } else { 2 * way - at };
            line.push(span("━".repeat(at), TRACK));
            line.push(span("━".repeat(light), ACCENT));
            line.push(span("━".repeat(bar - light - at), TRACK));
        } else {
            let shade = if matches!(self.state, State::Wait | State::Sudo) {
                TRACK
            } else {
                color
            };
            line.push(span("━".repeat(bar), shade));
        }
        let seconds = match self.state {
            State::Wait => String::new(),
            _ if active => format!("{} s", self.started.map_or(0, |at| at.elapsed().as_secs())),
            _ => format!("{:.1} s", self.seconds),
        };
        line.push(span(format!("  {seconds:>6}  "), DIM));
        let (detail, shade) = match self.state {
            State::Wait => (String::new(), DIM),
            State::Sudo => ("asking for your password".into(), WARNING),
            State::Run if self.live.is_empty() => ("…".into(), MUTED),
            State::Run => (self.live.clone(), MUTED),
            State::Ok => (self.live.clone(), DIM),
            State::Warn | State::Fail => (self.live.clone(), color),
        };
        let used = 3 + name + bar + 10;
        line.push(span(cut(&detail, width.saturating_sub(used + 1)), shade));
        line.into()
    }
}

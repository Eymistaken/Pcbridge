//! `pcbridge-ui setup READ_FD WRITE_FD [--headless WIDTHxHEIGHT]`: draws
//! setup's screen on this terminal and talks to pcbridge over two pipes.

mod page;
mod protocol;
mod scenery;
mod setup;
mod style;

use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Rect;

use protocol::{In, Out};
use setup::Setup;

type Failure = Box<dyn std::error::Error>;

/// 30 frames a second; the arrow keys are read in between.
const FRAME: Duration = Duration::from_millis(33);

struct Pipe {
    from: Receiver<In>,
    to: File,
}

impl Pipe {
    fn open(read: RawFd, write: RawFd) -> Self {
        // SAFETY: pcbridge opened both for this process and names them once.
        let (from, to) = unsafe { (File::from_raw_fd(read), File::from_raw_fd(write)) };
        let (send, receive) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                match serde_json::from_str(&line) {
                    Ok(message) => {
                        if send.send(message).is_err() {
                            return;
                        }
                    }
                    Err(error) => eprintln!("pcbridge-ui: {error}"),
                }
            }
            // pcbridge is gone. The screen notices and ends, unless its
            // terminal is gone too: reading that one never returns.
            drop(send);
            std::thread::sleep(Duration::from_secs(1));
            leave();
            std::process::exit(1);
        });
        Self { from: receive, to }
    }

    fn say(&mut self, message: &Out) -> io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        self.to.write_all(&line)
    }

    /// Sends what the screen wants to say; true when it is over.
    fn flush(&mut self, setup: &mut Setup) -> io::Result<bool> {
        for message in std::mem::take(&mut setup.out) {
            self.say(&message)?;
            if matches!(message, Out::Exit { .. }) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn enter() -> io::Result<ratatui::DefaultTerminal> {
    let terminal = ratatui::try_init()?;
    execute!(io::stdout(), EnableMouseCapture)?;
    Ok(terminal)
}

fn leave() {
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
}

fn key_name(code: KeyCode, modifiers: KeyModifiers) -> String {
    match code {
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "escape".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::Char(' ') => "space".into(),
        KeyCode::Char(c) if modifiers.contains(KeyModifiers::CONTROL) => format!("ctrl+{c}"),
        KeyCode::Char(c) => c.to_string(),
        _ => String::new(),
    }
}

/// OSC 52: the terminal puts it on the clipboard.
fn copy(text: &str) -> io::Result<()> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for part in text.as_bytes().chunks(3) {
        let bits = part
            .iter()
            .fold(0_u32, |all, byte| all << 8 | u32::from(*byte))
            << (8 * (3 - part.len()));
        for digit in 0..4 {
            encoded.push(if digit <= part.len() {
                char::from(DIGITS[(bits >> (18 - 6 * digit) & 63) as usize])
            } else {
                '='
            });
        }
    }
    let mut out = io::stdout();
    write!(out, "\x1b]52;c;{encoded}\x07")?;
    out.flush()
}

fn on_terminal(pipe: &mut Pipe, setup: &mut Setup) -> Result<(), Failure> {
    let mut terminal = enter()?;
    let mut dirty = true;
    loop {
        loop {
            let message = match pipe.from.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => break,
                // Nobody is left to do the work.
                Err(TryRecvError::Disconnected) => return Err("pcbridge ended".into()),
            };
            dirty = true;
            let command = if let In::Release { command } = &message {
                Some(command.clone())
            } else {
                None
            };
            setup.hear(message);
            if let Some(command) = command {
                // Nothing here reads the keyboard until pcbridge says so: what
                // is typed now is a password, and it is sudo's.
                terminal.draw(|frame| setup.draw(frame.buffer_mut()))?;
                leave();
                println!(
                    "\npcbridge setup: sudo asks for your password to run\n\n    {command}\n\n\
                     pcbridge never sees the password; the setup screen comes back right after.\n"
                );
                pipe.say(&Out::Released)?;
                loop {
                    let message = pipe.from.recv()?;
                    let back = matches!(message, In::Resume);
                    setup.hear(message);
                    if back {
                        break;
                    }
                }
                terminal = enter()?;
            }
        }
        if dirty || setup.moving() {
            terminal.draw(|frame| setup.draw(frame.buffer_mut()))?;
            dirty = false;
        }
        if event::poll(FRAME)? {
            dirty = true;
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    setup.key(&key_name(key.code, key.modifiers));
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => setup.click(mouse.column, mouse.row),
                    MouseEventKind::ScrollDown => setup.scroll_by(2),
                    MouseEventKind::ScrollUp => setup.scroll_by(-2),
                    _ => {}
                },
                _ => {}
            }
        }
        if let Some(text) = setup.clipboard.take() {
            copy(&text)?;
        }
        if pipe.flush(setup)? {
            return Ok(());
        }
    }
}

/// The same screen without a terminal, for the tests: keys come over the pipe
/// and the screen goes back as text.
fn headless(pipe: &mut Pipe, setup: &mut Setup, size: (u16, u16)) -> Result<(), Failure> {
    let draw = |setup: &mut Setup| {
        let mut buf = Buffer::empty(Rect::new(0, 0, size.0, size.1));
        setup.draw(&mut buf);
        buf
    };
    draw(setup);
    while let Ok(message) = pipe.from.recv() {
        match message {
            In::Key { key } => setup.key(&key),
            In::Click { x, y } => setup.click(x, y),
            In::Screen => {
                let buf = draw(setup);
                let row = |y| (0..size.0).map(|x| buf[(x, y)].symbol()).collect();
                let rows = (0..size.1).map(row).collect();
                let step = setup.step().to_owned();
                pipe.say(&Out::Screen { rows, step })?;
            }
            In::Release { .. } => {
                setup.hear(message);
                pipe.say(&Out::Released)?;
            }
            message => setup.hear(message),
        }
        draw(setup);
        if pipe.flush(setup)? {
            break;
        }
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(), Failure> {
    let (Some("setup"), Some(read), Some(write)) =
        (args.first().map(String::as_str), args.get(1), args.get(2))
    else {
        return Err("usage: pcbridge-ui setup READ_FD WRITE_FD [--headless WIDTHxHEIGHT]".into());
    };
    let mut pipe = Pipe::open(read.parse()?, write.parse()?);
    let In::Facts(facts) = pipe.from.recv()? else {
        return Err("the first message is not the facts".into());
    };
    let mut setup = Setup::new(*facts);
    if args.get(3).is_some_and(|arg| arg == "--headless") {
        let size = args
            .get(4)
            .and_then(|size| size.split_once('x'))
            .ok_or("--headless WIDTHxHEIGHT")?;
        return headless(&mut pipe, &mut setup, (size.0.parse()?, size.1.parse()?));
    }
    let result = on_terminal(&mut pipe, &mut setup);
    leave();
    result
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pcbridge-ui: {error}");
            ExitCode::FAILURE
        }
    }
}

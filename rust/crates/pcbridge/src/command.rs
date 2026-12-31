//! Runs another program and waits for it, but never for longer than given.

use std::io::{self, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, PidfdFlags, pidfd_open};

use crate::seam;

/// What a program left behind.
#[derive(Clone, Debug, Default)]
pub struct Done {
    /// The exit code; a signal is its negative number.
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Done {
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.code == 0
    }

    #[must_use]
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    #[must_use]
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

#[must_use]
pub fn code_of(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(1))
}

/// Waits for `child`; none when it still runs after `timeout`.
pub fn wait(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    if let Some(status) = child.try_wait()? {
        return Ok(Some(status));
    }
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let pid = pid.ok_or_else(|| io::Error::other("the process has no id"))?;
    let handle = pidfd_open(pid, PidfdFlags::empty())?;
    let end = Instant::now() + timeout;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let left = Timespec::try_from(left).unwrap_or(Timespec {
            tv_sec: i64::MAX,
            tv_nsec: 0,
        });
        match poll(&mut [PollFd::new(&handle, PollFlags::IN)], Some(&left)) {
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(0) => return Ok(None),
            Ok(_) => return child.wait().map(Some),
        }
    }
}

fn read_all(source: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut data = Vec::new();
        if let Some(mut source) = source {
            let _ = source.read_to_end(&mut data);
        }
        let _ = send.send(data);
    });
    receive
}

/// What a test says that the program did.
fn replaced(
    command: &Command,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Option<io::Result<Done>> {
    let words = [command.get_program()]
        .into_iter()
        .chain(command.get_args());
    let words: Vec<_> = words.map(|word| word.to_string_lossy()).collect();
    let answer: Result<(i32, String, String), _> = seam::replaced(
        "command.run",
        (
            words,
            timeout.as_secs_f64(),
            input.map(String::from_utf8_lossy),
        ),
    )?;
    Some(
        answer
            .map_err(|raised| match raised.text() {
                text if text.contains("timed out") => io::Error::new(io::ErrorKind::TimedOut, text),
                text => io::Error::new(io::ErrorKind::NotFound, text),
            })
            .map(|(code, stdout, stderr)| Done {
                code,
                stdout: stdout.into_bytes(),
                stderr: stderr.into_bytes(),
            }),
    )
}

/// Runs it with nothing to read and collects what it writes. After `timeout`
/// it is killed and the error is `TimedOut`.
pub fn run(command: &mut Command, timeout: Duration) -> io::Result<Done> {
    run_with(command, None, timeout)
}

/// `run`, with something to read.
pub fn run_with(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<Done> {
    if let Some(done) = replaced(command, input, timeout) {
        return done;
    }
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let end = Instant::now() + timeout;
    if let (Some(input), Some(mut stdin)) = (input.map(<[u8]>::to_vec), child.stdin.take()) {
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let (stdout, stderr) = (read_all(child.stdout.take()), read_all(child.stderr.take()));
    let late = || io::Error::new(io::ErrorKind::TimedOut, "it did not finish in time");
    let Some(status) = wait(&mut child, timeout)? else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(late());
    };
    // Something it started may still hold the pipe.
    let left = || {
        end.saturating_duration_since(Instant::now())
            .max(Duration::from_millis(200))
    };
    Ok(Done {
        code: code_of(status),
        stdout: stdout.recv_timeout(left()).map_err(|_| late())?,
        stderr: stderr.recv_timeout(left()).map_err(|_| late())?,
    })
}

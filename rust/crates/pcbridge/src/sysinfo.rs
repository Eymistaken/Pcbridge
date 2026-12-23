//! What `system_status` says about the computer.

use std::process::Command;
use std::time::Duration;

use crate::command;
use crate::executables::which;

const LIMIT: Duration = Duration::from_secs(15);

/// Each a short text, empty when it is not known.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub host: String,
    pub uptime: String,
    pub load: String,
    pub memory: String,
    pub disks: String,
}

fn shell(text: &str) -> String {
    // LC_ALL=C: `free` prints "Bellek:" and not "Mem:" in Turkish, and a model
    // reads the words.
    let mut command = Command::new("bash");
    command.args(["-lc", text]).env("LC_ALL", "C");
    command::run(&mut command, LIMIT)
        .map_or_else(|_| String::new(), |done| done.out().trim().into())
}

#[must_use]
pub fn facts() -> Facts {
    Facts {
        host: shell("hostnamectl --static 2>/dev/null || hostname"),
        uptime: shell("uptime -p"),
        load: shell("cut -d' ' -f1-3 /proc/loadavg"),
        memory: shell("free -h | awk '/Mem:/ {print $3 \" / \" $2}'"),
        disks: shell("df -h -x tmpfs -x devtmpfs --output=target,size,used,avail,pcent | head -12"),
    }
}

/// The Nvidia card, when there is one.
#[must_use]
pub fn gpu() -> String {
    let Some(program) = which("nvidia-smi", None) else {
        return String::new();
    };
    let mut command = Command::new(program);
    command.args([
        "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
        "--format=csv,noheader",
    ]);
    command::run(&mut command, LIMIT)
        .map_or_else(|_| String::new(), |done| done.out().trim().into())
}

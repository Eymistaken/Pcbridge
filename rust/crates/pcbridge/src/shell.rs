//! Which shell runs `shell_run` and `shell_run_background`, and how.

/// `bash -lc COMMAND`, or `[shell] program` as `PROGRAM -c COMMAND`.
#[must_use]
pub fn argv(command: &str, program: &str) -> Vec<String> {
    let choice = program.trim();
    let (program, flag) = if choice.is_empty() || choice.eq_ignore_ascii_case("bash") {
        ("bash", "-lc")
    } else {
        (choice, "-c")
    };
    [program, flag, command].map(String::from).into()
}

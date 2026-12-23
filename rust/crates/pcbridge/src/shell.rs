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

/// `text` as one word of a shell command.
#[must_use]
pub fn quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_owned();
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

/// The words as one shell command.
#[must_use]
pub fn join<S: AsRef<str>>(words: &[S]) -> String {
    let words: Vec<String> = words.iter().map(|word| quote(word.as_ref())).collect();
    words.join(" ")
}

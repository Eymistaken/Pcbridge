//! Small ways to write numbers and names for a person.

/// `12,345`.
#[must_use]
pub fn grouped(number: impl Into<u64>) -> String {
    let digits = number.into().to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `1 line`, `2,000 lines`.
#[must_use]
pub fn plural(number: usize, word: &str) -> String {
    format!(
        "{} {word}{}",
        grouped(number as u64),
        if number == 1 { "" } else { "s" }
    )
}

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

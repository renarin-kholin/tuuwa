//! Noticing when the microphone picks up the loudspeakers.
//!
//! Without headphones, the microphone also hears everyone else in a call. Their
//! sentences would then show up twice, the second time as if the user said them.

use std::collections::HashSet;

/// Share of a text that has to match for it to count as an echo. Recognition of an
/// echo is rarely perfect.
const MIN_MATCH: f32 = 0.6;
/// Shorter remarks, such as "yes", are often repeated for real.
const MIN_LENGTH: usize = 6;

/// Whether `text` is a part of what was just `heard`, give or take some mistakes.
///
/// Short remarks only count if they were spoken `at_once` with what was heard.
pub fn is_echo(text: &str, heard: &str, at_once: bool) -> bool {
    let (text, heard) = (letter_pairs(text), letter_pairs(heard));
    if text.is_empty() || (text.len() < MIN_LENGTH && !at_once) {
        return false;
    }
    let matching = text.intersection(&heard).count();
    matching as f32 >= MIN_MATCH * text.len() as f32
}

fn letter_pairs(text: &str) -> HashSet<(char, char)> {
    let letters: Vec<_> = text
        .chars()
        .filter(|char| char.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    letters.windows(2).map(|pair| (pair[0], pair[1])).collect()
}

#[cfg(test)]
mod tests {
    use super::is_echo;

    #[test]
    fn misheard_echoes_are_noticed() {
        assert!(is_echo(
            "Can you send me the reports by Friday",
            "Hi everyone. Can you send me the report by Friday?",
            false
        ));
        assert!(is_echo(
            "明日の会議は何時からですか",
            "明日の会議は、何時からですか?",
            false
        ));
    }

    #[test]
    fn answers_are_not_echoes() {
        assert!(!is_echo(
            "I will do that tomorrow morning",
            "Can you send me the report by Friday?",
            true
        ));
    }

    #[test]
    fn timing_decides_about_short_remarks() {
        assert!(is_echo("Yes.", "Yes.", true));
        assert!(!is_echo("Yes.", "Yes.", false));
        assert!(!is_echo("No.", "Yes.", true));
    }
}

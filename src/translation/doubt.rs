//! Noticing translations that could easily be wrong.
//!
//! Short remarks often mean different things depending on the context. The Japanese
//! "daijoubu desu" may accept, decline or reassure. How certain the model claims to
//! be says little about whether it is right. Translating such a remark without the
//! context as well does: where both agree, there is not much to misunderstand.

use std::collections::HashSet;

/// Similarity below which two translations say different things. Unambiguous
/// remarks reached 0.48 or more in tests.
const SAME_MEANING: f32 = 0.45;
/// Longer sentences rarely depend on context for more than a detail.
const MAX_WORDS: usize = 4;
const MAX_UNSPACED_LETTERS: usize = 10;

/// Whether `text` is so short that its meaning depends on the context.
pub fn is_terse(text: &str) -> bool {
    let letters = text.chars().filter(|char| char.is_alphanumeric()).count();
    let is_unspaced = text.chars().any(crate::language::is_unspaced);
    if is_unspaced {
        letters <= MAX_UNSPACED_LETTERS
    } else {
        text.split_whitespace().count() <= MAX_WORDS
    }
}

/// Whether two translations of the same sentence are worded entirely differently.
pub fn differs(a: &str, b: &str) -> bool {
    let (a, b) = (letter_triples(a), letter_triples(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let shared = a.intersection(&b).count() * 2;
    (shared as f32) < SAME_MEANING * (a.len() + b.len()) as f32
}

fn letter_triples(text: &str) -> HashSet<Vec<char>> {
    let letters: Vec<_> = text
        .chars()
        .filter(|char| char.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    match letters.len() {
        // Two letters can be a whole remark in Chinese or Japanese.
        1..=2 => HashSet::from([letters]),
        _ => letters.windows(3).map(<[char]>::to_vec).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_readings_are_noticed() {
        assert!(differs("No, thank you.", "That's fine."));
        assert!(differs("I went home.", "I went back."));
        assert!(!differs("Sure, that's fine.", "That's fine."));
        assert!(!differs("I'm off on Tuesday.", "Tuesday is a day off."));
        assert!(!differs("", "Yes."));
    }

    #[test]
    fn only_short_remarks_are_checked() {
        assert!(is_terse("大丈夫です。"));
        assert!(is_terse("I'm good."));
        assert!(!is_terse("明日の会議は何時から始まりますか?"));
        assert!(!is_terse("Could you send me the report by Friday?"));
    }
}

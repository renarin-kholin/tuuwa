//! Finding where sentences end in recognized text.

/// Words whose trailing period does not end a sentence.
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "st", "vs", "jr", "sr", "no", "e.g", "i.e", "z.b", "sra",
    "mme",
];

/// Returns the byte offset just past each sentence in `text`, in order.
///
/// Text after the last offset is an unfinished sentence.
pub fn sentence_ends(text: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, char)) = chars.next() {
        if !is_terminator(char) {
            continue;
        }
        let mut end = start + char.len_utf8();
        // Keep runs such as "?!" and closing quotes with their sentence.
        while let Some((index, next)) =
            chars.next_if(|(_, next)| is_terminator(*next) || is_closing(*next))
        {
            end = index + next.len_utf8();
        }
        let next = text[end..].chars().next();
        let followed_by_space = next.is_none_or(char::is_whitespace);
        let ends_sentence = match char {
            '.' => followed_by_space && !ends_with_abbreviation(&text[..start]),
            '!' | '?' => followed_by_space || next.is_some_and(is_unspaced),
            '…' => followed_by_space,
            // Scripts with these marks do not separate sentences with spaces.
            _ => true,
        };
        if ends_sentence {
            ends.push(end);
        }
    }
    ends
}

fn is_terminator(char: char) -> bool {
    matches!(
        char,
        '.' | '!'
            | '?'
            | '…'
            | '。'
            | '！'
            | '？'
            | '؟'
            | '۔'
            | '।'
            | '॥'
            | '։'
            | '።'
            | '။'
            | '។'
    )
}

/// Whether a character belongs to a script that does not put spaces between
/// sentences: Chinese, Japanese, Thai, Lao, Burmese or Khmer.
fn is_unspaced(char: char) -> bool {
    matches!(char,
        '\u{3000}'..='\u{30FF}'
        | '\u{3400}'..='\u{9FFF}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{0E00}'..='\u{0EFF}'
        | '\u{1000}'..='\u{109F}'
        | '\u{1780}'..='\u{17FF}')
}

fn is_closing(char: char) -> bool {
    matches!(
        char,
        '"' | '\'' | ')' | ']' | '”' | '’' | '»' | '」' | '』' | '）'
    )
}

fn ends_with_abbreviation(text: &str) -> bool {
    let word = text
        .rsplit(|char: char| char.is_whitespace() || matches!(char, '(' | '"' | '“'))
        .next()
        .unwrap_or_default();
    let is_initial = {
        let mut chars = word.chars();
        chars.next().is_some_and(char::is_uppercase) && chars.next().is_none() && word != "I"
    };
    is_initial || ABBREVIATIONS.contains(&word.to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<&str> {
        let mut start = 0;
        let mut parts: Vec<_> = sentence_ends(text)
            .into_iter()
            .map(|end| text[std::mem::replace(&mut start, end)..end].trim())
            .collect();
        if !text[start..].trim().is_empty() {
            parts.push(text[start..].trim());
        }
        parts
    }

    #[test]
    fn splits_on_terminal_punctuation() {
        assert_eq!(
            split("Hello there. How are you?! Fine"),
            ["Hello there.", "How are you?!", "Fine"]
        );
    }

    #[test]
    fn splits_scripts_without_spaces() {
        assert_eq!(split("你好。你好吗？很好"), ["你好。", "你好吗？", "很好"]);
        assert_eq!(
            split("賛成!なんで?それはともかく……開けて!"),
            ["賛成!", "なんで?", "それはともかく……開けて!"]
        );
        assert_eq!(split("नमस्ते। आप कैसे हैं?"), ["नमस्ते।", "आप कैसे हैं?"]);
    }

    #[test]
    fn keeps_numbers_abbreviations_and_initials_together() {
        for text in [
            "It costs 3.50 today.",
            "Dr. Smith is here.",
            "George W. Bush spoke.",
            "Visit example.com now.",
        ] {
            assert_eq!(split(text), [text]);
        }
    }

    #[test]
    fn closing_quotes_stay_with_their_sentence() {
        assert_eq!(split("\"Stop.\" He left."), ["\"Stop.\"", "He left."]);
    }

    #[test]
    fn unfinished_text_has_no_end() {
        assert!(sentence_ends("and then we").is_empty());
        assert!(sentence_ends("").is_empty());
    }
}

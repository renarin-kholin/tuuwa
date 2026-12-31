//! The languages that can be recognized, and mostly also translated.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A spoken language, identified the same way across every model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    code: &'static str,
    name: &'static str,
}

impl Language {
    const fn new(code: &'static str, name: &'static str) -> Self {
        Self { code, name }
    }

    /// Looks a language up by its Whisper code, such as `en`.
    ///
    /// Returns `None` for the few languages Whisper can hear but not in this list.
    pub fn from_code(code: &str) -> Option<Self> {
        ALL.iter().copied().find(|language| language.code == code)
    }

    /// Picks the language of a POSIX locale such as `de_AT.UTF-8`.
    pub fn from_locale(locale: &str) -> Option<Self> {
        let code = locale.split(['_', '-', '.', '@']).next()?;
        match code {
            "nb" => Self::from_code("no"),
            "jv" => Self::from_code("jw"),
            code => Self::from_code(code),
        }
    }

    /// Every supported language, ordered by name.
    pub fn all() -> &'static [Self] {
        ALL
    }

    /// The Whisper language code.
    pub fn code(self) -> &'static str {
        self.code
    }

    /// The English name shown to the user.
    pub fn name(self) -> &'static str {
        self.name
    }

    /// The name the translation model knows this language by.
    ///
    /// Returns `None` for languages that can be recognized but not translated.
    pub fn translation_name(self) -> Option<&'static str> {
        match self.code {
            "bs" | "fo" | "ha" | "ln" | "mi" | "oc" | "sn" | "yo" => None,
            "kk" => Some("Cyrillic Kazakh"),
            "mn" => Some("Cyrillic Mongolian"),
            "nn" => Some("Norwegian Nynorsk"),
            "tl" => Some("Filipino"),
            _ => Some(self.name),
        }
    }
}

// Languages are stored by their code, as everything else about them may change.
impl Serialize for Language {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.code)
    }
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::from_code(&code).ok_or_else(|| de::Error::custom(format!("unknown language {code}")))
    }
}

/// Whether a character belongs to a script that does not put spaces between
/// sentences: Chinese, Japanese, Thai, Lao, Burmese or Khmer.
pub fn is_unspaced(char: char) -> bool {
    matches!(char,
        '\u{3000}'..='\u{30FF}'
        | '\u{3400}'..='\u{9FFF}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{0E00}'..='\u{0EFF}'
        | '\u{1000}'..='\u{109F}'
        | '\u{1780}'..='\u{17FF}')
}

/// Whether `text` contains words that someone who reads `language` could not read,
/// judging by the script.
///
/// People switch languages within a sentence, which recognition only gives one
/// language. This finds the clear cases: Asian scripts for readers of the Latin
/// alphabet, and mostly Latin text for readers of Japanese, Chinese or Korean.
pub fn has_foreign_words(text: &str, language: Language) -> bool {
    /// Single characters may be names or symbols.
    const MIN_ASIAN_LETTERS: usize = 2;
    let is_asian = |char: char| {
        is_unspaced(char) && char.is_alphabetic() || matches!(char, '\u{AC00}'..='\u{D7AF}')
    };
    let asian = text.chars().filter(|char| is_asian(*char)).count();
    let latin = text.chars().filter(char::is_ascii_alphabetic).count();
    match language.code {
        // Latin words are common in these languages, whole sentences are not.
        "ja" | "zh" | "yue" | "ko" => {
            asian == 0 && text.split_whitespace().count() > 2 && latin > 0
        }
        "th" | "lo" | "my" | "km" => false,
        _ => asian >= MIN_ASIAN_LETTERS,
    }
}

static ALL: &[Language] = &[
    Language::new("af", "Afrikaans"),
    Language::new("sq", "Albanian"),
    Language::new("am", "Amharic"),
    Language::new("ar", "Arabic"),
    Language::new("hy", "Armenian"),
    Language::new("as", "Assamese"),
    Language::new("az", "Azerbaijani"),
    Language::new("ba", "Bashkir"),
    Language::new("eu", "Basque"),
    Language::new("be", "Belarusian"),
    Language::new("bn", "Bengali"),
    Language::new("bs", "Bosnian"),
    Language::new("bg", "Bulgarian"),
    Language::new("my", "Burmese"),
    Language::new("yue", "Cantonese"),
    Language::new("ca", "Catalan"),
    Language::new("zh", "Chinese"),
    Language::new("hr", "Croatian"),
    Language::new("cs", "Czech"),
    Language::new("da", "Danish"),
    Language::new("nl", "Dutch"),
    Language::new("en", "English"),
    Language::new("et", "Estonian"),
    Language::new("fo", "Faroese"),
    Language::new("fi", "Finnish"),
    Language::new("fr", "French"),
    Language::new("gl", "Galician"),
    Language::new("ka", "Georgian"),
    Language::new("de", "German"),
    Language::new("el", "Greek"),
    Language::new("gu", "Gujarati"),
    Language::new("ht", "Haitian Creole"),
    Language::new("ha", "Hausa"),
    Language::new("he", "Hebrew"),
    Language::new("hi", "Hindi"),
    Language::new("hu", "Hungarian"),
    Language::new("is", "Icelandic"),
    Language::new("id", "Indonesian"),
    Language::new("it", "Italian"),
    Language::new("ja", "Japanese"),
    Language::new("jw", "Javanese"),
    Language::new("kn", "Kannada"),
    Language::new("kk", "Kazakh"),
    Language::new("km", "Khmer"),
    Language::new("ko", "Korean"),
    Language::new("lo", "Lao"),
    Language::new("lv", "Latvian"),
    Language::new("ln", "Lingala"),
    Language::new("lt", "Lithuanian"),
    Language::new("lb", "Luxembourgish"),
    Language::new("mk", "Macedonian"),
    Language::new("mg", "Malagasy"),
    Language::new("ms", "Malay"),
    Language::new("ml", "Malayalam"),
    Language::new("mt", "Maltese"),
    Language::new("mi", "Maori"),
    Language::new("mr", "Marathi"),
    Language::new("mn", "Mongolian"),
    Language::new("ne", "Nepali"),
    Language::new("no", "Norwegian"),
    Language::new("nn", "Nynorsk"),
    Language::new("oc", "Occitan"),
    Language::new("ps", "Pashto"),
    Language::new("fa", "Persian"),
    Language::new("pl", "Polish"),
    Language::new("pt", "Portuguese"),
    Language::new("pa", "Punjabi"),
    Language::new("ro", "Romanian"),
    Language::new("ru", "Russian"),
    Language::new("sa", "Sanskrit"),
    Language::new("sr", "Serbian"),
    Language::new("sn", "Shona"),
    Language::new("sd", "Sindhi"),
    Language::new("si", "Sinhala"),
    Language::new("sk", "Slovak"),
    Language::new("sl", "Slovenian"),
    Language::new("so", "Somali"),
    Language::new("es", "Spanish"),
    Language::new("su", "Sundanese"),
    Language::new("sw", "Swahili"),
    Language::new("sv", "Swedish"),
    Language::new("tl", "Tagalog"),
    Language::new("tg", "Tajik"),
    Language::new("ta", "Tamil"),
    Language::new("tt", "Tatar"),
    Language::new("te", "Telugu"),
    Language::new("th", "Thai"),
    Language::new("bo", "Tibetan"),
    Language::new("tr", "Turkish"),
    Language::new("tk", "Turkmen"),
    Language::new("uk", "Ukrainian"),
    Language::new("ur", "Urdu"),
    Language::new("uz", "Uzbek"),
    Language::new("vi", "Vietnamese"),
    Language::new("cy", "Welsh"),
    Language::new("yi", "Yiddish"),
    Language::new("yo", "Yoruba"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn codes_are_unique_and_known_to_whisper() {
        let codes: HashSet<_> = ALL.iter().map(|language| language.code).collect();
        assert_eq!(codes.len(), ALL.len());
        for language in ALL {
            assert!(
                whisper_rs::get_lang_id(language.code).is_some(),
                "whisper does not know {language:?}"
            );
        }
    }

    #[test]
    fn languages_are_sorted_for_display() {
        assert!(ALL.is_sorted_by_key(|language| language.name));
    }

    #[test]
    fn mixed_sentences_are_noticed() {
        let (en, ja) = (
            Language::from_code("en").unwrap(),
            Language::from_code("ja").unwrap(),
        );
        assert!(has_foreign_words("Let's go to the 居酒屋 tonight", en));
        assert!(!has_foreign_words("Let's go to the pub tonight", en));
        assert!(has_foreign_words("I think that is a good idea", ja));
        assert!(!has_foreign_words("そのPull Requestはmergeした?", ja));
        assert!(!has_foreign_words("OK, thanks", ja));
    }

    #[test]
    fn locales_map_to_languages() {
        let code = |locale| Language::from_locale(locale).map(Language::code);
        assert_eq!(code("de_AT.UTF-8"), Some("de"));
        assert_eq!(code("nb_NO"), Some("no"));
        assert_eq!(code("C"), None);
    }
}

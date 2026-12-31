//! The languages that both the recognizer and the translator understand.

/// A spoken language, identified the same way across every model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    code: &'static str,
    name: &'static str,
    nllb_code: &'static str,
}

impl Language {
    const fn new(code: &'static str, name: &'static str, nllb_code: &'static str) -> Self {
        Self {
            code,
            name,
            nllb_code,
        }
    }

    /// Looks a language up by its Whisper code, such as `en`.
    ///
    /// Returns `None` for the few languages Whisper can hear but NLLB cannot translate.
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

    /// The FLORES-200 code that NLLB uses as a language token.
    pub fn nllb_code(self) -> &'static str {
        self.nllb_code
    }
}

static ALL: &[Language] = &[
    Language::new("af", "Afrikaans", "afr_Latn"),
    Language::new("sq", "Albanian", "als_Latn"),
    Language::new("am", "Amharic", "amh_Ethi"),
    Language::new("ar", "Arabic", "arb_Arab"),
    Language::new("hy", "Armenian", "hye_Armn"),
    Language::new("as", "Assamese", "asm_Beng"),
    Language::new("az", "Azerbaijani", "azj_Latn"),
    Language::new("ba", "Bashkir", "bak_Cyrl"),
    Language::new("eu", "Basque", "eus_Latn"),
    Language::new("be", "Belarusian", "bel_Cyrl"),
    Language::new("bn", "Bengali", "ben_Beng"),
    Language::new("bs", "Bosnian", "bos_Latn"),
    Language::new("bg", "Bulgarian", "bul_Cyrl"),
    Language::new("my", "Burmese", "mya_Mymr"),
    Language::new("yue", "Cantonese", "yue_Hant"),
    Language::new("ca", "Catalan", "cat_Latn"),
    Language::new("zh", "Chinese", "zho_Hans"),
    Language::new("hr", "Croatian", "hrv_Latn"),
    Language::new("cs", "Czech", "ces_Latn"),
    Language::new("da", "Danish", "dan_Latn"),
    Language::new("nl", "Dutch", "nld_Latn"),
    Language::new("en", "English", "eng_Latn"),
    Language::new("et", "Estonian", "est_Latn"),
    Language::new("fo", "Faroese", "fao_Latn"),
    Language::new("fi", "Finnish", "fin_Latn"),
    Language::new("fr", "French", "fra_Latn"),
    Language::new("gl", "Galician", "glg_Latn"),
    Language::new("ka", "Georgian", "kat_Geor"),
    Language::new("de", "German", "deu_Latn"),
    Language::new("el", "Greek", "ell_Grek"),
    Language::new("gu", "Gujarati", "guj_Gujr"),
    Language::new("ht", "Haitian Creole", "hat_Latn"),
    Language::new("ha", "Hausa", "hau_Latn"),
    Language::new("he", "Hebrew", "heb_Hebr"),
    Language::new("hi", "Hindi", "hin_Deva"),
    Language::new("hu", "Hungarian", "hun_Latn"),
    Language::new("is", "Icelandic", "isl_Latn"),
    Language::new("id", "Indonesian", "ind_Latn"),
    Language::new("it", "Italian", "ita_Latn"),
    Language::new("ja", "Japanese", "jpn_Jpan"),
    Language::new("jw", "Javanese", "jav_Latn"),
    Language::new("kn", "Kannada", "kan_Knda"),
    Language::new("kk", "Kazakh", "kaz_Cyrl"),
    Language::new("km", "Khmer", "khm_Khmr"),
    Language::new("ko", "Korean", "kor_Hang"),
    Language::new("lo", "Lao", "lao_Laoo"),
    Language::new("lv", "Latvian", "lvs_Latn"),
    Language::new("ln", "Lingala", "lin_Latn"),
    Language::new("lt", "Lithuanian", "lit_Latn"),
    Language::new("lb", "Luxembourgish", "ltz_Latn"),
    Language::new("mk", "Macedonian", "mkd_Cyrl"),
    Language::new("mg", "Malagasy", "plt_Latn"),
    Language::new("ms", "Malay", "zsm_Latn"),
    Language::new("ml", "Malayalam", "mal_Mlym"),
    Language::new("mt", "Maltese", "mlt_Latn"),
    Language::new("mi", "Maori", "mri_Latn"),
    Language::new("mr", "Marathi", "mar_Deva"),
    Language::new("mn", "Mongolian", "khk_Cyrl"),
    Language::new("ne", "Nepali", "npi_Deva"),
    Language::new("no", "Norwegian", "nob_Latn"),
    Language::new("nn", "Nynorsk", "nno_Latn"),
    Language::new("oc", "Occitan", "oci_Latn"),
    Language::new("ps", "Pashto", "pbt_Arab"),
    Language::new("fa", "Persian", "pes_Arab"),
    Language::new("pl", "Polish", "pol_Latn"),
    Language::new("pt", "Portuguese", "por_Latn"),
    Language::new("pa", "Punjabi", "pan_Guru"),
    Language::new("ro", "Romanian", "ron_Latn"),
    Language::new("ru", "Russian", "rus_Cyrl"),
    Language::new("sa", "Sanskrit", "san_Deva"),
    Language::new("sr", "Serbian", "srp_Cyrl"),
    Language::new("sn", "Shona", "sna_Latn"),
    Language::new("sd", "Sindhi", "snd_Arab"),
    Language::new("si", "Sinhala", "sin_Sinh"),
    Language::new("sk", "Slovak", "slk_Latn"),
    Language::new("sl", "Slovenian", "slv_Latn"),
    Language::new("so", "Somali", "som_Latn"),
    Language::new("es", "Spanish", "spa_Latn"),
    Language::new("su", "Sundanese", "sun_Latn"),
    Language::new("sw", "Swahili", "swh_Latn"),
    Language::new("sv", "Swedish", "swe_Latn"),
    Language::new("tl", "Tagalog", "tgl_Latn"),
    Language::new("tg", "Tajik", "tgk_Cyrl"),
    Language::new("ta", "Tamil", "tam_Taml"),
    Language::new("tt", "Tatar", "tat_Cyrl"),
    Language::new("te", "Telugu", "tel_Telu"),
    Language::new("th", "Thai", "tha_Thai"),
    Language::new("bo", "Tibetan", "bod_Tibt"),
    Language::new("tr", "Turkish", "tur_Latn"),
    Language::new("tk", "Turkmen", "tuk_Latn"),
    Language::new("uk", "Ukrainian", "ukr_Cyrl"),
    Language::new("ur", "Urdu", "urd_Arab"),
    Language::new("uz", "Uzbek", "uzn_Latn"),
    Language::new("vi", "Vietnamese", "vie_Latn"),
    Language::new("cy", "Welsh", "cym_Latn"),
    Language::new("yi", "Yiddish", "ydd_Hebr"),
    Language::new("yo", "Yoruba", "yor_Latn"),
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
    fn locales_map_to_languages() {
        let code = |locale| Language::from_locale(locale).map(Language::code);
        assert_eq!(code("de_AT.UTF-8"), Some("de"));
        assert_eq!(code("nb_NO"), Some("no"));
        assert_eq!(code("C"), None);
    }
}

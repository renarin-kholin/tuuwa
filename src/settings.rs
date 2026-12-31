//! Preferences that persist between runs.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::language::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The language to translate into.
    pub target: Language,
    /// The language being spoken, or `None` to detect it.
    pub spoken: Option<Language>,
}

/// The form settings take on disk, by language code.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    target: Option<String>,
    spoken: Option<String>,
}

impl Settings {
    /// Reads the saved settings. Anything missing gets a default.
    pub fn load() -> Self {
        let stored = Self::path()
            .and_then(|path| match fs::read(&path) {
                Ok(json) => Ok(serde_json::from_slice(&json)?),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Stored::default()),
                Err(error) => Err(error.into()),
            })
            .unwrap_or_else(|error| {
                warn!("ignoring unreadable settings: {error:#}");
                Stored::default()
            });
        Self::from(stored)
    }

    pub fn save(self) -> Result<()> {
        let path = Self::path()?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let stored = Stored {
            target: Some(self.target.code().to_owned()),
            spoken: self.spoken.map(|language| language.code().to_owned()),
        };
        fs::write(path, serde_json::to_vec_pretty(&stored)?).context("could not save settings")
    }

    fn path() -> Result<PathBuf> {
        Ok(dirs::config_dir()
            .context("could not find the user's configuration directory")?
            .join("tuuwa/settings.json"))
    }
}

impl From<Stored> for Settings {
    fn from(stored: Stored) -> Self {
        let parse = |code: Option<String>| code.as_deref().and_then(Language::from_code);
        Self {
            target: parse(stored.target)
                .filter(|language| language.translation_name().is_some())
                .unwrap_or_else(system_language),
            spoken: parse(stored.spoken),
        }
    }
}

fn system_language() -> Language {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|variable| {
            std::env::var(variable)
                .ok()
                .filter(|value| !value.is_empty())
        })
        .and_then(|locale| Language::from_locale(&locale))
        .filter(|language| language.translation_name().is_some())
        .or_else(|| Language::from_code("en"))
        .expect("English is a supported language")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_languages_fall_back_to_defaults() {
        let settings = Settings::from(Stored {
            target: Some("de".into()),
            spoken: Some("klingon".into()),
        });
        assert_eq!(settings.target.code(), "de");
        assert_eq!(settings.spoken, None);
    }
}

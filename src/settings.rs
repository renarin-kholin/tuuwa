//! Preferences that persist between runs.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::language::Language;
use crate::models::ModelChoice;

pub const DEFAULT_HISTORY_WIDTH: f32 = 280.;

/// What Tuuwa is mainly used for, which decides what guidance to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// A call or meeting the user takes part in.
    #[default]
    Call,
    /// A video, stream or anything else that is only listened to.
    Playback,
    /// People in the same room.
    Room,
}

impl Purpose {
    pub const ALL: [Self; 3] = [Self::Call, Self::Playback, Self::Room];
}

/// Where the floating captions are, as a share of the size of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptionPlace {
    /// The center of the captions.
    pub x: f32,
    /// Their lower edge in the lower half of the screen, or else their upper edge.
    pub y: f32,
}

impl Default for CaptionPlace {
    fn default() -> Self {
        Self { x: 0.5, y: 0.9 }
    }
}

/// Whether to use light or dark colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    /// Whatever the desktop uses.
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TextSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// The next size, starting over after the largest.
    pub fn next(self) -> Self {
        match self {
            Self::Small => Self::Medium,
            Self::Medium => Self::Large,
            Self::Large => Self::Small,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The language to translate into.
    pub target: Language,
    /// The language being spoken, or `None` to detect it.
    pub spoken: Option<Language>,
    /// The name of the user's microphone, or `None` to leave out their voice.
    pub microphone: Option<String>,
    /// `None` until the user was asked.
    pub purpose: Option<Purpose>,
    pub shows_history: bool,
    /// The width of the list of conversations.
    pub history_width: f32,
    pub saves_conversations: bool,
    pub checks_for_updates: bool,
    /// Whether to have an entry in the application menu, and thereby an icon.
    pub shows_in_menu: bool,
    /// Whether to show how else short remarks could be meant.
    pub shows_alternatives: bool,
    pub models: ModelChoice,
    pub appearance: Appearance,
    pub text_size: TextSize,
    pub caption_place: CaptionPlace,
    pub caption_size: TextSize,
}

/// The form settings take on disk, by language code.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    target: Option<String>,
    spoken: Option<String>,
    microphone: Option<String>,
    purpose: Option<Purpose>,
    show_history: bool,
    history_width: Option<f32>,
    save_conversations: Option<bool>,
    check_for_updates: Option<bool>,
    show_in_menu: Option<bool>,
    show_alternatives: Option<bool>,
    models: ModelChoice,
    appearance: Appearance,
    text_size: TextSize,
    caption_place: CaptionPlace,
    caption_size: TextSize,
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

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let stored = Stored {
            target: Some(self.target.code().to_owned()),
            spoken: self.spoken.map(|language| language.code().to_owned()),
            microphone: self.microphone.clone(),
            purpose: self.purpose,
            show_history: self.shows_history,
            history_width: Some(self.history_width),
            save_conversations: Some(self.saves_conversations),
            check_for_updates: Some(self.checks_for_updates),
            show_in_menu: Some(self.shows_in_menu),
            show_alternatives: Some(self.shows_alternatives),
            models: self.models,
            appearance: self.appearance,
            text_size: self.text_size,
            caption_place: self.caption_place,
            caption_size: self.caption_size,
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
            microphone: stored.microphone,
            purpose: stored.purpose,
            shows_history: stored.show_history,
            history_width: stored.history_width.unwrap_or(DEFAULT_HISTORY_WIDTH),
            saves_conversations: stored.save_conversations.unwrap_or(true),
            checks_for_updates: stored.check_for_updates.unwrap_or(true),
            shows_in_menu: stored.show_in_menu.unwrap_or(true),
            shows_alternatives: stored.show_alternatives.unwrap_or(true),
            models: stored.models,
            appearance: stored.appearance,
            text_size: stored.text_size,
            caption_place: stored.caption_place,
            caption_size: stored.caption_size,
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
            ..Stored::default()
        });
        assert_eq!(settings.target.code(), "de");
        assert_eq!(settings.spoken, None);
    }

    #[test]
    fn settings_of_older_versions_are_understood() {
        let stored: Stored =
            serde_json::from_str(r#"{"target":"ja","spoken":null,"caption_position":"top"}"#)
                .unwrap();
        let settings = Settings::from(stored);
        assert_eq!(settings.target.code(), "ja");
        assert_eq!(settings.purpose, None);
        assert!(settings.saves_conversations);
    }
}

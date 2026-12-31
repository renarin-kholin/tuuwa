//! The conversation so far: who said what, and what it means.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::audio::Track;
use crate::language::{Language, has_foreign_words};
use crate::speech::{SentenceId, Speaker};
use crate::translation::{Line, Request, Subject};

/// Fewest and most sentences a translation takes into account. The window moves in
/// steps, as the translator reuses its work while the beginning stays the same.
const MIN_CONTEXT: usize = 8;
const CONTEXT_STEP: usize = 8;

/// Whether and how a piece of text can be read in the target language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Translation {
    /// The text is in the target language already.
    NotNeeded,
    /// The spoken language is unknown or not supported by the translator.
    Unavailable,
    Pending,
    Done {
        text: String,
        /// What the sentence would mean without its context, if that is something
        /// else. The translation is then more likely to be wrong.
        alternative: Option<String>,
    },
}

/// A finished sentence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    id: SentenceId,
    track: Track,
    /// `None` if it is not clear who said it.
    pub speaker: Option<Speaker>,
    pub language: Option<Language>,
    pub text: String,
    pub translation: Translation,
    /// Time since the start of the transcript.
    pub at: Duration,
}

/// The sentence being spoken right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub track: Track,
    pub language: Option<Language>,
    pub text: String,
    /// Lags behind the text, as each translation starts from the latest draft.
    pub translation: Option<String>,
}

#[derive(Debug)]
pub struct Transcript {
    target: Language,
    entries: Vec<Entry>,
    /// At most one for each track.
    drafts: Vec<Draft>,
    /// Counts drafts, so that late translations of finished ones can be told apart.
    turns: HashMap<Track, u64>,
    names: HashMap<Speaker, String>,
    /// Speakers that turned out to be someone else.
    merged: HashMap<Speaker, Speaker>,
    generation: u64,
}

/// A transcript without what only matters while the conversation goes on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTranscript {
    target: Language,
    entries: Vec<Entry>,
    names: Vec<(Speaker, String)>,
    merged: Vec<(Speaker, Speaker)>,
}

impl SavedTranscript {
    /// The first sentence, in the user's language if possible.
    pub fn preview(&self) -> &str {
        self.entries.first().map_or("", Entry::readable)
    }

    /// Everything that was said, its translations, and the names of the speakers.
    pub fn texts(&self) -> String {
        let mut texts: Vec<&str> = self.names.iter().map(|(_, name)| name.as_str()).collect();
        for entry in &self.entries {
            texts.push(&entry.text);
            if let Translation::Done { text, .. } = &entry.translation {
                texts.push(text);
            }
        }
        texts.join("\n")
    }
}

impl From<SavedTranscript> for Transcript {
    fn from(saved: SavedTranscript) -> Self {
        let mut transcript = Self::new(saved.target);
        transcript.entries = saved.entries;
        for entry in &mut transcript.entries {
            // Nobody is working on it anymore.
            if entry.translation == Translation::Pending {
                entry.translation = Translation::Unavailable;
            }
        }
        transcript.names = saved.names.into_iter().collect();
        transcript.merged = saved.merged.into_iter().collect();
        transcript
    }
}

impl Entry {
    /// The translation if there is one, or else what was said.
    pub fn readable(&self) -> &str {
        match &self.translation {
            Translation::Done { text, .. } => text,
            _ => &self.text,
        }
    }
}

impl Draft {
    /// The translation if there is one, or else what was said.
    pub fn readable(&self) -> &str {
        self.translation.as_deref().unwrap_or(&self.text)
    }
}

impl Transcript {
    pub fn to_saved(&self) -> SavedTranscript {
        let mut names: Vec<_> = self.names.clone().into_iter().collect();
        let mut merged: Vec<_> = self.merged.clone().into_iter().collect();
        names.sort_unstable();
        merged.sort_unstable();
        SavedTranscript {
            target: self.target,
            entries: self.entries.clone(),
            names,
            merged,
        }
    }

    pub fn new(target: Language) -> Self {
        Self {
            target,
            entries: Vec::new(),
            drafts: Vec::new(),
            turns: HashMap::new(),
            names: HashMap::new(),
            merged: HashMap::new(),
            generation: 0,
        }
    }

    pub fn target(&self) -> Language {
        self.target
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn drafts(&self) -> &[Draft] {
        &self.drafts
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.drafts.is_empty()
    }

    /// The number of different people heard.
    pub fn speaker_count(&self) -> usize {
        let speakers: HashSet<_> = self
            .entries
            .iter()
            .filter_map(|entry| entry.speaker)
            .map(|speaker| self.resolve(speaker))
            .collect();
        speakers.len()
    }

    /// Adds a finished sentence. The returned request, if any, will translate it.
    #[must_use]
    pub fn push(
        &mut self,
        id: SentenceId,
        track: Track,
        text: String,
        language: Option<Language>,
        speaker: Option<Speaker>,
        at: Duration,
    ) -> Option<Request> {
        let subject = Subject::Sentence(self.entries.len());
        let request = self.request(track, subject, &text, language);
        self.entries.push(Entry {
            id,
            track,
            speaker,
            language,
            translation: self.initial_translation(&text, language),
            text,
            at,
        });
        self.end_draft(track);
        request
    }

    /// Replaces the sentence being spoken on `track`. Empty text means there is none.
    #[must_use]
    pub fn set_draft(
        &mut self,
        track: Track,
        text: String,
        language: Option<Language>,
    ) -> Option<Request> {
        if text.is_empty() {
            self.end_draft(track);
            return None;
        }
        let turn = self.turns.get(&track).copied().unwrap_or_default();
        let request = self.request(track, Subject::Draft(track, turn), &text, language);
        match self.drafts.iter_mut().find(|draft| draft.track == track) {
            Some(draft) => {
                draft.text = text;
                draft.language = language;
                // Keep showing the previous translation until there is a better one.
                if request.is_none() {
                    draft.translation = None;
                }
            }
            None => self.drafts.push(Draft {
                track,
                language,
                text,
                translation: None,
            }),
        }
        request
    }

    fn end_draft(&mut self, track: Track) {
        self.drafts.retain(|draft| draft.track != track);
        *self.turns.entry(track).or_default() += 1;
    }

    /// Corrects who said a sentence. Returns whether it is part of the transcript.
    pub fn set_speaker(&mut self, id: SentenceId, speaker: Option<Speaker>) -> bool {
        // It is one of the latest sentences, so look from the end.
        let entry = self.entries.iter_mut().rev().find(|entry| entry.id == id);
        entry.map(|entry| entry.speaker = speaker).is_some()
    }

    /// Changes the language to translate to, returning what to translate again.
    #[must_use]
    pub fn set_target(&mut self, target: Language) -> Vec<Request> {
        if target == self.target {
            return Vec::new();
        }
        self.target = target;
        for draft in &mut self.drafts {
            draft.translation = None;
        }
        for index in 0..self.entries.len() {
            let entry = &self.entries[index];
            self.entries[index].translation = self.initial_translation(&entry.text, entry.language);
        }
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let subject = Subject::Sentence(index);
                self.request(entry.track, subject, &entry.text, entry.language)
            })
            .collect()
    }

    /// Stores a finished translation, unless it is outdated.
    ///
    /// Returns the row of the changed text, with drafts coming after sentences.
    pub fn translated(&mut self, request: &Request, translation: String) -> Option<usize> {
        if !self.is_current(request) {
            return None;
        }
        match request.subject {
            Subject::Sentence(position) => {
                self.entries.get_mut(position)?.translation = Translation::Done {
                    text: translation,
                    alternative: None,
                };
                Some(position)
            }
            Subject::Draft(track, turn) => {
                if self.turns.get(&track).copied().unwrap_or_default() != turn {
                    return None;
                }
                let index = self.drafts.iter().position(|draft| draft.track == track)?;
                self.drafts[index].translation = Some(translation);
                Some(self.entries.len() + index)
            }
        }
    }

    /// Marks a translation as doubtful. Returns its row, unless it is outdated.
    pub fn doubted(&mut self, request: &Request, other: String) -> Option<usize> {
        let Subject::Sentence(position) = request.subject else {
            return None;
        };
        if !self.is_current(request) {
            return None;
        }
        match &mut self.entries.get_mut(position)?.translation {
            Translation::Done { alternative, .. } => *alternative = Some(other),
            _ => return None,
        }
        Some(position)
    }

    /// Notes that a sentence cannot be translated. Returns its row.
    pub fn untranslatable(&mut self, request: &Request) -> Option<usize> {
        let Subject::Sentence(position) = request.subject else {
            return None;
        };
        if !self.is_current(request) {
            return None;
        }
        self.entries.get_mut(position)?.translation = Translation::Unavailable;
        Some(position)
    }

    fn is_current(&self, request: &Request) -> bool {
        request.generation == self.generation && request.to == self.target
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.drafts.clear();
        self.names.clear();
        self.merged.clear();
        self.generation += 1;
    }

    /// Who a speaker really is, after merging some of them.
    pub fn resolve(&self, speaker: Speaker) -> Speaker {
        let mut speaker = speaker;
        while let Some(other) = self.merged.get(&speaker) {
            speaker = *other;
        }
        speaker
    }

    /// The name given to a speaker, or a placeholder.
    pub fn speaker_name(&self, speaker: Option<Speaker>) -> String {
        let Some(speaker) = speaker.map(|speaker| self.resolve(speaker)) else {
            return "Unknown".to_owned();
        };
        match (self.names.get(&speaker), speaker) {
            (Some(name), _) => name.clone(),
            (None, Speaker::User) => "You".to_owned(),
            (None, Speaker::Other(index)) => format!("Speaker {}", index + 1),
        }
    }

    /// Names a speaker. An empty name restores the placeholder.
    ///
    /// Giving someone the name of another speaker means that they are the same.
    pub fn rename_speaker(&mut self, speaker: Speaker, name: &str) {
        let speaker = self.resolve(speaker);
        let name = name.trim();
        if name.is_empty() {
            self.names.remove(&speaker);
            return;
        }
        let namesake = self
            .entries
            .iter()
            .filter_map(|entry| entry.speaker)
            .map(|other| self.resolve(other))
            .find(|other| *other != speaker && self.speaker_name(Some(*other)) == name);
        match namesake {
            Some(other) => {
                self.merged.insert(speaker, other);
            }
            None => {
                self.names.insert(speaker, name.to_owned());
            }
        }
    }

    /// Formats the finished sentences for use outside the application.
    pub fn to_plain_text(&self) -> String {
        let mut output = String::new();
        for entry in &self.entries {
            let time = format_time(entry.at);
            let speaker = self.speaker_name(entry.speaker);
            // Writing to a string cannot fail.
            let _ = writeln!(output, "[{time}] {speaker}: {}", entry.text);
            if let Translation::Done { text, alternative } = &entry.translation {
                let _ = match alternative {
                    Some(other) => writeln!(output, "    {text} (or: {other})"),
                    None => writeln!(output, "    {text}"),
                };
            }
        }
        output
    }

    fn initial_translation(&self, text: &str, language: Option<Language>) -> Translation {
        match language {
            Some(language) if language == self.target && !has_foreign_words(text, self.target) => {
                Translation::NotNeeded
            }
            Some(language) if language.translation_name().is_some() => Translation::Pending,
            _ => Translation::Unavailable,
        }
    }

    fn request(
        &self,
        track: Track,
        subject: Subject,
        text: &str,
        from: Option<Language>,
    ) -> Option<Request> {
        if self.initial_translation(text, from) != Translation::Pending {
            return None;
        }
        let position = match subject {
            Subject::Sentence(position) => position,
            Subject::Draft(..) => self.entries.len(),
        };
        Some(Request {
            track,
            subject,
            text: text.to_owned(),
            context: self.context(position),
            to: self.target,
            generation: self.generation,
        })
    }

    /// What was said right before the sentence at `position`.
    fn context(&self, position: usize) -> Vec<Line> {
        let start = position.saturating_sub(MIN_CONTEXT) / CONTEXT_STEP * CONTEXT_STEP;
        self.entries[start..position]
            .iter()
            .map(|entry| Line {
                speaker: self.speaker_name(entry.speaker),
                text: entry.text.clone(),
            })
            .collect()
    }
}

/// Formats a duration as `m:ss`, or `h:mm:ss` from one hour on.
pub fn format_time(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn language(code: &str) -> Language {
        Language::from_code(code).unwrap()
    }

    fn say(transcript: &mut Transcript, text: &str, code: &str) -> Option<Request> {
        let id = SentenceId(transcript.entries().len() as u64);
        transcript.push(
            id,
            Track::Conversation,
            text.into(),
            Some(language(code)),
            Some(Speaker::Other(0)),
            Duration::ZERO,
        )
    }

    fn draft(transcript: &mut Transcript, track: Track, text: &str) -> Option<Request> {
        transcript.set_draft(track, text.into(), Some(language("de")))
    }

    #[test]
    fn only_foreign_sentences_are_translated() {
        let mut transcript = Transcript::new(language("en"));
        assert_eq!(say(&mut transcript, "Hello", "en"), None);
        assert_eq!(transcript.entries()[0].translation, Translation::NotNeeded);

        let request = say(&mut transcript, "Hallo", "de").unwrap();
        assert_eq!(transcript.translated(&request, "Hello".into()), Some(1));
        assert_eq!(
            transcript.entries()[1].translation,
            Translation::Done {
                text: "Hello".into(),
                alternative: None
            }
        );
    }

    #[test]
    fn translations_know_what_was_said_before() {
        let mut transcript = Transcript::new(language("en"));
        assert!(say(&mut transcript, "0", "ja").unwrap().context.is_empty());
        for index in 1..30 {
            let context = say(&mut transcript, &index.to_string(), "ja")
                .unwrap()
                .context;
            assert!(context.len() >= index.min(MIN_CONTEXT));
            assert!(context.len() < MIN_CONTEXT + CONTEXT_STEP);
            assert_eq!(context.last().unwrap().text, (index - 1).to_string());
            assert_eq!(context[0].speaker, "Speaker 1");
        }
    }

    #[test]
    fn unknown_languages_cannot_be_translated() {
        let mut transcript = Transcript::new(language("en"));
        assert_eq!(
            transcript.push(
                SentenceId(0),
                Track::Conversation,
                "Salve".into(),
                None,
                None,
                Duration::ZERO
            ),
            None
        );
        assert_eq!(
            transcript.entries()[0].translation,
            Translation::Unavailable
        );
    }

    #[test]
    fn outdated_translations_are_ignored() {
        let mut transcript = Transcript::new(language("en"));
        let before_change = say(&mut transcript, "Hallo", "de").unwrap();
        let requests = transcript.set_target(language("fr"));
        assert_eq!(requests.len(), 1);
        assert_eq!(transcript.translated(&before_change, "Hello".into()), None);

        transcript.clear();
        let _ = say(&mut transcript, "Danke", "de");
        assert_eq!(transcript.translated(&requests[0], "Salut".into()), None);
    }

    #[test]
    fn draft_translations_do_not_leak_into_the_next_sentence() {
        let mut transcript = Transcript::new(language("en"));
        let request = draft(&mut transcript, Track::Conversation, "Guten").unwrap();
        assert_eq!(transcript.translated(&request, "Good".into()), Some(0));

        let _ = say(&mut transcript, "Guten Tag.", "de");
        let _ = draft(&mut transcript, Track::Conversation, "Wie");
        assert_eq!(transcript.translated(&request, "Good".into()), None);
        assert_eq!(transcript.drafts()[0].translation, None);
    }

    #[test]
    fn both_sides_can_speak_at_once() {
        let mut transcript = Transcript::new(language("en"));
        let _ = draft(&mut transcript, Track::User, "Ich");
        let _ = draft(&mut transcript, Track::Conversation, "Guten");
        assert_eq!(transcript.drafts().len(), 2);
        let _ = say(&mut transcript, "Guten Tag.", "de");
        assert_eq!(transcript.drafts().len(), 1);
        assert_eq!(transcript.drafts()[0].track, Track::User);
    }

    #[test]
    fn mixed_sentences_are_translated() {
        let mut transcript = Transcript::new(language("en"));
        assert!(say(&mut transcript, "Let's go to the 居酒屋 tonight.", "en").is_some());
    }

    #[test]
    fn doubts_are_kept_with_the_translation() {
        let mut transcript = Transcript::new(language("en"));
        let request = say(&mut transcript, "結構です。", "ja").unwrap();
        assert_eq!(transcript.doubted(&request, "Fine.".into()), None);
        transcript.translated(&request, "No, thank you.".into());
        assert_eq!(transcript.doubted(&request, "Fine.".into()), Some(0));
        assert!(
            transcript
                .to_plain_text()
                .contains("No, thank you. (or: Fine.)")
        );
    }

    #[test]
    fn speakers_can_be_renamed_and_corrected() {
        let mut transcript = Transcript::new(language("en"));
        let _ = say(&mut transcript, "Hi", "en");
        let speaker = Speaker::Other(1);
        assert!(transcript.set_speaker(SentenceId(0), Some(speaker)));
        assert!(!transcript.set_speaker(SentenceId(7), None));
        assert_eq!(transcript.speaker_name(Some(speaker)), "Speaker 2");
        transcript.rename_speaker(speaker, " Ada ");
        assert_eq!(transcript.speaker_name(Some(speaker)), "Ada");
        transcript.rename_speaker(speaker, " ");
        assert_eq!(transcript.speaker_name(Some(speaker)), "Speaker 2");
        assert_eq!(transcript.speaker_name(Some(Speaker::User)), "You");
    }

    #[test]
    fn speakers_with_the_same_name_are_the_same() {
        let mut transcript = Transcript::new(language("en"));
        for index in 0..2 {
            let _ = say(&mut transcript, "Hi", "en");
            transcript.set_speaker(SentenceId(index), Some(Speaker::Other(index as usize)));
        }
        assert_eq!(transcript.speaker_count(), 2);
        transcript.rename_speaker(Speaker::Other(0), "Ada");
        transcript.rename_speaker(Speaker::Other(1), "Ada");
        assert_eq!(transcript.speaker_count(), 1);
        transcript.rename_speaker(Speaker::Other(1), "Grace");
        assert_eq!(transcript.speaker_name(Some(Speaker::Other(0))), "Grace");
    }

    #[test]
    fn saving_keeps_everything_that_matters() {
        let mut transcript = Transcript::new(language("en"));
        let request = say(&mut transcript, "Hallo", "de").unwrap();
        transcript.translated(&request, "Hello".into());
        let _ = say(&mut transcript, "Tschüss", "de");
        transcript.rename_speaker(Speaker::Other(0), "Ada");

        let saved = transcript.to_saved();
        assert_eq!(saved.preview(), "Hello");
        let json = serde_json::to_string(&saved).unwrap();
        let restored = Transcript::from(serde_json::from_str::<SavedTranscript>(&json).unwrap());
        assert_eq!(restored.to_plain_text(), transcript.to_plain_text());
        assert_eq!(restored.speaker_name(Some(Speaker::Other(0))), "Ada");
        assert_eq!(restored.entries()[1].translation, Translation::Unavailable);
    }

    #[test]
    fn plain_text_includes_translations() {
        let mut transcript = Transcript::new(language("en"));
        let request = say(&mut transcript, "Hallo", "de").unwrap();
        transcript.translated(&request, "Hello".into());
        assert_eq!(
            transcript.to_plain_text(),
            "[0:00] Speaker 1: Hallo\n    Hello\n"
        );
    }

    #[test]
    fn times_are_compact() {
        assert_eq!(format_time(Duration::from_secs(65)), "1:05");
        assert_eq!(format_time(Duration::from_secs(3_725)), "1:02:05");
    }
}

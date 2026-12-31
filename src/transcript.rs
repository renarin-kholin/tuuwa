//! The conversation so far: who said what, and what it means.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;

use crate::language::Language;
use crate::speech::SpeakerId;
use crate::translation::{Line, Request, Subject};

/// Fewest and most sentences a translation takes into account. The window moves in
/// steps, as the translator reuses its work while the beginning stays the same.
const MIN_CONTEXT: usize = 8;
const CONTEXT_STEP: usize = 8;

/// Whether and how a piece of text can be read in the target language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Translation {
    /// The text is in the target language already.
    NotNeeded,
    /// The spoken language is unknown or not supported by the translator.
    Unavailable,
    Pending,
    Done(String),
}

/// A finished sentence.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// `None` if the sentence was too short to recognize the voice.
    pub speaker: Option<SpeakerId>,
    pub language: Option<Language>,
    pub text: String,
    pub translation: Translation,
    /// Time since the start of the transcript.
    pub at: Duration,
}

/// The sentence being spoken right now.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub language: Option<Language>,
    pub text: String,
    /// Lags behind the text, as each translation starts from the latest draft.
    pub translation: Option<String>,
}

#[derive(Debug)]
pub struct Transcript {
    target: Language,
    entries: Vec<Entry>,
    draft: Option<Draft>,
    names: HashMap<SpeakerId, String>,
    generation: u64,
}

impl Transcript {
    pub fn new(target: Language) -> Self {
        Self {
            target,
            entries: Vec::new(),
            draft: None,
            names: HashMap::new(),
            generation: 0,
        }
    }

    pub fn target(&self) -> Language {
        self.target
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.draft.is_none()
    }

    /// The number of different speakers heard.
    pub fn speaker_count(&self) -> usize {
        self.entries
            .iter()
            .filter_map(|entry| entry.speaker)
            .max()
            .map_or(0, |SpeakerId(index)| index + 1)
    }

    /// Adds a finished sentence. The returned request, if any, will translate it.
    #[must_use]
    pub fn push(
        &mut self,
        text: String,
        language: Option<Language>,
        speaker: Option<SpeakerId>,
        at: Duration,
    ) -> Option<Request> {
        let position = self.entries.len();
        let request = self.request(Subject::Sentence(position), &text, language);
        self.entries.push(Entry {
            speaker,
            language,
            text,
            translation: self.initial_translation(language),
            at,
        });
        self.draft = None;
        request
    }

    /// Replaces the sentence being spoken. Empty text means there is none.
    #[must_use]
    pub fn set_draft(&mut self, text: String, language: Option<Language>) -> Option<Request> {
        if text.is_empty() {
            self.draft = None;
            return None;
        }
        let request = self.request(Subject::Draft(self.entries.len()), &text, language);
        // Keep showing the previous translation until there is a better one.
        let translation = self
            .draft
            .take()
            .and_then(|draft| draft.translation)
            .filter(|_| request.is_some());
        self.draft = Some(Draft {
            language,
            text,
            translation,
        });
        request
    }

    /// Changes the language to translate to, returning what to translate again.
    #[must_use]
    pub fn set_target(&mut self, target: Language) -> Vec<Request> {
        if target == self.target {
            return Vec::new();
        }
        self.target = target;
        if let Some(draft) = &mut self.draft {
            draft.translation = None;
        }
        for index in 0..self.entries.len() {
            self.entries[index].translation =
                self.initial_translation(self.entries[index].language);
        }
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                self.request(Subject::Sentence(index), &entry.text, entry.language)
            })
            .collect()
    }

    /// Stores a finished translation, unless it is outdated.
    ///
    /// Returns the position of the changed text, counting the draft as last.
    pub fn translated(&mut self, request: &Request, translation: String) -> Option<usize> {
        if request.generation != self.generation || request.to != self.target {
            return None;
        }
        match request.subject {
            Subject::Sentence(position) => {
                self.entries.get_mut(position)?.translation = Translation::Done(translation);
                Some(position)
            }
            Subject::Draft(position) if position == self.entries.len() => {
                self.draft.as_mut()?.translation = Some(translation);
                Some(position)
            }
            Subject::Draft(_) => None,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.draft = None;
        self.names.clear();
        self.generation += 1;
    }

    /// The name given to a speaker, or a numbered placeholder.
    pub fn speaker_name(&self, speaker: Option<SpeakerId>) -> String {
        match speaker {
            Some(id) => self
                .names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("Speaker {}", id.0 + 1)),
            None => "Unknown".to_owned(),
        }
    }

    /// Names a speaker. An empty name restores the placeholder.
    pub fn rename_speaker(&mut self, speaker: SpeakerId, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.names.remove(&speaker);
        } else {
            self.names.insert(speaker, name.to_owned());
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
            if let Translation::Done(translation) = &entry.translation {
                let _ = writeln!(output, "    {translation}");
            }
        }
        output
    }

    fn initial_translation(&self, language: Option<Language>) -> Translation {
        match language {
            Some(language) if language == self.target => Translation::NotNeeded,
            Some(language) if language.translation_name().is_some() => Translation::Pending,
            _ => Translation::Unavailable,
        }
    }

    fn request(&self, subject: Subject, text: &str, from: Option<Language>) -> Option<Request> {
        if self.initial_translation(from) != Translation::Pending {
            return None;
        }
        let (Subject::Draft(position) | Subject::Sentence(position)) = subject;
        Some(Request {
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
        transcript.push(
            text.into(),
            Some(language(code)),
            Some(SpeakerId(0)),
            Duration::ZERO,
        )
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
            Translation::Done("Hello".into())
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
            transcript.push("Salve".into(), None, None, Duration::ZERO),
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
        let request = transcript
            .set_draft("Guten".into(), Some(language("de")))
            .unwrap();
        assert_eq!(transcript.translated(&request, "Good".into()), Some(0));

        let _ = say(&mut transcript, "Guten Tag.", "de");
        let _ = transcript.set_draft("Wie".into(), Some(language("de")));
        assert_eq!(transcript.translated(&request, "Good".into()), None);
        assert_eq!(transcript.draft().unwrap().translation, None);
    }

    #[test]
    fn speakers_can_be_renamed() {
        let mut transcript = Transcript::new(language("en"));
        let id = SpeakerId(1);
        assert_eq!(transcript.speaker_name(Some(id)), "Speaker 2");
        transcript.rename_speaker(id, " Ada ");
        assert_eq!(transcript.speaker_name(Some(id)), "Ada");
        transcript.rename_speaker(id, " ");
        assert_eq!(transcript.speaker_name(Some(id)), "Speaker 2");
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

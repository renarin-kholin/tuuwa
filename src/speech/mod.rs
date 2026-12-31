//! Turning live audio into sentences attributed to speakers.
//!
//! While someone speaks, the audio since the last finished sentence is
//! transcribed over and over as a quick draft. A sentence is finished when
//! drafts agree on it and speech has moved on, or when the speaker pauses.

mod recognizer;
mod sentence;
mod speaker;
mod voice_activity;

use std::thread;

use anyhow::{Context as _, Result};
use async_channel::{Receiver, Sender};
use tracing::{debug, error};

pub use self::speaker::SpeakerId;

use self::recognizer::{Quality, Recognizer, Sentence};
use self::speaker::{SpeakerTracker, VoiceEncoder};
use self::voice_activity::{Boundary, Segmenter, SileroDetector};
use crate::audio::{SAMPLE_RATE, Samples};
use crate::language::Language;
use crate::models::ModelStore;

const SECOND: usize = SAMPLE_RATE as usize;
/// New audio needed before drafting again. The GPU is idle in between.
const DRAFT_INTERVAL: usize = SECOND / 4;
/// Speech needed before the first draft of an utterance.
const FIRST_DRAFT: usize = SECOND * 7 / 10;
/// Speech needed for the detected language to be trusted for further drafts.
const LANGUAGE_EVIDENCE: usize = SECOND * 2;
/// Speech without a precise end of sentence before looking for one thoroughly.
const EXAMINE_INTERVAL: usize = SECOND * 5;
/// Longest unfinished sentence. Whisper cannot look at more than 30 seconds.
const MAX_SENTENCE: usize = SECOND * 24;
/// How far a cut may move from the estimated end of a sentence to avoid a word.
const CUT_TOLERANCE: usize = SECOND / 5;

/// A piece of audio to transcribe, ending when the audio channel closes.
pub struct Session {
    pub audio: Receiver<Samples>,
    /// The language being spoken, or `None` to detect it for every sentence.
    pub language: Option<Language>,
    /// Whether to forget the speakers of earlier sessions.
    pub forget_speakers: bool,
}

/// Progress of the speech pipeline.
#[derive(Clone, Debug, PartialEq)]
pub enum SpeechEvent {
    /// The models are loaded.
    Ready,
    /// The current wording of the sentence being spoken. Empty if there is none.
    Draft {
        text: String,
        language: Option<Language>,
    },
    /// A sentence that will not change anymore.
    Sentence {
        text: String,
        language: Option<Language>,
        /// `None` if the sentence was too short to recognize the voice.
        speaker: Option<SpeakerId>,
    },
    /// The pipeline stopped working.
    Failed(String),
}

/// Loads the models on a new thread, which then works through `sessions`.
///
/// The thread ends when the `sessions` channel closes.
pub fn spawn(
    models: ModelStore,
    sessions: Receiver<Session>,
    events: Sender<SpeechEvent>,
) -> Result<()> {
    thread::Builder::new()
        .name("speech".into())
        .spawn(move || {
            if let Err(error) = run(&models, &sessions, &events) {
                error!("speech recognition failed: {error:#}");
                // Fails only while the application is shutting down.
                let _ = events.send_blocking(SpeechEvent::Failed(format!("{error:#}")));
            }
        })
        .context("could not start the speech thread")?;
    Ok(())
}

fn run(
    models: &ModelStore,
    sessions: &Receiver<Session>,
    events: &Sender<SpeechEvent>,
) -> Result<()> {
    let mut pipeline = Pipeline::load(models)?;
    if events.send_blocking(SpeechEvent::Ready).is_err() {
        return Ok(());
    }
    while let Ok(session) = sessions.recv_blocking() {
        pipeline.run(session, |event| {
            // Fails only while the application is shutting down.
            let _ = events.send_blocking(event);
        })?;
    }
    Ok(())
}

/// The loaded models and the state of the sentence being spoken.
pub struct Pipeline {
    segmenter: Segmenter<SileroDetector>,
    recognizer: Recognizer,
    voices: VoiceEncoder,
    speakers: SpeakerTracker,
    /// Languages of the sentences finished in this session.
    languages: Vec<&'static str>,
    draft: DraftState,
}

#[derive(Default)]
struct DraftState {
    /// Length of the utterance when it was last drafted.
    drafted: usize,
    /// Length of the utterance when it was last examined thoroughly.
    examined: usize,
    /// The sentences in the last draft. Whatever the next one repeats is settled.
    wording: String,
    /// The detected language, and how much audio that is based on.
    language: Option<(&'static str, usize)>,
}

impl Pipeline {
    pub fn load(models: &ModelStore) -> Result<Self> {
        Ok(Self {
            segmenter: Segmenter::new(SileroDetector::load(&models.voice_activity())?),
            recognizer: Recognizer::load(&models.whisper())?,
            voices: VoiceEncoder::load(&models.speaker())?,
            speakers: SpeakerTracker::default(),
            languages: Vec::new(),
            draft: DraftState::default(),
        })
    }

    /// Transcribes one session, returning when its audio channel closes.
    pub fn run(&mut self, session: Session, mut emit: impl FnMut(SpeechEvent)) -> Result<()> {
        self.segmenter.reset();
        self.draft = DraftState::default();
        self.languages.clear();
        if session.forget_speakers {
            self.speakers = SpeakerTracker::default();
        }
        let language = session.language.map(Language::code);

        while let Ok(samples) = session.audio.recv_blocking() {
            self.segmenter.push(&samples);
            // Catch up first, so that drafts always cover the newest audio.
            while let Ok(samples) = session.audio.try_recv() {
                self.segmenter.push(&samples);
            }
            while let Some(boundary) = self.segmenter.advance() {
                if boundary == Boundary::Ended {
                    self.finish(language, &mut emit)?;
                }
            }
            if self.segmenter.is_speaking() {
                self.draft(language, &mut emit)?;
            }
        }
        if self.segmenter.is_speaking() {
            self.finish(language, &mut emit)?;
        }
        Ok(())
    }

    /// Updates the draft, finishing sentences that speech has moved past.
    fn draft(
        &mut self,
        language: Option<&'static str>,
        emit: &mut impl FnMut(SpeechEvent),
    ) -> Result<()> {
        let length = self.segmenter.utterance().len();
        if length >= MAX_SENTENCE {
            return self.finish(language, emit);
        }
        if length < FIRST_DRAFT || length < self.draft.drafted + DRAFT_INTERVAL {
            return Ok(());
        }
        self.draft.drafted = length;

        let language = self.language(language, Quality::Draft)?;
        // Drafts rarely tell precisely where a sentence ends. If one goes on for
        // long without a pause, find out with a slower, more thorough look.
        let is_overdue = length >= self.draft.examined + EXAMINE_INTERVAL;
        let quality = if is_overdue {
            self.draft.examined = length;
            Quality::Final
        } else {
            Quality::Draft
        };
        let utterance = self.segmenter.utterance();
        let transcript = self.recognizer.transcribe(utterance, language, quality)?;

        let sentences = transcript.sentences();
        // Speech has moved past every sentence but the last. Cutting at an
        // imprecise time would lose words, so look for the first precise one.
        let finished = sentences
            .iter()
            .take(sentences.len().saturating_sub(1))
            .position(|sentence| sentence.is_complete && sentence.is_end_marked)
            .map_or(0, |index| index + 1);
        let wording = join(&sentences[..finished]);
        let is_settled =
            finished > 0 && (quality == Quality::Final || self.draft.wording.starts_with(&wording));
        if !is_settled {
            self.draft.wording = join(&sentences);
            emit(SpeechEvent::Draft {
                text: transcript.text.trim().to_owned(),
                language: Language::from_code(language),
            });
            return Ok(());
        }

        let (finished, rest) = sentences.split_at(finished);
        let end = finished.last().map_or(0, |sentence| sentence.end);
        let next_start = rest.first().map_or(end, |sentence| sentence.start);
        let cut = quietest_point(self.segmenter.utterance(), end, next_start);
        let audio = self.segmenter.take(cut);
        for sentence in finished {
            let spoken = audio.get(sentence.start..sentence.end).unwrap_or(&audio);
            emit(self.sentence(sentence.text, language, spoken));
        }
        emit(SpeechEvent::Draft {
            text: join(rest),
            language: Language::from_code(language),
        });
        // Someone else may be speaking now, so the language is open again. More
        // sentences may be ready already, so look at the rest without delay.
        self.draft = DraftState::default();
        Ok(())
    }

    /// Transcribes the rest of the utterance for good.
    fn finish(
        &mut self,
        language: Option<&'static str>,
        emit: &mut impl FnMut(SpeechEvent),
    ) -> Result<()> {
        let length = self.segmenter.utterance().len();
        let language = self.language(language, Quality::Final)?;
        let utterance = self.segmenter.utterance();
        let transcript = self
            .recognizer
            .transcribe(utterance, language, Quality::Final)?;
        let audio = self.segmenter.take(length);
        for sentence in transcript.sentences() {
            let spoken = audio.get(sentence.start..sentence.end).unwrap_or(&audio);
            emit(self.sentence(sentence.text, language, spoken));
        }
        self.draft = DraftState::default();
        emit(SpeechEvent::Draft {
            text: String::new(),
            language: None,
        });
        Ok(())
    }

    /// Determines the language of the utterance, unless the user did.
    fn language(&mut self, chosen: Option<&'static str>, quality: Quality) -> Result<&'static str> {
        if let Some(language) = chosen {
            return Ok(language);
        }
        let length = self.segmenter.utterance().len();
        if let Some((language, evidence)) = self.draft.language {
            // The final decision is made on the whole sentence.
            let is_settled = quality == Quality::Draft && evidence >= LANGUAGE_EVIDENCE;
            if is_settled || evidence == length {
                return Ok(language);
            }
        }
        let language = self
            .recognizer
            .detect_language(self.segmenter.utterance(), &self.languages)?;
        self.draft.language = Some((language, length));
        Ok(language)
    }

    fn sentence(&mut self, text: &str, language: &'static str, audio: &[f32]) -> SpeechEvent {
        if !self.languages.contains(&language) {
            self.languages.push(language);
        }
        let seconds = audio.len() as f32 / SECOND as f32;
        let speaker = self
            .voices
            .encode(audio)
            .and_then(|voice| self.speakers.identify(&voice, seconds));
        debug!(?speaker, language, seconds, "finished a sentence");
        SpeechEvent::Sentence {
            text: text.to_owned(),
            language: Language::from_code(language),
            speaker,
        }
    }
}

fn join(sentences: &[Sentence<'_>]) -> String {
    let texts: Vec<_> = sentences.iter().map(|sentence| sentence.text).collect();
    texts.join(" ")
}

/// Finds the quietest moment around the gap between two sentences.
fn quietest_point(audio: &[f32], end: usize, next_start: usize) -> usize {
    const WINDOW: usize = SECOND / 50;
    let from = end.min(next_start).saturating_sub(CUT_TOLERANCE);
    let to = (end.max(next_start) + CUT_TOLERANCE).min(audio.len());
    let energy = |window: &[f32; WINDOW]| window.iter().map(|sample| sample * sample).sum::<f32>();
    audio
        .get(from..to)
        .unwrap_or_default()
        .as_chunks::<WINDOW>()
        .0
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| energy(a).total_cmp(&energy(b)))
        .map_or(end.min(audio.len()), |(index, _)| {
            from + index * WINDOW + WINDOW / 2
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_fall_into_the_gap() {
        let mut audio = vec![0.5; SECOND];
        audio[8_000..8_800].fill(0.);
        let cut = quietest_point(&audio, 7_000, 7_500);
        assert!((8_000..8_800).contains(&cut), "cut at {cut}");
    }

    #[test]
    fn cuts_stay_within_the_audio() {
        assert_eq!(quietest_point(&[], 500, 600), 0);
        let audio = vec![0.5; 100];
        assert!(quietest_point(&audio, 90, 5_000) <= audio.len());
    }
}

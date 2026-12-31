//! Turning live audio into sentences attributed to speakers.
//!
//! While someone speaks, the audio since the last finished sentence is
//! transcribed over and over as a quick draft. A sentence is finished when
//! drafts agree on it and speech has moved on, or when the speaker pauses.

mod diarizer;
mod echo;
mod recognizer;
mod sentence;
mod speaker;
mod voice_activity;

use std::collections::VecDeque;
use std::ops::Range;
use std::thread;

use anyhow::{Context as _, Result};
use async_channel::{Receiver, Sender};
use tracing::{debug, error};

pub use self::speaker::Speaker;

use self::recognizer::{Quality, Recognizer, Sentence};
use self::speaker::{SpeakerTracker, Voice};
use self::voice_activity::{Boundary, Segmenter, SileroDetector};
use crate::audio::{Chunk, SAMPLE_RATE, Track};
use crate::language::Language;
use crate::models::{Model, ModelChoice, ModelStore, SpeechModel};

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
/// How much later an echo may arrive, and how imprecise the times are.
const ECHO_DELAY: usize = SECOND / 2;
/// Shortest sentence that is checked for being in another language.
const MIN_SWITCH: usize = SECOND * 7 / 10;
/// How certain another language must be. Being wrong is worse than before.
const SWITCH_PROBABILITY: f32 = 0.6;
/// The same for a language that was not heard in the conversation before.
const NEW_LANGUAGE_PROBABILITY: f32 = 0.85;
/// Audio around a sentence that is included when looking at it separately.
const SENTENCE_MARGIN: usize = SECOND / 10;
/// Sentences of others that an echo in the microphone is compared to.
const ECHO_MEMORY: usize = 6;
/// How far a cut may move from the estimated end of a sentence to avoid a word.
const CUT_TOLERANCE: usize = SECOND / 5;

/// A piece of audio to transcribe, ending when the audio channel closes.
pub struct Session {
    pub audio: Receiver<Chunk>,
    /// The language being spoken, or `None` to detect it for every sentence.
    pub language: Option<Language>,
    /// Whether to forget the speakers of earlier sessions.
    pub forget_speakers: bool,
}

/// Something for the speech thread to do.
pub enum Command {
    /// Transcribe a session, once the ones before it have ended.
    Transcribe(Session),
    /// Use another model from now on.
    UseModel(SpeechModel),
}

/// Identifies a sentence. Later sentences have greater identifiers.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct SentenceId(pub u64);

/// Progress of the speech pipeline.
#[derive(Clone, Debug, PartialEq)]
pub enum SpeechEvent {
    /// The models are loaded.
    Ready,
    /// Another model could not be loaded, so `kept` remains in use.
    ModelRejected { kept: SpeechModel, reason: String },
    /// The current wording of the sentence being spoken. Empty if there is none.
    Draft {
        track: Track,
        text: String,
        language: Option<Language>,
    },
    /// A sentence whose text will not change anymore.
    Sentence {
        id: SentenceId,
        track: Track,
        text: String,
        language: Option<Language>,
        /// `None` if it is not clear yet who said it.
        speaker: Option<Speaker>,
    },
    /// It turned out that someone else said a sentence.
    SpeakerChanged {
        id: SentenceId,
        speaker: Option<Speaker>,
    },
    /// The pipeline stopped working.
    Failed(String),
}

/// Loads the models on a new thread, which then works through `commands`.
///
/// The thread ends when the `commands` channel closes.
pub fn spawn(
    models: ModelStore,
    choice: ModelChoice,
    commands: Receiver<Command>,
    events: Sender<SpeechEvent>,
) -> Result<()> {
    thread::Builder::new()
        .name("speech".into())
        .spawn(move || {
            if let Err(error) = run(&models, choice.speech, &commands, &events) {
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
    mut model: SpeechModel,
    commands: &Receiver<Command>,
    events: &Sender<SpeechEvent>,
) -> Result<()> {
    // Sending fails only while the application is shutting down.
    let emit = |event| {
        let _ = events.send_blocking(event);
    };
    let mut pipeline = Pipeline::load(models, model)?;
    emit(SpeechEvent::Ready);
    while let Ok(command) = commands.recv_blocking() {
        match command {
            Command::Transcribe(session) => pipeline.run(session, emit)?,
            Command::UseModel(other) => {
                match Recognizer::load(&models.path(Model::Speech(other))) {
                    Ok(recognizer) => {
                        pipeline.recognizer = recognizer;
                        model = other;
                    }
                    Err(error) => emit(SpeechEvent::ModelRejected {
                        kept: model,
                        reason: format!("{error:#}"),
                    }),
                }
                emit(SpeechEvent::Ready);
            }
        }
    }
    Ok(())
}

/// The loaded models and the state of the conversation.
pub struct Pipeline {
    lanes: [Lane; 2],
    recognizer: Recognizer,
    speakers: SpeakerTracker,
    /// Languages of the sentences finished in this session.
    languages: Vec<&'static str>,
    /// The latest sentences of others and when they were spoken, to notice their echo.
    heard: VecDeque<(String, Range<usize>)>,
    /// Sentences whose speaker may still change, as they were not fully heard yet.
    unconfirmed: VecDeque<Unconfirmed>,
    /// Sentences of voices that were not heard for long enough yet.
    unidentified: Vec<(SentenceId, Voice)>,
    next_id: SentenceId,
}

/// The sentence being spoken on one of the tracks.
struct Lane {
    track: Track,
    segmenter: Segmenter<SileroDetector>,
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

/// A finished sentence, at a position within its utterance.
struct Spoken {
    text: String,
    samples: Range<usize>,
    language: &'static str,
}

struct Unconfirmed {
    id: SentenceId,
    samples: Range<usize>,
    speaker: Option<Speaker>,
}

impl Pipeline {
    pub fn load(models: &ModelStore, model: SpeechModel) -> Result<Self> {
        let lane = |track| -> Result<Lane> {
            Ok(Lane {
                track,
                segmenter: Segmenter::new(SileroDetector::load(&models.voice_activity())?),
                draft: DraftState::default(),
            })
        };
        Ok(Self {
            lanes: [lane(Track::Conversation)?, lane(Track::User)?],
            recognizer: Recognizer::load(&models.path(Model::Speech(model)))?,
            speakers: SpeakerTracker::load(&models.speakers())?,
            languages: Vec::new(),
            heard: VecDeque::new(),
            unconfirmed: VecDeque::new(),
            unidentified: Vec::new(),
            next_id: SentenceId(0),
        })
    }

    /// Transcribes one session, returning when its audio channel closes.
    pub fn run(&mut self, session: Session, mut emit: impl FnMut(SpeechEvent)) -> Result<()> {
        for lane in &mut self.lanes {
            lane.segmenter.reset();
            lane.draft = DraftState::default();
        }
        self.languages.clear();
        self.heard.clear();
        self.unconfirmed.clear();
        self.unidentified.clear();
        self.speakers.start(session.forget_speakers);
        let language = session.language.map(Language::code);

        while let Ok(chunk) = session.audio.recv_blocking() {
            self.push(chunk);
            // Catch up first, so that drafts always cover the newest audio.
            while let Ok(chunk) = session.audio.try_recv() {
                self.push(chunk);
            }
            for lane in 0..self.lanes.len() {
                while let Some(boundary) = self.lanes[lane].segmenter.advance() {
                    if boundary == Boundary::Ended {
                        self.finish(lane, language, &mut emit)?;
                    }
                }
                if self.lanes[lane].segmenter.is_speaking() {
                    self.draft(lane, language, &mut emit)?;
                }
            }
            self.speakers.poll();
            self.confirm_speakers(false, &mut emit);
        }
        for lane in 0..self.lanes.len() {
            if self.lanes[lane].segmenter.is_speaking() {
                self.finish(lane, language, &mut emit)?;
            }
        }
        self.speakers.finish();
        self.confirm_speakers(true, &mut emit);
        Ok(())
    }

    fn push(&mut self, chunk: Chunk) {
        if chunk.track == Track::Conversation {
            self.speakers.push(&chunk.samples);
        }
        for lane in &mut self.lanes {
            if lane.track == chunk.track {
                lane.segmenter.push(&chunk.samples);
            }
        }
    }

    /// Updates the draft, finishing sentences that speech has moved past.
    fn draft(
        &mut self,
        lane: usize,
        language: Option<&'static str>,
        emit: &mut impl FnMut(SpeechEvent),
    ) -> Result<()> {
        let length = self.lanes[lane].segmenter.utterance().len();
        if length >= MAX_SENTENCE {
            return self.finish(lane, language, emit);
        }
        let draft = &mut self.lanes[lane].draft;
        if length < FIRST_DRAFT || length < draft.drafted + DRAFT_INTERVAL {
            return Ok(());
        }
        draft.drafted = length;

        // Drafts rarely tell precisely where a sentence ends. If one goes on for
        // long without a pause, find out with a slower, more thorough look.
        let quality = if length >= draft.examined + EXAMINE_INTERVAL {
            draft.examined = length;
            Quality::Final
        } else {
            Quality::Draft
        };
        let is_chosen = language.is_some();
        let language = self.language(lane, language, Quality::Draft)?;
        let utterance = self.lanes[lane].segmenter.utterance();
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
        let previous = &mut self.lanes[lane].draft.wording;
        let is_settled =
            finished > 0 && (quality == Quality::Final || previous.starts_with(&wording));
        if !is_settled {
            *previous = join(&sentences);
            self.show_draft(lane, transcript.text.trim(), language, emit);
            return Ok(());
        }

        let (finished, rest) = sentences.split_at(finished);
        let end = finished.last().map_or(0, |sentence| sentence.end);
        let next_start = rest.first().map_or(end, |sentence| sentence.start);
        let segmenter = &mut self.lanes[lane].segmenter;
        let start = segmenter.position();
        let cut = quietest_point(segmenter.utterance(), end, next_start);
        let audio = segmenter.take(cut);
        // Someone else may be speaking now, so the language is open again. More
        // sentences may be ready already, so look at the rest without delay.
        self.lanes[lane].draft = DraftState::default();
        for sentence in finished {
            let sentence = self.in_own_language(sentence, &audio, language, is_chosen)?;
            self.add_sentence(lane, &sentence, start, emit);
        }
        self.show_draft(lane, &join(rest), language, emit);
        Ok(())
    }

    /// Transcribes the rest of the utterance for good.
    fn finish(
        &mut self,
        lane: usize,
        language: Option<&'static str>,
        emit: &mut impl FnMut(SpeechEvent),
    ) -> Result<()> {
        let is_chosen = language.is_some();
        let language = self.language(lane, language, Quality::Final)?;
        let utterance = self.lanes[lane].segmenter.utterance();
        let transcript = self
            .recognizer
            .transcribe(utterance, language, Quality::Final)?;
        let start = self.lanes[lane].segmenter.position();
        let audio = self.lanes[lane].segmenter.take(usize::MAX);
        self.lanes[lane].draft = DraftState::default();
        let sentences = transcript.sentences();
        // The language was determined for all of the audio, so if that is a single
        // sentence, there is nothing left to find out.
        let is_settled = is_chosen || sentences.len() == 1;
        for sentence in sentences {
            let sentence = self.in_own_language(&sentence, &audio, language, is_settled)?;
            self.add_sentence(lane, &sentence, start, emit);
        }
        self.show_draft(lane, "", language, emit);
        Ok(())
    }

    /// Determines the language of the utterance, unless the user did.
    fn language(
        &mut self,
        lane: usize,
        chosen: Option<&'static str>,
        quality: Quality,
    ) -> Result<&'static str> {
        if let Some(language) = chosen {
            return Ok(language);
        }
        let lane = &mut self.lanes[lane];
        let utterance = lane.segmenter.utterance();
        if let Some((language, evidence)) = lane.draft.language {
            // The final decision is made on the whole sentence.
            let is_settled = quality == Quality::Draft && evidence >= LANGUAGE_EVIDENCE;
            if is_settled || evidence == utterance.len() {
                return Ok(language);
            }
        }
        let (language, _) = self
            .recognizer
            .detect_language(utterance, &self.languages)?;
        lane.draft.language = Some((language, utterance.len()));
        Ok(language)
    }

    /// Corrects a sentence if it is in another language than the rest of `audio`.
    ///
    /// People who share several languages switch between them without a pause.
    /// Transcribed in the wrong language, a sentence becomes gibberish.
    fn in_own_language(
        &mut self,
        sentence: &Sentence<'_>,
        audio: &[f32],
        language: &'static str,
        is_settled: bool,
    ) -> Result<Spoken> {
        let mut spoken = Spoken {
            text: sentence.text.to_owned(),
            samples: sentence.start..sentence.end,
            language,
        };
        let end = (sentence.end + SENTENCE_MARGIN).min(audio.len());
        let audio = &audio[sentence.start.saturating_sub(SENTENCE_MARGIN).min(end)..end];
        if is_settled || audio.len() < MIN_SWITCH {
            return Ok(spoken);
        }
        let (own, probability) = self.recognizer.detect_language(audio, &self.languages)?;
        let threshold = if self.languages.contains(&own) {
            SWITCH_PROBABILITY
        } else {
            NEW_LANGUAGE_PROBABILITY
        };
        if own != language && probability >= threshold {
            let transcript = self.recognizer.transcribe(audio, own, Quality::Final)?;
            let text = transcript.text.trim();
            if !text.is_empty() {
                debug!(from = language, to = own, "switched the language");
                spoken.text = text.to_owned();
                spoken.language = own;
            }
        }
        Ok(spoken)
    }

    fn show_draft(
        &self,
        lane: usize,
        text: &str,
        language: &'static str,
        emit: &mut impl FnMut(SpeechEvent),
    ) {
        let Lane {
            track, segmenter, ..
        } = &self.lanes[lane];
        let start = segmenter.position();
        let samples = start..start + segmenter.utterance().len();
        let is_echo = *track == Track::User && self.is_echo(text, &samples);
        let text = if is_echo { "" } else { text };
        let track = *track;
        emit(SpeechEvent::Draft {
            track,
            text: text.to_owned(),
            language: Language::from_code(language),
        });
    }

    /// Reports a finished sentence of an utterance that began at `start`.
    fn add_sentence(
        &mut self,
        lane: usize,
        sentence: &Spoken,
        start: usize,
        emit: &mut impl FnMut(SpeechEvent),
    ) {
        let track = self.lanes[lane].track;
        let language = sentence.language;
        let samples = start + sentence.samples.start..start + sentence.samples.end;
        if track == Track::User && self.is_echo(&sentence.text, &samples) {
            debug!("ignored an echo in the microphone");
            return;
        }
        if !self.languages.contains(&language) {
            self.languages.push(language);
        }
        let id = self.next_id;
        self.next_id = SentenceId(id.0 + 1);

        let speaker = match track {
            Track::User => Some(Speaker::User),
            Track::Conversation => {
                if self.heard.len() == ECHO_MEMORY {
                    self.heard.pop_front();
                }
                self.heard
                    .push_back((sentence.text.clone(), samples.clone()));

                self.speakers.poll();
                let voice = self.speakers.voice(samples.clone());
                let speaker = voice.and_then(|voice| self.speakers.speaker(voice));
                self.unconfirmed.push_back(Unconfirmed {
                    id,
                    samples,
                    speaker,
                });
                speaker
            }
        };
        let seconds = |sample: usize| (start + sample) as f32 / SECOND as f32;
        debug!(
            id = id.0,
            from = seconds(sentence.samples.start),
            to = seconds(sentence.samples.end),
            ?speaker,
            language,
            "finished a sentence"
        );
        emit(SpeechEvent::Sentence {
            id,
            track,
            text: sentence.text.clone(),
            language: Language::from_code(language),
            speaker,
        });
    }

    /// Whether the microphone merely picked up `text` from the loudspeakers.
    ///
    /// Both tracks start at the same time, so their positions are comparable.
    fn is_echo(&self, text: &str, samples: &Range<usize>) -> bool {
        let Lane {
            segmenter, draft, ..
        } = &self.lanes[0];
        let current = segmenter.position()..segmenter.position() + segmenter.utterance().len();
        let is_at_once = |other: &Range<usize>| {
            other.start < samples.end + ECHO_DELAY && samples.start < other.end + ECHO_DELAY
        };
        let heard = self
            .heard
            .iter()
            .map(|(text, samples)| (text.as_str(), is_at_once(samples)))
            .chain([(
                draft.wording.as_str(),
                segmenter.is_speaking() && is_at_once(&current),
            )]);

        let (at_once, before): (Vec<_>, Vec<_>) = heard.partition(|(_, at_once)| *at_once);
        let join = |texts: &[(&str, bool)]| -> String {
            let texts: Vec<_> = texts.iter().map(|(text, _)| *text).collect();
            texts.join(" ")
        };
        echo::is_echo(text, &join(&at_once), true)
            || echo::is_echo(text, &join(&[before, at_once].concat()), false)
    }

    /// Corrects speakers once the whole sentence was heard, or `now` at the latest.
    fn confirm_speakers(&mut self, now: bool, emit: &mut impl FnMut(SpeechEvent)) {
        while let Some(sentence) = self
            .unconfirmed
            .pop_front_if(|sentence| now || self.speakers.has_heard(sentence.samples.end))
        {
            let voice = self.speakers.voice(sentence.samples);
            let speaker = voice.and_then(|voice| self.speakers.speaker(voice));
            if let (Some(voice), None) = (voice, speaker) {
                self.unidentified.push((sentence.id, voice));
            }
            if speaker != sentence.speaker {
                emit(SpeechEvent::SpeakerChanged {
                    id: sentence.id,
                    speaker,
                });
            }
        }
        self.unidentified.retain(|(id, voice)| {
            let speaker = self.speakers.speaker(*voice);
            if speaker.is_some() {
                emit(SpeechEvent::SpeakerChanged { id: *id, speaker });
            }
            speaker.is_none()
        });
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

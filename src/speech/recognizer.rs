//! Speech to text with Whisper.

use std::path::Path;

use anyhow::{Context as _, Result};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

use super::sentence::sentence_ends;
use crate::audio::SAMPLE_RATE;

/// Encoder positions per second of audio.
const POSITIONS_PER_SECOND: usize = 50;
/// Encoder positions used for drafts, half of what Whisper was trained with.
/// This halves the latency. Anything shorter makes the model invent text.
const DRAFT_POSITIONS: usize = 768;
/// Whisper refuses to transcribe less than a second.
const MIN_SAMPLES: usize = SAMPLE_RATE as usize * 11 / 10;
const THREADS: i32 = 4;
/// How much more likely a language is once it was heard in the conversation.
const EXPECTED_WEIGHT: f32 = 8.;
/// Resolution of the time markers that Whisper puts between sentences.
const MARKER_CENTISECONDS: i64 = 2;
const MAX_STYLE_TOKENS: usize = 128;

/// How to trade latency against accuracy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// For text that is replaced a moment later.
    Draft,
    /// For text that stays.
    Final,
}

/// Recognized text, with the time each part was spoken.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub text: String,
    tokens: Vec<Token>,
}

#[derive(Clone, Debug, PartialEq)]
struct Token {
    /// Byte offset in the text just past this token.
    text_end: usize,
    start: usize,
    end: usize,
    /// Whether the model itself marked when this token ended. Other times are
    /// estimates that can be off by a word or two.
    is_end_marked: bool,
}

/// A sentence within a [`Transcript`]. Positions are sample offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct Sentence<'a> {
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
    /// Whether it ended with punctuation, as opposed to the end of the audio.
    pub is_complete: bool,
    /// Whether `end` is precise enough to cut the audio there.
    pub is_end_marked: bool,
}

impl Transcript {
    pub fn sentences(&self) -> Vec<Sentence<'_>> {
        let mut ends = sentence_ends(&self.text);
        let complete = ends.len();
        if ends.last().copied().unwrap_or(0) < self.text.len() {
            ends.push(self.text.len());
        }

        let mut text_start = 0;
        ends.into_iter()
            .enumerate()
            .filter_map(|(index, text_end)| {
                let range = std::mem::replace(&mut text_start, text_end)..text_end;
                let text = self.text[range.clone()].trim();
                // Leave out stray punctuation.
                text.contains(char::is_alphanumeric).then(|| {
                    let first = self
                        .tokens
                        .partition_point(|token| token.text_end <= range.start);
                    let last = self
                        .tokens
                        .partition_point(|token| token.text_end < range.end);
                    let last = self.tokens.get(last).or(self.tokens.last());
                    Sentence {
                        text,
                        start: self.tokens.get(first).map_or(0, |token| token.start),
                        end: last.map_or(0, |token| token.end),
                        is_complete: index < complete,
                        is_end_marked: last.is_some_and(|token| token.is_end_marked),
                    }
                })
            })
            .collect()
    }
}

pub struct Recognizer {
    context: WhisperContext,
    state: WhisperState,
    padded: Vec<f32>,
    /// The tokenized style example for the language it was last needed for.
    style: Option<(&'static str, Vec<i32>)>,
}

impl Recognizer {
    pub fn load(model: &Path) -> Result<Self> {
        let mut parameters = WhisperContextParameters::default();
        parameters.use_gpu(true).flash_attn(true);
        let context = WhisperContext::new_with_params(model, parameters)
            .context("could not load the speech model")?;
        let mut recognizer = Self {
            state: context.create_state()?,
            context,
            padded: Vec::new(),
            style: None,
        };
        // The first run compiles GPU shaders. Do that before anyone is talking.
        for quality in [Quality::Draft, Quality::Final] {
            recognizer.transcribe(&[], "en", quality)?;
        }
        Ok(recognizer)
    }

    /// Determines the language spoken in up to 30 seconds of audio.
    ///
    /// Speech that could be either is more likely in one of the `expected` languages.
    /// Also returns how probable the language is, judging by the audio alone.
    pub fn detect_language(
        &mut self,
        samples: &[f32],
        expected: &[&'static str],
    ) -> Result<(&'static str, f32)> {
        let audio = padded(samples, &mut self.padded);
        self.state.pcm_to_mel(audio, THREADS as usize)?;
        let (_, probabilities) = self.state.lang_detect(0, THREADS as usize)?;
        (0..)
            .zip(probabilities)
            .filter_map(|(id, probability)| {
                let language = whisper_rs::get_lang_str(id)?;
                let is_expected = expected.contains(&language);
                let weight = if is_expected { EXPECTED_WEIGHT } else { 1. };
                Some((language, probability, probability * weight))
            })
            .max_by(|(.., a), (.., b)| a.total_cmp(b))
            .map(|(language, probability, _)| (language, probability))
            .context("the speech model does not know any languages")
    }

    /// Transcribes up to 30 seconds of speech in a known language.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        language: &'static str,
        quality: Quality,
    ) -> Result<Transcript> {
        if self
            .style
            .as_ref()
            .is_none_or(|(known, _)| *known != language)
        {
            let tokens = self
                .context
                .tokenize(style_example(language), MAX_STYLE_TOKENS)?;
            self.style = Some((language, tokens));
        }
        let style = self.style.as_ref().map_or(&[][..], |(_, tokens)| tokens);
        let audio = padded(samples, &mut self.padded);

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(THREADS);
        params.set_language(Some(language));
        params.set_tokens(style);
        params.set_no_context(true);
        params.set_token_timestamps(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        let positions = audio.len() * POSITIONS_PER_SECOND / SAMPLE_RATE as usize;
        if quality == Quality::Draft && positions < DRAFT_POSITIONS {
            params.set_audio_ctx(DRAFT_POSITIONS as i32);
            // With a shortened context the model does not notice the end of the
            // audio and would start over.
            params.set_single_segment(true);
        }
        if quality == Quality::Draft {
            // Retrying a doubtful result costs more than the next draft.
            params.set_temperature_inc(0.);
        }
        self.state.full(params, audio)?;
        Ok(self.collect(samples.len()))
    }

    fn collect(&self, sample_count: usize) -> Transcript {
        let to_sample = |centiseconds: i64| {
            let position = usize::try_from(centiseconds).unwrap_or(0) * SAMPLE_RATE as usize / 100;
            position.min(sample_count)
        };
        let end_of_text = self.context.token_eot();
        let first_marker = self.context.token_beg();
        let mut bytes = Vec::new();
        let mut tokens: Vec<Token> = Vec::new();
        for segment in self.state.as_iter().filter(|segment| !is_noise(segment)) {
            // Set after a marker, which also tells when the next token starts.
            let mut marked = None;
            for token in (0..segment.n_tokens()).filter_map(|index| segment.get_token(index)) {
                let id = token.token_id();
                if id >= first_marker {
                    let time = to_sample(i64::from(id - first_marker) * MARKER_CENTISECONDS);
                    if let (None, Some(last)) = (marked, tokens.last_mut()) {
                        last.end = time;
                        last.is_end_marked = true;
                    }
                    marked = Some(time);
                }
                if id >= end_of_text {
                    continue;
                }
                // Characters may be split across tokens, so join before decoding.
                bytes.extend_from_slice(token.to_bytes().unwrap_or_default());
                let data = token.token_data();
                tokens.push(Token {
                    text_end: bytes.len(),
                    start: marked.take().unwrap_or_else(|| to_sample(data.t0)),
                    end: to_sample(data.t1),
                    is_end_marked: false,
                });
            }
        }
        let text = String::from_utf8(bytes)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned());
        Transcript { text, tokens }
    }
}

/// Extends `samples` with silence to the minimum length, if necessary.
fn padded<'a>(samples: &'a [f32], buffer: &'a mut Vec<f32>) -> &'a [f32] {
    if samples.len() >= MIN_SAMPLES {
        return samples;
    }
    buffer.clear();
    buffer.extend_from_slice(samples);
    buffer.resize(MIN_SAMPLES, 0.);
    buffer
}

/// Text in the style the transcript should have. Without it, Whisper tends to
/// leave out punctuation in these languages, and sentences could not be told apart.
/// The question and exclamation marks are narrow on purpose: Whisper composes wide
/// ones from several tokens and sometimes gets them wrong.
fn style_example(language: &str) -> &'static str {
    match language {
        "zh" => "你好，今天天气很好。我们去公园吧?好的，走吧!",
        "yue" => "你好，今日天氣好好。我哋去公園好唔好?好呀，走啦!",
        "ja" => "こんにちは、今日はいい天気ですね。公園に行きましょうか?はい、行きましょう!",
        _ => "",
    }
}

/// Whisper describes sounds in brackets, and tends to make up text in silence.
fn is_noise(segment: &whisper_rs::WhisperSegment<'_>) -> bool {
    const LIKELY_SILENCE: f32 = 0.6;
    let text = segment.to_str_lossy().unwrap_or_default();
    let text = text.trim();
    let is_description = [('[', ']'), ('(', ')'), ('*', '*'), ('♪', '♪')]
        .into_iter()
        .any(|(open, close)| text.starts_with(open) && text.ends_with(close));
    is_description || segment.no_speech_probability() > LIKELY_SILENCE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(tokens: &[(&str, usize, usize)]) -> Transcript {
        let mut transcript = Transcript::default();
        for &(text, start, end) in tokens {
            transcript.text.push_str(text);
            transcript.tokens.push(Token {
                text_end: transcript.text.len(),
                start,
                end,
                is_end_marked: false,
            });
        }
        transcript
    }

    #[test]
    fn sentences_know_when_they_were_spoken() {
        let transcript = transcript(&[
            (" Hi", 0, 10),
            (" there", 10, 20),
            (".", 20, 22),
            (" Bye", 30, 40),
        ]);
        assert_eq!(
            transcript.sentences(),
            [
                Sentence {
                    text: "Hi there.",
                    start: 0,
                    end: 22,
                    is_complete: true,
                    is_end_marked: false,
                },
                Sentence {
                    text: "Bye",
                    start: 30,
                    end: 40,
                    is_complete: false,
                    is_end_marked: false,
                },
            ]
        );
    }

    #[test]
    fn stray_punctuation_is_not_a_sentence() {
        assert!(
            transcript(&[(" ...", 0, 1), (" -", 1, 2)])
                .sentences()
                .is_empty()
        );
        assert!(Transcript::default().sentences().is_empty());
    }
}

//! Telling speakers apart by the sound of their voice.

use std::path::Path;

use anyhow::{Context as _, Result};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};

use crate::audio::SAMPLE_RATE;

/// Similarity above which two voices count as the same speaker. Measured on
/// recorded conversations: the same voice scores 0.75 or more, others up to 0.57.
const SAME_SPEAKER: f32 = 0.6;
/// Similarity below which two voices are clearly different. In between, short
/// remarks go to the closest speaker, as their similarity varies a lot.
const DIFFERENT_SPEAKER: f32 = 0.4;
/// Speech needed before an unmistakably different voice adds a new speaker.
const RELIABLE_SECONDS: f32 = 1.5;
/// Speech needed before a somewhat different voice adds a new speaker.
const CONCLUSIVE_SECONDS: f32 = 4.;

/// A speaker within a session, numbered in order of appearance from zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpeakerId(pub usize);

/// Turns speech into a vector that is characteristic of the voice.
pub struct VoiceEncoder(SpeakerEmbeddingExtractor);

impl VoiceEncoder {
    pub fn load(model: &Path) -> Result<Self> {
        SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
            model: Some(model.to_string_lossy().into_owned()),
            num_threads: 2,
            ..Default::default()
        })
        .map(Self)
        .context("could not load the speaker model")
    }

    /// Returns `None` if `samples` are too short to say anything about the voice.
    pub fn encode(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let stream = self.0.create_stream()?;
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        stream.input_finished();
        self.0
            .is_ready(&stream)
            .then(|| self.0.compute(&stream))
            .flatten()
            .and_then(normalized)
    }
}

/// Assigns voices to speakers, adding speakers as new voices appear.
#[derive(Default)]
pub struct SpeakerTracker {
    speakers: Vec<Voice>,
}

struct Voice {
    /// Duration-weighted sum of the speaker's embeddings. Only its direction matters.
    sum: Vec<f32>,
}

impl SpeakerTracker {
    /// Finds who a normalized `embedding` of `seconds` of speech belongs to.
    ///
    /// Returns `None` if the remark is too short to attribute with confidence.
    pub fn identify(&mut self, embedding: &[f32], seconds: f32) -> Option<SpeakerId> {
        let closest = self
            .speakers
            .iter()
            .map(|speaker| speaker.similarity(embedding))
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b));
        let is_reliable = seconds >= RELIABLE_SECONDS;

        match closest {
            Some((index, similarity)) if similarity >= SAME_SPEAKER => {
                if is_reliable {
                    self.speakers[index].learn(embedding, seconds);
                }
                Some(SpeakerId(index))
            }
            Some((index, similarity))
                if similarity >= DIFFERENT_SPEAKER && seconds < CONCLUSIVE_SECONDS =>
            {
                Some(SpeakerId(index))
            }
            _ if is_reliable => Some(self.add(embedding, seconds)),
            _ => None,
        }
    }

    fn add(&mut self, embedding: &[f32], seconds: f32) -> SpeakerId {
        let mut voice = Voice {
            sum: vec![0.; embedding.len()],
        };
        voice.learn(embedding, seconds);
        self.speakers.push(voice);
        SpeakerId(self.speakers.len() - 1)
    }
}

impl Voice {
    fn similarity(&self, embedding: &[f32]) -> f32 {
        dot(&self.sum, embedding) / dot(&self.sum, &self.sum).sqrt()
    }

    fn learn(&mut self, embedding: &[f32], seconds: f32) {
        for (sum, value) in self.sum.iter_mut().zip(embedding) {
            *sum += value * seconds;
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn normalized(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    let length = dot(&vector, &vector).sqrt();
    if !length.is_normal() {
        return None;
    }
    vector.iter_mut().for_each(|value| *value /= length);
    Some(vector)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: [f32; 3] = [1., 0., 0.];
    const BOB: [f32; 3] = [0., 1., 0.];
    /// Resembles Alice, but not closely.
    const MAYBE_ALICE: [f32; 3] = [0.5, 0., 0.866];

    #[test]
    fn voices_keep_their_number() {
        let mut tracker = SpeakerTracker::default();
        assert_eq!(tracker.identify(&ALICE, 2.), Some(SpeakerId(0)));
        assert_eq!(tracker.identify(&BOB, 2.), Some(SpeakerId(1)));
        assert_eq!(tracker.identify(&[0.9, 0.436, 0.], 2.), Some(SpeakerId(0)));
    }

    #[test]
    fn short_remarks_never_add_speakers() {
        let mut tracker = SpeakerTracker::default();
        assert_eq!(tracker.identify(&ALICE, 0.5), None);
        tracker.identify(&ALICE, 2.);
        assert_eq!(tracker.identify(&BOB, 0.5), None);
        assert_eq!(tracker.identify(&MAYBE_ALICE, 0.5), Some(SpeakerId(0)));
    }

    #[test]
    fn similar_voices_need_more_evidence() {
        let mut tracker = SpeakerTracker::default();
        tracker.identify(&ALICE, 2.);
        assert_eq!(tracker.identify(&MAYBE_ALICE, 2.), Some(SpeakerId(0)));
        assert_eq!(tracker.identify(&MAYBE_ALICE, 10.), Some(SpeakerId(1)));
    }

    #[test]
    fn silence_has_no_voice() {
        assert_eq!(normalized(vec![0., 0.]), None);
    }
}

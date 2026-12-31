//! Cutting a stream of audio into stretches of speech.

use std::collections::VecDeque;
use std::path::Path;

use anyhow::{Context as _, Result};
use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};

use crate::audio::SAMPLE_RATE;

/// The number of samples the detector looks at in one step.
pub const FRAME: usize = 512;
/// A pause this long ends an utterance. Shorter values react faster but cut
/// sentences apart where people hesitate.
const PAUSE_SECONDS: f32 = 0.55;
/// Audio kept from before speech was noticed, so that first sounds are not lost.
const LEAD_IN: usize = SAMPLE_RATE as usize * 2 / 5;
/// History the detector keeps internally. Unused here, as it is drained at once.
const DETECTOR_BUFFER_SECONDS: f32 = 60.;

/// Decides for each frame of audio whether someone is speaking.
pub trait DetectVoice {
    fn is_speech(&mut self, frame: &[f32]) -> bool;
    fn reset(&mut self);
}

/// The Silero voice activity model.
pub struct SileroDetector(VoiceActivityDetector);

impl SileroDetector {
    pub fn load(model: &Path) -> Result<Self> {
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(model.to_string_lossy().into_owned()),
                threshold: 0.5,
                min_silence_duration: PAUSE_SECONDS,
                min_speech_duration: 0.1,
                window_size: FRAME as i32,
                max_speech_duration: DETECTOR_BUFFER_SECONDS / 2.,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        };
        VoiceActivityDetector::create(&config, DETECTOR_BUFFER_SECONDS)
            .map(Self)
            .context("could not load the voice activity model")
    }
}

impl DetectVoice for SileroDetector {
    fn is_speech(&mut self, frame: &[f32]) -> bool {
        self.0.accept_waveform(frame);
        while !self.0.is_empty() {
            self.0.pop();
        }
        self.0.detected()
    }

    fn reset(&mut self) {
        self.0.reset();
    }
}

/// What a [`Segmenter`] noticed in the latest frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    Started,
    Ended,
}

/// Collects the audio of the current utterance.
pub struct Segmenter<D> {
    detector: D,
    pending: VecDeque<f32>,
    /// While nobody speaks, the most recent audio. Otherwise, the utterance so far.
    audio: Vec<f32>,
    /// Samples since the start of the stream that came before `audio`.
    position: usize,
    is_speaking: bool,
}

impl<D: DetectVoice> Segmenter<D> {
    pub fn new(detector: D) -> Self {
        Self {
            detector,
            pending: VecDeque::new(),
            audio: Vec::new(),
            position: 0,
            is_speaking: false,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.pending.extend(samples);
    }

    /// Processes queued audio up to the next boundary, or `None` once it ran out.
    pub fn advance(&mut self) -> Option<Boundary> {
        while self.pending.len() >= FRAME {
            let frame: Vec<f32> = self.pending.drain(..FRAME).collect();
            let is_speech = self.detector.is_speech(&frame);
            self.audio.extend_from_slice(&frame);
            let boundary = match (self.is_speaking, is_speech) {
                (false, true) => Some(Boundary::Started),
                (true, false) => Some(Boundary::Ended),
                (false, false) => {
                    let excess = self.audio.len().saturating_sub(LEAD_IN);
                    self.audio.drain(..excess);
                    self.position += excess;
                    None
                }
                (true, true) => None,
            };
            self.is_speaking = is_speech;
            if boundary.is_some() {
                return boundary;
            }
        }
        None
    }

    pub fn is_speaking(&self) -> bool {
        self.is_speaking
    }

    /// Where the utterance starts, in samples since the start of the stream.
    pub fn position(&self) -> usize {
        self.position
    }

    /// The utterance so far.
    pub fn utterance(&self) -> &[f32] {
        &self.audio
    }

    /// Removes and returns the first `count` samples of the utterance.
    pub fn take(&mut self, count: usize) -> Vec<f32> {
        let rest = self.audio.split_off(count.min(self.audio.len()));
        self.position += self.audio.len();
        std::mem::replace(&mut self.audio, rest)
    }

    pub fn reset(&mut self) {
        self.detector.reset();
        self.pending.clear();
        self.audio.clear();
        self.position = 0;
        self.is_speaking = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Loudness;

    impl DetectVoice for Loudness {
        fn is_speech(&mut self, frame: &[f32]) -> bool {
            frame[0] > 0.5
        }
        fn reset(&mut self) {}
    }

    #[test]
    fn utterances_include_their_lead_in() {
        let mut segmenter = Segmenter::new(Loudness);
        segmenter.push(&vec![0.; SAMPLE_RATE as usize]);
        assert_eq!(segmenter.advance(), None);
        assert!(segmenter.utterance().len() <= LEAD_IN);

        segmenter.push(&vec![1.; FRAME * 4]);
        segmenter.push(&vec![0.; FRAME * 2]);
        assert_eq!(segmenter.advance(), Some(Boundary::Started));
        assert!(segmenter.is_speaking());
        assert_eq!(segmenter.advance(), Some(Boundary::Ended));
        assert!(!segmenter.is_speaking());

        let position = segmenter.position();
        let utterance = segmenter.take(usize::MAX);
        assert_eq!(segmenter.position(), position + utterance.len());
        assert_eq!(utterance[0], 0.);
        assert_eq!(
            utterance.iter().filter(|sample| **sample == 1.).count(),
            FRAME * 4
        );
        assert_eq!(segmenter.advance(), None);
    }

    #[test]
    fn incomplete_frames_wait_for_more_audio() {
        let mut segmenter = Segmenter::new(Loudness);
        segmenter.push(&vec![1.; FRAME - 1]);
        assert_eq!(segmenter.advance(), None);
        segmenter.push(&[1.]);
        assert_eq!(segmenter.advance(), Some(Boundary::Started));
    }
}

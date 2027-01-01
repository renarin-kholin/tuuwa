//! Telling speakers apart with NVIDIA's Nemotron 3 Diarization model.
//!
//! The model listens continuously and says who of up to eight speakers is active
//! at any time, even if several are. To recognize them later on, it is shown
//! excerpts of what they said before. Choosing those follows the reference
//! implementation in sherpa-onnx, which has no Rust interface for it yet.

use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use ort::session::Session;
use ort::value::TensorRef;

/// The most speakers the model can tell apart.
pub const MAX_SPEAKERS: usize = 8;
/// Samples per frame of the result.
pub const FRAME: usize = 160;

/// How active each speaker is during one frame, from zero to one.
pub type Activity = [f32; MAX_SPEAKERS];

/// The runtime that the other speech models bring along.
const RUNTIME: &str = if cfg!(target_os = "windows") {
    "onnxruntime.dll"
} else if cfg!(target_os = "macos") {
    "@rpath/libonnxruntime.dylib"
} else {
    "libonnxruntime.so"
};
const THREADS: usize = 4;

const FFT: usize = 512;
const FFT_WINDOW: usize = 400;
const PREEMPHASIS: f32 = 0.97;
/// Length of an embedding, which describes one step.
const EMBEDDING: usize = 512;
/// Frames per step.
const STEP: usize = 8;
/// Steps analyzed at once, and steps after them that the model may look at.
const CHUNK: usize = 9;
const LOOKAHEAD: usize = 4;
/// Steps kept as excerpts of all speakers.
const EXCERPTS: usize = 264;
/// Latest steps kept in full before some of them become excerpts.
const RECENT: usize = 264;
/// Latest steps considered for the excerpts at once.
const UPDATE: usize = 222;
/// Audio kept from before a chunk, in whole frames.
const HISTORY: usize = (FFT / 2 / FRAME + 1) * FRAME;

pub struct Diarizer {
    session: Session,
    memory: Memory,
    /// Audio that is still needed. Analyzed up to `offset`.
    audio: Vec<f32>,
    offset: usize,
}

impl Diarizer {
    pub fn load(model: &Path) -> Result<Self> {
        let environment = ort::init_from(RUNTIME)?.build()?;
        let session = Session::builder(&environment)?
            .with_intra_threads(THREADS)
            .map_err(ort::Error::<()>::from)?
            .commit_from_file(model)
            .context("could not load the speaker model")?;
        Ok(Self {
            session,
            memory: Memory::default(),
            audio: Vec::new(),
            offset: 0,
        })
    }

    /// Starts over with new audio, but still recognizes earlier speakers.
    pub fn restart(&mut self) {
        self.audio.clear();
        self.offset = 0;
    }

    pub fn forget_speakers(&mut self) {
        self.memory = Memory::default();
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.audio.extend_from_slice(samples);
    }

    /// Analyzes the next stretch of audio, or returns `None` if there is not enough.
    ///
    /// Results lag about a second behind the audio. With `is_end`, all of the
    /// remaining audio is analyzed.
    pub fn advance(&mut self, is_end: bool) -> Result<Option<Vec<Activity>>> {
        let window = if self.offset == 0 {
            // The first window is centered on its first sample.
            ((CHUNK + LOOKAHEAD) * STEP - 1) * FRAME + FFT_WINDOW / 2
        } else {
            (CHUNK + LOOKAHEAD) * STEP * FRAME + FFT_WINDOW - FFT / 2
        };
        let available = (self.audio.len() - self.offset).min(window);
        let is_full = available == window;
        let frames = available / FRAME;
        if frames == 0 || !(is_full || is_end) {
            return Ok(None);
        }
        let committed = if is_full { CHUNK * STEP } else { frames };

        let history = self.offset.min(HISTORY);
        let samples = &self.audio[self.offset - history..self.offset + available];
        let input = prepare(samples, history / FRAME, frames);
        let activities = self.analyze(&input, frames, committed, is_full)?;

        self.offset += committed * FRAME;
        let excess = self.offset.saturating_sub(HISTORY);
        self.audio.drain(..excess);
        self.offset -= excess;
        Ok(Some(activities))
    }

    fn analyze(
        &mut self,
        input: &[f32],
        frames: usize,
        committed: usize,
        remember: bool,
    ) -> Result<Vec<Activity>> {
        let context = self.memory.len();
        let outputs = self.session.run(ort::inputs![
            TensorRef::from_array_view(([1, input.len()], input))?,
            TensorRef::from_array_view(([0_usize; 0], &[frames as i64][..]))?,
            TensorRef::from_array_view((
                [1, context, EMBEDDING],
                self.memory.steps.as_flattened()
            ))?,
            TensorRef::from_array_view(([0_usize; 0], &[context as i64][..]))?,
        ])?;
        let (_, logits) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, embeddings) = outputs[1].try_extract_tensor::<f32>()?;
        let (_, silence) = outputs[2].try_extract_tensor::<f32>()?;
        let activities: Vec<Activity> = logits
            .as_chunks()
            .0
            .iter()
            .map(|logits: &Activity| logits.map(|logit| 1. / (1. + (-logit).exp())))
            .collect();
        let (embeddings, _) = embeddings.as_chunks::<EMBEDDING>();
        let silence = silence.as_array().context("unexpected model output")?;
        ensure!(
            activities.len() >= context * STEP + committed && embeddings.len() >= context,
            "unexpected model output"
        );

        let result = activities[context * STEP..][..committed].to_vec();
        if remember {
            self.memory.update(embeddings, &activities, silence);
        }
        Ok(result)
    }
}

/// Applies the filter the model expects, and pads the audio to whole windows.
fn prepare(samples: &[f32], first_frame: usize, frames: usize) -> Vec<f32> {
    // Windows are centered on their frame, so the first may start before the audio.
    let start = (first_frame * FRAME) as isize - (FFT / 2) as isize;
    let length = (frames - 1) * FRAME + FFT;
    (start..start + length as isize)
        .map(|index| {
            let Ok(index) = usize::try_from(index) else {
                return 0.;
            };
            let previous = index
                .checked_sub(1)
                .map_or(0., |index| samples[index.min(samples.len() - 1)]);
            samples
                .get(index)
                .map_or(0., |sample| sample - PREEMPHASIS * previous)
        })
        .collect()
}

type Embedding = [f32; EMBEDDING];

/// What the model is shown of the past: excerpts first, then everything recent.
#[derive(Default)]
struct Memory {
    steps: Vec<Embedding>,
    /// How many of the steps are excerpts.
    excerpts: usize,
    /// Who was active during the excerpts, once they had to be chosen.
    activities: Vec<Activity>,
}

impl Memory {
    fn len(&self) -> usize {
        self.steps.len()
    }

    /// Adds the latest chunk. `embeddings` and `activities` cover all of the
    /// current steps, followed by the new ones.
    fn update(&mut self, embeddings: &[Embedding], activities: &[Activity], silence: &Embedding) {
        let end = self.len() + CHUNK;
        let recent = end - self.excerpts;
        if recent <= RECENT {
            self.steps.extend_from_slice(&embeddings[self.len()..end]);
            return;
        }
        let candidates = self.excerpts + recent.min(UPDATE.max(recent - RECENT));
        if candidates <= EXCERPTS {
            self.steps = embeddings[..end].to_vec();
            self.excerpts = candidates;
            return;
        }

        let mut known = std::mem::take(&mut self.activities);
        for step in known.len()..candidates {
            let frames = &activities[step * STEP..(step + 1) * STEP];
            known.push(std::array::from_fn(|speaker| {
                frames.iter().map(|frame| frame[speaker]).sum::<f32>() / STEP as f32
            }));
        }
        let chosen = choose_excerpts(&known);
        self.activities = chosen
            .iter()
            .map(|step| step.map_or([0.; MAX_SPEAKERS], |step| known[step]))
            .collect();
        self.steps = chosen
            .iter()
            .map(|step| step.map_or(*silence, |step| embeddings[step]))
            .chain(embeddings[candidates..end].iter().copied())
            .collect();
        self.excerpts = EXCERPTS;
    }
}

/// Chooses the steps that characterize each speaker best, grouped by speaker.
/// `None` stands for silence, which separates the speakers.
fn choose_excerpts(activities: &[Activity]) -> Vec<Option<usize>> {
    /// Excerpts each speaker gets if all of them speak, leaving one for silence.
    const SHARE: usize = EXCERPTS / MAX_SPEAKERS - 1;
    const BOOST: f32 = std::f32::consts::LN_2;
    const RECENCY: f32 = 0.05;

    let descending = |a: &(f32, usize, usize), b: &(f32, usize, usize)| {
        b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2)))
    };
    let silence = activities.len();
    let mut scores = Vec::new();
    for speaker in 0..MAX_SPEAKERS {
        // Steps are best if the speaker is clearly active and nobody else is.
        let mut own: Vec<(f32, usize, usize)> = activities
            .iter()
            .enumerate()
            .filter(|(_, activity)| activity[speaker] > 0.5)
            .map(|(step, activity)| {
                let others: f32 = activity
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != speaker)
                    .map(|(_, other)| (1. - other).max(0.25).ln())
                    .sum();
                (activity[speaker].ln() + others + BOOST, speaker, step)
            })
            .collect();
        let clear = own.iter().filter(|(score, ..)| *score > 0.).count();
        if clear >= SHARE / 2 {
            own.retain(|(score, ..)| *score > 0.);
        }
        for (score, _, step) in &mut own {
            if *step >= EXCERPTS {
                *score += RECENCY;
            }
        }
        // Make sure that quiet speakers get their share, too.
        own.sort_by(descending);
        for (rank, (score, ..)) in own.iter_mut().enumerate() {
            if rank < SHARE * 3 / 4 {
                *score += 2. * BOOST;
            }
            if rank < SHARE * 3 / 2 {
                *score += BOOST;
            }
        }
        scores.extend(own);
        scores.push((f32::INFINITY, speaker, silence));
    }
    scores.sort_by(descending);
    scores.truncate(EXCERPTS);
    scores.sort_by_key(|(_, speaker, step)| (*speaker, *step));

    let mut chosen: Vec<_> = scores
        .into_iter()
        .map(|(_, _, step)| (step != silence).then_some(step))
        .collect();
    chosen.resize(EXCERPTS, None);
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(speaker: usize) -> Activity {
        std::array::from_fn(|other| if other == speaker { 0.95 } else { 0.01 })
    }

    #[test]
    fn everyone_is_remembered() {
        // One speaker talks almost all the time.
        let mut activities = vec![active(0); 400];
        activities[100..110].fill(active(1));
        let chosen = choose_excerpts(&activities);
        assert_eq!(chosen.len(), EXCERPTS);
        let of_second = chosen
            .iter()
            .flatten()
            .filter(|step| (100..110).contains(*step));
        assert_eq!(of_second.count(), 10);
    }

    #[test]
    fn silence_fills_the_rest() {
        let chosen = choose_excerpts(&vec![active(3); 20]);
        assert_eq!(chosen.iter().flatten().count(), 20);
        assert_eq!(chosen.len(), EXCERPTS);
    }

    #[test]
    fn memory_does_not_grow_forever() {
        let mut memory = Memory::default();
        let silence = [0.; EMBEDDING];
        for _ in 0..200 {
            let steps = memory.len() + CHUNK + LOOKAHEAD;
            let embeddings = vec![[1.; EMBEDDING]; steps];
            let activities = vec![active(0); steps * STEP];
            memory.update(&embeddings, &activities, &silence);
            assert!(memory.len() <= EXCERPTS + RECENT);
        }
        assert_eq!(memory.excerpts, EXCERPTS);
        assert_eq!(memory.activities.len(), EXCERPTS);
    }

    #[test]
    fn audio_is_padded_to_whole_windows() {
        let prepared = prepare(&[1.; 1_000], 0, 4);
        assert_eq!(prepared.len(), 3 * FRAME + FFT);
        assert_eq!(prepared[FFT / 2 - 1], 0.);
        assert_eq!(prepared[FFT / 2], 1.);
        assert!((prepared[FFT / 2 + 1] - 0.03).abs() < 1e-6);
    }
}

//! Finding out who said a sentence.
//!
//! Speakers are detected on a thread of their own, which lags about a second
//! behind the audio. A sentence therefore gets its speaker as soon as possible,
//! and a correction once everything was heard.

use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use tracing::error;

use super::diarizer::{Activity, Diarizer, FRAME, MAX_SPEAKERS};
use crate::audio::SAMPLE_RATE;

/// Someone taking part in the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    /// The person using the application, heard through their own microphone.
    User,
    /// Someone else, numbered in order of appearance from zero.
    Other(usize),
}

enum Command {
    /// Begins a session, which is what the results that follow belong to.
    Start {
        session: u64,
        forget_speakers: bool,
    },
    Audio(Vec<f32>),
    /// Asks for the results of all remaining audio.
    Finish,
}

enum Report {
    Heard { session: u64, frames: Vec<Activity> },
    Finished { session: u64 },
}

/// Listens to the conversation in the background to know who speaks when.
pub struct SpeakerTracker {
    commands: Sender<Command>,
    reports: Receiver<Report>,
    session: u64,
    /// Who was active in each frame of the session.
    frames: Vec<Activity>,
    /// The number given to each of the speakers the model tells apart.
    numbers: [Option<usize>; MAX_SPEAKERS],
    /// For how many frames each of them was heard, over all sessions.
    heard: [usize; MAX_SPEAKERS],
}

/// One of the speakers the model tells apart, who may turn out to be mere noise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Voice(usize);

/// Speech after which a voice counts as a speaker. Noise is sometimes mistaken for
/// a new voice, but only for a moment.
const MIN_HEARD: usize = 2 * SAMPLE_RATE as usize / FRAME;

impl SpeakerTracker {
    pub fn load(model: &Path) -> Result<Self> {
        let diarizer = Diarizer::load(model)?;
        let (commands, command_queue) = mpsc::channel();
        let (report_sender, reports) = mpsc::channel();
        thread::Builder::new()
            .name("speakers".into())
            .spawn(move || {
                if let Err(error) = run(diarizer, &command_queue, &report_sender) {
                    // Sentences then remain without a speaker.
                    error!("speaker detection failed: {error:#}");
                }
            })
            .context("could not start the speaker thread")?;
        Ok(Self {
            commands,
            reports,
            session: 0,
            frames: Vec::new(),
            numbers: [None; MAX_SPEAKERS],
            heard: [0; MAX_SPEAKERS],
        })
    }

    pub fn start(&mut self, forget_speakers: bool) {
        self.session += 1;
        self.frames.clear();
        if forget_speakers {
            self.numbers = [None; MAX_SPEAKERS];
            self.heard = [0; MAX_SPEAKERS];
        }
        self.send(Command::Start {
            session: self.session,
            forget_speakers,
        });
    }

    pub fn push(&self, samples: &[f32]) {
        self.send(Command::Audio(samples.to_vec()));
    }

    /// Takes in what was found out since the last call.
    pub fn poll(&mut self) {
        while let Ok(report) = self.reports.try_recv() {
            self.accept(report);
        }
    }

    /// Waits until everything pushed in this session was heard.
    pub fn finish(&mut self) {
        self.send(Command::Finish);
        while let Ok(report) = self.reports.recv() {
            if self.accept(report) {
                return;
            }
        }
    }

    /// Whether the audio up to sample `end` was heard.
    pub fn has_heard(&self, end: usize) -> bool {
        end.div_ceil(FRAME) <= self.frames.len()
    }

    /// Whose voice was heard during `samples`, judging by what is known so far.
    pub fn voice(&self, samples: Range<usize>) -> Option<Voice> {
        most_active(&self.frames, samples).map(Voice)
    }

    /// Who a voice belongs to, or `None` if it was not heard for long enough yet.
    pub fn speaker(&mut self, Voice(slot): Voice) -> Option<Speaker> {
        if self.numbers[slot].is_none() && self.heard[slot] >= MIN_HEARD {
            self.numbers[slot] = Some(self.numbers.iter().flatten().count());
        }
        self.numbers[slot].map(Speaker::Other)
    }

    fn accept(&mut self, report: Report) -> bool {
        match report {
            Report::Heard { session, frames } if session == self.session => {
                for (slot, heard) in self.heard.iter_mut().enumerate() {
                    *heard += frames.iter().filter(|frame| frame[slot] > 0.5).count();
                }
                self.frames.extend(frames);
                false
            }
            Report::Heard { .. } => false,
            Report::Finished { session } => session == self.session,
        }
    }

    fn send(&self, command: Command) {
        // Fails only if speaker detection did, which was reported already.
        let _ = self.commands.send(command);
    }
}

fn run(
    mut diarizer: Diarizer,
    commands: &Receiver<Command>,
    reports: &Sender<Report>,
) -> Result<()> {
    let mut session = 0;
    while let Ok(command) = commands.recv() {
        let is_end = matches!(command, Command::Finish);
        match command {
            Command::Start {
                session: next,
                forget_speakers,
            } => {
                session = next;
                diarizer.restart();
                if forget_speakers {
                    diarizer.forget_speakers();
                }
            }
            Command::Audio(samples) => diarizer.push(&samples),
            Command::Finish => {}
        }
        while let Some(frames) = diarizer.advance(is_end)? {
            if reports.send(Report::Heard { session, frames }).is_err() {
                return Ok(());
            }
        }
        if is_end && reports.send(Report::Finished { session }).is_err() {
            return Ok(());
        }
    }
    Ok(())
}

/// Finds who of the speakers was most active during `samples`.
fn most_active(frames: &[Activity], samples: Range<usize>) -> Option<usize> {
    /// Average activity below which it is unclear whether anyone spoke.
    const MIN_ACTIVITY: f32 = 0.2;
    let end = samples.end.div_ceil(FRAME).min(frames.len());
    let frames = frames.get(samples.start / FRAME..end)?;
    let (slot, total) = (0..MAX_SPEAKERS)
        .map(|slot| (slot, frames.iter().map(|frame| frame[slot]).sum::<f32>()))
        .max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    (total > MIN_ACTIVITY * frames.len() as f32).then_some(slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(slots: &[usize]) -> Activity {
        std::array::from_fn(|slot| if slots.contains(&slot) { 0.9 } else { 0. })
    }

    #[test]
    fn the_most_active_speaker_said_it() {
        let mut frames = vec![active(&[2]); 30];
        // Someone interrupts briefly.
        frames.extend(vec![active(&[2, 5]); 10]);
        frames.extend(vec![active(&[5]); 40]);
        assert_eq!(most_active(&frames, 0..40 * FRAME), Some(2));
        assert_eq!(most_active(&frames, 40 * FRAME..80 * FRAME), Some(5));
    }

    #[test]
    fn silence_and_the_future_belong_to_nobody() {
        let frames = vec![active(&[]); 20];
        assert_eq!(most_active(&frames, 0..20 * FRAME), None);
        assert_eq!(most_active(&frames, 30 * FRAME..40 * FRAME), None);
        assert_eq!(most_active(&frames, 20 * FRAME..25 * FRAME), None);
    }
}

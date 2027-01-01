//! Capture for systems that have to be asked regularly which sources there are.
//!
//! One thread keeps track of the sources, and every capture has its own.

use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_channel::Sender;
use tracing::{debug, error, warn};

use super::system::{System, Target, capture};
use super::{AudioEvent, AudioSource, Chunk, SourceId, Track};

/// How often to look for new sources.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

impl SourceId {
    pub(super) fn of_process(id: u32) -> Self {
        Self(u64::from(id))
    }

    pub(super) fn of_device(id: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        // Process numbers only use the lower half.
        Self(hasher.finish() | 1 << 63)
    }
}

/// Receives what a capture thread hears.
pub(super) struct Feed {
    track: Track,
    sink: Sender<Chunk>,
    events: Sender<AudioEvent>,
    has_started: bool,
    is_refused: Arc<AtomicBool>,
}

impl Feed {
    /// Tells that the source could be opened.
    pub fn start(&mut self) {
        self.has_started = true;
        emit(&self.events, AudioEvent::Capturing(self.track));
    }

    pub fn push(&self, samples: Vec<f32>) {
        // Fails only while the session is shutting down.
        let _ = self.sink.try_send(Chunk {
            track: self.track,
            samples,
        });
    }

    /// Tells that the source cannot be captured, so that it is not tried again.
    fn refuse(&self, reason: String) {
        self.is_refused.store(true, Ordering::Relaxed);
        emit(&self.events, AudioEvent::CaptureFailed(self.track, reason));
    }
}

enum Command {
    Start {
        sources: Vec<(Track, SourceId)>,
        sink: Sender<Chunk>,
    },
    Stop,
    Quit,
}

/// Handle to the audio thread. Dropping it stops capture and joins the thread.
pub struct AudioService {
    commands: mpsc::Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl AudioService {
    /// Starts reporting sources to `events`.
    pub fn spawn(events: Sender<AudioEvent>) -> Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                if let Err(error) = run(&receiver, events.clone()) {
                    error!("audio thread failed: {error:#}");
                    emit(&events, AudioEvent::Disconnected(format!("{error:#}")));
                }
            })
            .context("could not start the audio thread")?;
        Ok(Self {
            commands,
            thread: Some(thread),
        })
    }

    /// Captures `sources` into `sink`, replacing any earlier capture.
    pub fn start(&self, sources: Vec<(Track, SourceId)>, sink: Sender<Chunk>) {
        self.send(Command::Start { sources, sink });
    }

    /// Stops capturing and drops the sink, which ends the speech pipeline.
    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            warn!("the audio thread is no longer running");
        }
    }
}

impl Drop for AudioService {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("the audio thread panicked");
        }
    }
}

fn run(commands: &mpsc::Receiver<Command>, events: Sender<AudioEvent>) -> Result<()> {
    let mut state = State {
        system: System::new().context("could not access the audio system")?,
        events,
        sources: Vec::new(),
        captures: Vec::new(),
    };
    loop {
        state.refresh();
        match commands.recv_timeout(REFRESH_INTERVAL) {
            Ok(Command::Start { sources, sink }) => state.start(sources, &sink),
            Ok(Command::Stop) => state.captures.clear(),
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

struct Capture {
    track: Track,
    source: AudioSource,
    sink: Sender<Chunk>,
    /// `None` while the source is gone.
    recording: Option<Recording>,
}

struct State {
    system: System,
    events: Sender<AudioEvent>,
    sources: Vec<(AudioSource, Target)>,
    captures: Vec<Capture>,
}

impl State {
    fn refresh(&mut self) {
        match self.system.find_sources() {
            Ok(mut sources) => {
                sources.sort_by(|(a, _), (b, _)| {
                    let key = |source: &AudioSource| {
                        (source.kind, source.name.to_lowercase(), source.id.0)
                    };
                    key(a).cmp(&key(b))
                });
                if sources != self.sources {
                    self.sources = sources;
                    let sources = self.sources.iter().map(|(source, _)| source.clone());
                    emit(&self.events, AudioEvent::SourcesChanged(sources.collect()));
                }
            }
            // Devices can disappear while they are being inspected.
            Err(error) => debug!("could not list the audio sources: {error:#}"),
        }
        self.check_captures();
    }

    /// Notices sources that disappeared, and continues with those that came back.
    fn check_captures(&mut self) {
        self.captures.retain(|capture| {
            capture
                .recording
                .as_ref()
                .is_none_or(|recording| !recording.is_refused.load(Ordering::Relaxed))
        });
        for index in 0..self.captures.len() {
            let capture = &mut self.captures[index];
            let is_available = self
                .sources
                .iter()
                .any(|(source, _)| source.id == capture.source.id);
            if let Some(recording) = &capture.recording
                && (!is_available || recording.is_over())
            {
                debug!("lost {}", capture.source.name);
                capture.recording = None;
                emit(&self.events, AudioEvent::SourceLost(capture.track));
            }
            if capture.recording.is_some() {
                continue;
            }
            let successor = self
                .sources
                .iter()
                .find(|(source, _)| source.is_successor_of(&capture.source));
            if let Some((source, target)) = successor {
                capture.source = source.clone();
                capture.recording = record(
                    capture.track,
                    target.clone(),
                    capture.sink.clone(),
                    self.events.clone(),
                );
            }
        }
    }

    fn start(&mut self, sources: Vec<(Track, SourceId)>, sink: &Sender<Chunk>) {
        self.captures.clear();
        for (track, id) in sources {
            let Some((source, target)) = self.sources.iter().find(|(source, _)| source.id == id)
            else {
                emit(
                    &self.events,
                    AudioEvent::CaptureFailed(track, "it is no longer available".into()),
                );
                continue;
            };
            debug!("listening to {} ({})", source.name, source.id);
            let recording = record(track, target.clone(), sink.clone(), self.events.clone());
            self.captures.push(Capture {
                track,
                source: source.clone(),
                sink: sink.clone(),
                recording,
            });
        }
    }
}

/// A thread that captures one source. Dropping it ends the thread.
struct Recording {
    stop: Arc<AtomicBool>,
    is_refused: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recording {
    /// Whether the source stopped delivering audio.
    fn is_over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("a capture thread panicked");
        }
    }
}

fn record(
    track: Track,
    target: Target,
    sink: Sender<Chunk>,
    events: Sender<AudioEvent>,
) -> Option<Recording> {
    let stop = Arc::new(AtomicBool::new(false));
    let is_refused = Arc::new(AtomicBool::new(false));
    let mut feed = Feed {
        track,
        sink,
        events: events.clone(),
        has_started: false,
        is_refused: Arc::clone(&is_refused),
    };
    let thread = thread::Builder::new().name("capture".into()).spawn({
        let stop = Arc::clone(&stop);
        move || {
            if let Err(error) = capture(&target, &mut feed, &stop) {
                warn!("capture ended: {error:#}");
                // Sources that fail later on were unplugged or closed.
                if !feed.has_started {
                    feed.refuse(format!("{error:#}"));
                }
            }
        }
    });
    match thread {
        Ok(thread) => Some(Recording {
            stop,
            is_refused,
            thread: Some(thread),
        }),
        Err(error) => {
            emit(&events, AudioEvent::CaptureFailed(track, error.to_string()));
            None
        }
    }
}

fn emit(events: &Sender<AudioEvent>, event: AudioEvent) {
    // Fails only while the application is shutting down.
    let _ = events.try_send(event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn processes_and_devices_have_different_ids() {
        assert_eq!(SourceId::of_process(7), SourceId(7));
        assert!(SourceId::of_device("{0.0.0}").0 > u64::from(u32::MAX));
        assert_ne!(SourceId::of_device("a"), SourceId::of_device("b"));
    }
}

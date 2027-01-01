//! Windows backend. One thread keeps track of sources, and every capture has its own.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use async_channel::Sender;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tracing::{debug, error, warn};
use wasapi::{
    AudioClient, DeviceEnumerator, Direction, SampleType, SessionState, StreamMode, WaveFormat,
};

use super::{AudioEvent, AudioSource, Chunk, SAMPLE_RATE, SourceId, SourceKind, Track};

/// How often to look for new sources. Windows only announces some of the changes.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// How long a source may deliver nothing before that counts as silence.
const SILENCE_AFTER: Duration = Duration::from_millis(100);
/// Length of the capture buffer in units of 100 nanoseconds.
const BUFFER_DURATION: i64 = 400_000;
const BYTES_PER_SAMPLE: usize = size_of::<f32>();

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
    windows_core::init_mta().context("could not access the audio system")?;
    let mut state = State {
        devices: DeviceEnumerator::new().context("could not access the audio system")?,
        processes: System::new(),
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

/// What to open in order to listen to a source.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A process and everything it started.
    Process(u32),
    Device {
        id: String,
        direction: Direction,
    },
}

impl Target {
    fn source_id(&self) -> SourceId {
        match self {
            Self::Process(id) => SourceId(u64::from(*id)),
            Self::Device { id, .. } => {
                let mut hasher = DefaultHasher::new();
                id.hash(&mut hasher);
                // Process numbers only use the lower half.
                SourceId(hasher.finish() | 1 << 63)
            }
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
    devices: DeviceEnumerator,
    processes: System,
    events: Sender<AudioEvent>,
    sources: Vec<(AudioSource, Target)>,
    captures: Vec<Capture>,
}

impl State {
    fn refresh(&mut self) {
        match self.find_sources() {
            Ok(sources) if sources != self.sources => {
                self.sources = sources;
                let sources = self.sources.iter().map(|(source, _)| source.clone());
                emit(&self.events, AudioEvent::SourcesChanged(sources.collect()));
            }
            Ok(_) => {}
            // Devices can disappear while they are being inspected.
            Err(error) => debug!("could not list the audio sources: {error:#}"),
        }
        self.check_captures();
    }

    fn find_sources(&mut self) -> Result<Vec<(AudioSource, Target)>> {
        let mut sources = Vec::new();
        let mut players = Vec::new();
        for (direction, kind) in [
            (Direction::Capture, SourceKind::Microphone),
            (Direction::Render, SourceKind::Output),
        ] {
            for device in &self.devices.get_device_collection(direction)? {
                let device = device?;
                let target = Target::Device {
                    id: device.get_id()?,
                    direction,
                };
                let source = AudioSource {
                    id: target.source_id(),
                    kind,
                    name: device.get_friendlyname()?,
                    detail: None,
                };
                sources.push((source, target));
                if kind == SourceKind::Output {
                    for session in &device
                        .get_iaudiosessionmanager()?
                        .get_audiosessionenumerator()?
                    {
                        let session = session?;
                        if session.get_state()? != SessionState::Expired {
                            players.push(session.get_process_id()?);
                        }
                    }
                }
            }
        }
        sources.extend(self.applications(&players));
        sources.sort_by(|(a, _), (b, _)| {
            (a.kind, a.name.to_lowercase(), a.id.0).cmp(&(b.kind, b.name.to_lowercase(), b.id.0))
        });
        Ok(sources)
    }

    /// The applications that the processes `players` belong to.
    fn applications(&mut self, players: &[u32]) -> Vec<(AudioSource, Target)> {
        self.processes.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        let processes: HashMap<u32, Process> = self
            .processes
            .processes()
            .iter()
            .map(|(id, process)| {
                let process = Process {
                    name: process.name().to_string_lossy().into_owned(),
                    parent: process.parent().map(Pid::as_u32),
                };
                (id.as_u32(), process)
            })
            .collect();
        let mut roots: Vec<_> = players
            .iter()
            // System sounds belong to process zero. Tuuwa itself makes no sound.
            .filter(|id| **id != 0 && **id != std::process::id())
            .filter_map(|id| application_root(*id, &processes))
            .collect();
        roots.sort_unstable();
        roots.dedup();
        roots
            .into_iter()
            .map(|id| {
                let target = Target::Process(id);
                let source = AudioSource {
                    id: target.source_id(),
                    kind: SourceKind::Application,
                    name: application_name(&processes[&id].name),
                    detail: None,
                };
                (source, target)
            })
            .collect()
    }

    /// Notices sources that disappeared, and continues with those that came back.
    fn check_captures(&mut self) {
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

struct Process {
    name: String,
    parent: Option<u32>,
}

/// Finds the process that started the others of the same application.
///
/// Browsers, for example, play audio in a process of its own.
fn application_root(mut id: u32, processes: &HashMap<u32, Process>) -> Option<u32> {
    let name = &processes.get(&id)?.name;
    // Numbers are used again, so parents could in theory form a circle.
    for _ in 0..processes.len() {
        let parent = processes[&id].parent.filter(|parent| {
            processes
                .get(parent)
                .is_some_and(|other| other.name == *name)
        });
        match parent {
            Some(parent) => id = parent,
            None => break,
        }
    }
    Some(id)
}

/// Turns the file name of a program into something readable.
fn application_name(file: &str) -> String {
    let name = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file);
    match name {
        "chrome" => "Google Chrome".into(),
        "msedge" => "Microsoft Edge".into(),
        "msedgewebview2" => "Web app".into(),
        "ms-teams" => "Microsoft Teams".into(),
        "vlc" => "VLC".into(),
        _ => {
            let mut chars = name.chars();
            let first = chars.next().map(char::to_uppercase);
            first.into_iter().flatten().chain(chars).collect()
        }
    }
}

/// A thread that captures one source. Dropping it ends the thread.
struct Recording {
    stop: Arc<AtomicBool>,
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
    let thread = thread::Builder::new().name("capture".into()).spawn({
        let stop = Arc::clone(&stop);
        let events = events.clone();
        move || {
            let mut has_started = false;
            let on_start = || {
                has_started = true;
                emit(&events, AudioEvent::Capturing(track));
            };
            if let Err(error) = capture(track, &target, &sink, &stop, on_start) {
                warn!("capture ended: {error:#}");
                // Sources that fail later on were unplugged or closed.
                if !has_started {
                    emit(
                        &events,
                        AudioEvent::CaptureFailed(track, format!("{error:#}")),
                    );
                }
            }
        }
    });
    match thread {
        Ok(thread) => Some(Recording {
            stop,
            thread: Some(thread),
        }),
        Err(error) => {
            emit(&events, AudioEvent::CaptureFailed(track, error.to_string()));
            None
        }
    }
}

/// Sends what `target` plays or records to `sink` until `stop` is set.
fn capture(
    track: Track,
    target: &Target,
    sink: &Sender<Chunk>,
    stop: &AtomicBool,
    on_start: impl FnOnce(),
) -> Result<()> {
    windows_core::init_mta()?;
    let mut client = match target {
        Target::Process(id) => AudioClient::new_application_loopback_client(*id, true).join()?,
        Target::Device { id, .. } => DeviceEnumerator::new()?
            .get_device(id)?
            .get_iaudioclient()?,
    };
    // Windows converts whatever the source produces to this format.
    let bits = BYTES_PER_SAMPLE * 8;
    let format = WaveFormat::new(bits, bits, SampleType::Float, SAMPLE_RATE as usize, 1, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: BUFFER_DURATION,
    };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let ready = client.set_get_eventhandle()?;
    let packets = client.get_audiocaptureclient()?;
    client.start_stream()?;
    on_start();

    let mut bytes = Vec::new();
    let mut last_audio = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        // Times out while nothing is played.
        let _ = ready.wait_for_event(SILENCE_AFTER.as_millis() as u32);
        let mut samples = Vec::new();
        while let Some(frames) = packets.get_next_packet_size()?.filter(|frames| *frames > 0) {
            bytes.resize(frames as usize * BYTES_PER_SAMPLE, 0);
            let (frames, _) = packets.read_from_device(&mut bytes)?;
            let (packet, _) = bytes[..frames as usize * BYTES_PER_SAMPLE].as_chunks();
            samples.extend(packet.iter().copied().map(f32::from_le_bytes));
        }
        if samples.is_empty() {
            // Outputs deliver nothing at all between sounds. Without the silence, the
            // last sentence would never end.
            let missing = last_audio.elapsed();
            if missing < SILENCE_AFTER {
                continue;
            }
            samples.resize((missing.as_secs_f32() * SAMPLE_RATE as f32) as usize, 0.);
        }
        last_audio = Instant::now();
        // Fails only while the session is shutting down.
        let _ = sink.try_send(Chunk { track, samples });
    }
    client.stop_stream()?;
    Ok(())
}

fn emit(events: &Sender<AudioEvent>, event: AudioEvent) {
    // Fails only while the application is shutting down.
    let _ = events.try_send(event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applications_are_found_by_their_first_process() {
        let process = |name: &str, parent| Process {
            name: name.into(),
            parent,
        };
        let processes = HashMap::from([
            (1, process("explorer.exe", None)),
            (2, process("chrome.exe", Some(1))),
            (3, process("chrome.exe", Some(2))),
            (4, process("chrome.exe", Some(3))),
        ]);
        assert_eq!(application_root(4, &processes), Some(2));
        assert_eq!(application_root(1, &processes), Some(1));
        assert_eq!(application_root(9, &processes), None);
    }

    #[test]
    fn program_names_are_readable() {
        assert_eq!(application_name("Discord.exe"), "Discord");
        assert_eq!(application_name("firefox.exe"), "Firefox");
        assert_eq!(application_name("msedge.exe"), "Microsoft Edge");
    }

    #[test]
    fn processes_and_devices_have_different_ids() {
        let device = Target::Device {
            id: "{0.0.0.00000000}".into(),
            direction: Direction::Render,
        };
        assert!(device.source_id().0 > u64::from(u32::MAX));
        assert_eq!(Target::Process(7).source_id(), SourceId(7));
    }
}

//! Finding and capturing sources on Windows, with WASAPI.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};
use wasapi::{
    AudioClient, DeviceEnumerator, Direction, SampleType, SessionState, StreamMode, WaveFormat,
};

use super::service::Feed;
use super::{AudioSource, SAMPLE_RATE, SourceId, SourceKind};

/// How long a source may deliver nothing before that counts as silence.
const SILENCE_AFTER: Duration = Duration::from_millis(100);
/// Length of the capture buffer in units of 100 nanoseconds.
const BUFFER_DURATION: i64 = 400_000;
const BYTES_PER_SAMPLE: usize = size_of::<f32>();

/// What to open in order to listen to a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A process and everything it started.
    Process(u32),
    Device(String),
}

/// The connection to the audio system. Belongs to the thread that created it.
pub struct System {
    devices: DeviceEnumerator,
    processes: sysinfo::System,
}

impl System {
    pub fn new() -> Result<Self> {
        windows_core::init_mta()?;
        Ok(Self {
            devices: DeviceEnumerator::new()?,
            processes: sysinfo::System::new(),
        })
    }

    /// Lists everything that can be captured at the moment.
    pub fn find_sources(&mut self) -> Result<Vec<(AudioSource, Target)>> {
        let mut sources = Vec::new();
        let mut players = Vec::new();
        for (direction, kind) in [
            (Direction::Capture, SourceKind::Microphone),
            (Direction::Render, SourceKind::Output),
        ] {
            for device in &self.devices.get_device_collection(direction)? {
                let device = device?;
                let id = device.get_id()?;
                let source = AudioSource {
                    id: SourceId::of_device(&id),
                    kind,
                    name: device.get_friendlyname()?,
                    detail: None,
                };
                sources.push((source, Target::Device(id)));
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
                let source = AudioSource {
                    id: SourceId::of_process(id),
                    kind: SourceKind::Application,
                    name: application_name(&processes[&id].name),
                    detail: None,
                };
                (source, Target::Process(id))
            })
            .collect()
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

/// Sends what `target` plays or records to `feed` until `stop` is set.
pub fn capture(target: &Target, feed: &mut Feed, stop: &AtomicBool) -> Result<()> {
    windows_core::init_mta()?;
    let mut client = match target {
        Target::Process(id) => AudioClient::new_application_loopback_client(*id, true).join()?,
        Target::Device(id) => DeviceEnumerator::new()?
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
    feed.start();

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
        feed.push(samples);
    }
    client.stop_stream()?;
    Ok(())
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
}

//! Finding and capturing sources on macOS, with Core Audio.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Result, bail};
use flexaudio::{Event, OutputFormat, StreamConfig};

use super::service::Feed;
use super::{AudioSource, SAMPLE_RATE, SourceId, SourceKind};

/// How often to fetch captured audio, which arrives in pieces of this length.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// What to open in order to listen to a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Process(u32),
    /// A microphone, or the one chosen in the system settings.
    Microphone(Option<String>),
    /// Everything that is played.
    Output,
}

pub struct System;

impl System {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    /// Lists everything that can be captured at the moment.
    pub fn find_sources(&mut self) -> Result<Vec<(AudioSource, Target)>> {
        let device = |kind, name: &str, target| {
            let source = AudioSource {
                id: SourceId::of_device(name),
                kind,
                name: name.to_owned(),
                detail: None,
            };
            (source, target)
        };
        let mut sources = vec![
            device(SourceKind::Output, "Everything you hear", Target::Output),
            // Always there, as the system only lists microphones once the user allowed
            // their use. Capturing this one asks for that.
            device(
                SourceKind::Microphone,
                "Default microphone",
                Target::Microphone(None),
            ),
        ];
        let microphones = flexaudio::devices().unwrap_or_default();
        sources.extend(
            microphones
                .into_iter()
                .filter(|microphone| !microphone.is_loopback)
                .map(|microphone| {
                    device(
                        SourceKind::Microphone,
                        &microphone.name,
                        Target::Microphone(Some(microphone.id)),
                    )
                }),
        );
        for process in flexaudio::processes()? {
            if process.is_output_active != Some(true) || process.pid == std::process::id() {
                continue;
            }
            let source = AudioSource {
                id: SourceId::of_process(process.pid),
                kind: SourceKind::Application,
                name: application_name(&process.name, process.bundle_id.as_deref()),
                detail: None,
            };
            sources.push((source, Target::Process(process.pid)));
        }
        Ok(sources)
    }
}

/// Names the application that a process belongs to.
///
/// Browsers, for example, play audio in a process of its own.
fn application_name(process: &str, bundle: Option<&str>) -> String {
    if bundle.is_some_and(|bundle| bundle.starts_with("com.apple.WebKit")) {
        return "Safari".into();
    }
    let name = process
        .split_once(" Helper")
        .map_or(process, |(name, _)| name);
    name.to_owned()
}

/// Sends what `target` plays or records to `feed` until `stop` is set.
pub fn capture(target: &Target, feed: &mut Feed, stop: &AtomicBool) -> Result<()> {
    let mut config = StreamConfig {
        output: OutputFormat {
            sample_rate: SAMPLE_RATE,
            channels: 1,
        },
        // Plays a sound to find out whether capturing is allowed.
        silence_probe: false,
        ..StreamConfig::default()
    };
    match target {
        Target::Process(id) => {
            config.kind = flexaudio::SourceKind::ProcessLoopback;
            config.target_pid = Some(*id);
        }
        Target::Microphone(id) => {
            config.kind = flexaudio::SourceKind::Mic;
            config.device_id.clone_from(id);
        }
        Target::Output => config.kind = flexaudio::SourceKind::SystemLoopback,
    }
    let mut stream = flexaudio::open(config)?;
    stream.start()?;
    feed.start();
    while !stop.load(Ordering::Relaxed) {
        while let Some(chunk) = stream.poll_chunk() {
            feed.push(chunk.data);
        }
        while let Some(event) = stream.poll_event() {
            match event {
                Event::PermissionDenied { detail, .. } => bail!(detail),
                Event::TerminalError { error } => return Err(error.into()),
                Event::DeviceLost => bail!("the device is gone"),
                event => tracing::debug!("{event:?}"),
            }
        }
        thread::sleep(POLL_INTERVAL);
    }
    stream.stop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_are_named_after_their_application() {
        assert_eq!(
            application_name("Google Chrome Helper", None),
            "Google Chrome"
        );
        assert_eq!(
            application_name("Discord Helper (Renderer)", None),
            "Discord"
        );
        assert_eq!(application_name("Music", Some("com.apple.Music")), "Music");
        assert_eq!(
            application_name("com.apple.WebKit.GPU", Some("com.apple.WebKit.GPU")),
            "Safari"
        );
    }
}

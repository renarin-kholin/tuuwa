use std::fmt;

/// Identifies a source for as long as it exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub(super) u64);

#[cfg(test)]
impl SourceId {
    pub fn new(serial: u64) -> Self {
        Self(serial)
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The kinds of source a user can listen to, in the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    /// Playback of a single application.
    Application,
    /// A microphone or another recording device.
    Microphone,
    /// Everything played through a speaker or headset.
    Output,
}

impl SourceKind {
    pub const ALL: [Self; 3] = [Self::Application, Self::Microphone, Self::Output];

    #[cfg(any(target_os = "linux", test))]
    pub(super) fn from_media_class(class: &str) -> Option<Self> {
        match class {
            "Stream/Output/Audio" => Some(Self::Application),
            "Audio/Source" | "Audio/Source/Virtual" | "Audio/Duplex" => Some(Self::Microphone),
            "Audio/Sink" => Some(Self::Output),
            _ => None,
        }
    }
}

/// Something that can be listened to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSource {
    pub id: SourceId,
    pub kind: SourceKind,
    /// The application or device name.
    pub name: String,
    /// What an application is playing, such as the title of a browser tab.
    pub detail: Option<String>,
}

impl AudioSource {
    #[cfg(any(target_os = "linux", test))]
    /// Builds a source from PipeWire node properties, or `None` for other nodes.
    pub(super) fn from_properties<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let get = |key| get(key).map(str::trim).filter(|value| !value.is_empty());
        let kind = SourceKind::from_media_class(get("media.class")?)?;
        let id = SourceId(get("object.serial")?.parse().ok()?);

        let device_name = || {
            get("node.description")
                .or(get("node.nick"))
                .or(get("node.name"))
        };
        let name = match kind {
            SourceKind::Application => get("application.name")
                .filter(|name| !is_generic_name(name))
                .or(get("application.process.binary"))
                .or_else(device_name),
            SourceKind::Microphone | SourceKind::Output => device_name(),
        }?;
        let detail = get("media.name")
            .filter(|title| kind == SourceKind::Application && !title.eq_ignore_ascii_case(name));

        Some(Self {
            id,
            kind,
            name: name.to_owned(),
            detail: detail.map(str::to_owned),
        })
    }

    /// Whether `other` is this source after it was stopped and started again.
    ///
    /// Browsers, for example, create a new stream every time playback resumes.
    pub fn is_successor_of(&self, other: &Self) -> bool {
        self.kind == other.kind && self.name == other.name
    }
}

#[cfg(any(target_os = "linux", test))]
/// Audio libraries that report their own name instead of the application's.
fn is_generic_name(name: &str) -> bool {
    matches!(name, "WEBRTC VoiceEngine" | "Chromium" | "ALSA plug-in")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(properties: &[(&str, &'static str)]) -> Option<AudioSource> {
        AudioSource::from_properties(|key| {
            properties
                .iter()
                .find_map(|(name, value)| (*name == key).then_some(*value))
        })
    }

    #[test]
    fn applications_show_what_they_play() {
        let source = source(&[
            ("media.class", "Stream/Output/Audio"),
            ("object.serial", "7"),
            ("application.name", "Firefox"),
            ("media.name", "Some video"),
        ])
        .unwrap();
        assert_eq!(source.kind, SourceKind::Application);
        assert_eq!(source.name, "Firefox");
        assert_eq!(source.detail.as_deref(), Some("Some video"));
    }

    #[test]
    fn library_names_are_replaced_by_the_program() {
        let source = source(&[
            ("media.class", "Stream/Output/Audio"),
            ("object.serial", "7"),
            ("application.name", "WEBRTC VoiceEngine"),
            ("application.process.binary", "Discord"),
        ])
        .unwrap();
        assert_eq!(source.name, "Discord");
    }

    #[test]
    fn devices_use_their_description() {
        let source = source(&[
            ("media.class", "Audio/Source"),
            ("object.serial", "7"),
            ("node.name", "alsa_input.usb"),
            ("node.description", "Desk microphone"),
            ("media.name", "ignored"),
        ])
        .unwrap();
        assert_eq!(source.name, "Desk microphone");
        assert_eq!(source.detail, None);
    }

    #[test]
    fn recording_streams_are_not_sources() {
        assert_eq!(
            source(&[
                ("media.class", "Stream/Input/Audio"),
                ("object.serial", "7"),
                ("application.name", "Recorder"),
            ]),
            None
        );
    }
}

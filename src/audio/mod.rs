//! Discovering and capturing audio from applications, microphones and outputs.

#[cfg(target_os = "linux")]
mod pipewire;
#[cfg(not(target_os = "linux"))]
mod service;
mod source;
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg(not(target_os = "linux"))]
mod system;

use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
pub use self::pipewire::AudioService;
#[cfg(not(target_os = "linux"))]
pub use self::service::AudioService;
pub use self::source::{AudioSource, SourceId, SourceKind};

/// Sample rate of all audio handed to the speech pipeline.
pub const SAMPLE_RATE: u32 = 16_000;

/// Which side of the conversation audio belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Track {
    /// What the user chose to follow. Any number of people may speak.
    Conversation,
    /// The user's own microphone.
    User,
}

impl Track {
    pub const ALL: [Self; 2] = [Self::Conversation, Self::User];
}

/// A run of mono samples at [`SAMPLE_RATE`].
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    pub track: Track,
    pub samples: Vec<f32>,
}

/// Something the audio service wants the application to know.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    /// The set of available sources changed.
    SourcesChanged(Vec<AudioSource>),
    /// Audio is flowing.
    Capturing(Track),
    /// The source of a track went away. Capture resumes when it comes back.
    SourceLost(Track),
    /// The source of a track cannot be captured.
    CaptureFailed(Track, String),
    /// The connection to the audio server is gone.
    Disconnected(String),
}

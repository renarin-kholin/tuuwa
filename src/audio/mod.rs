//! Discovering and capturing audio from applications, microphones and outputs.

mod pipewire;
mod source;

pub use self::pipewire::AudioService;
pub use self::source::{AudioSource, SourceId, SourceKind};

/// Sample rate of all audio handed to the speech pipeline.
pub const SAMPLE_RATE: u32 = 16_000;

/// A run of mono samples at [`SAMPLE_RATE`].
pub type Samples = Vec<f32>;

/// Something the audio service wants the application to know.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioEvent {
    /// The set of available sources changed.
    SourcesChanged(Vec<AudioSource>),
    /// Audio is flowing from the selected source.
    Capturing,
    /// The selected source went away. Capture resumes when it comes back.
    SourceLost,
    /// Capturing from the selected source failed.
    CaptureFailed(String),
    /// The connection to the audio server is gone.
    Disconnected(String),
}

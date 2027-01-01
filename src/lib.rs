//! Live transcription, speaker identification and translation, all on-device.
//!
//! Audio flows through three threads, each owning its own native resources:
//! [`audio`] captures it, [`speech`] turns it into sentences, and
//! [`translation`] translates those. [`ui`] ties them together.

pub mod audio;
#[cfg(target_os = "linux")]
pub mod desktop;
pub mod fetch;
pub mod history;
pub mod language;
pub mod models;
pub mod settings;
pub mod speech;
pub mod transcript;
pub mod translation;
pub mod ui;
pub mod update;

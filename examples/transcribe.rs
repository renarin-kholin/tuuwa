//! Plays a WAV file through the whole pipeline in real time, without a window.
//!
//! Every line starts with the seconds since playback began, which makes this
//! useful for judging latency and accuracy after changing the pipeline.
//!
//! It uses the models chosen in the settings.
//!
//! ```sh
//! cargo run --release --example transcribe -- conversation.wav en
//! ```

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use sherpa_onnx::Wave;
use tracing_subscriber::EnvFilter;
use tuuwa::audio::{Chunk, SAMPLE_RATE, Track};
use tuuwa::language::Language;
use tuuwa::models::ModelStore;
use tuuwa::settings::Settings;
use tuuwa::speech::{Pipeline, Session, SpeechEvent};
use tuuwa::transcript::Transcript;
use tuuwa::translation::{self, Command, Subject, TranslationEvent};

/// Audio sent at once, similar to what PipeWire delivers.
const CHUNK: usize = SAMPLE_RATE as usize / 50;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    whisper_rs::install_logging_hooks();

    let mut arguments = std::env::args().skip(1);
    let (Some(path), Some(target)) = (arguments.next(), arguments.next()) else {
        bail!("usage: transcribe <file.wav> <target language code>");
    };
    let target = Language::from_code(&target).context("unknown target language")?;

    let wave = Wave::read(&path).with_context(|| format!("could not read {path}"))?;
    ensure!(
        wave.sample_rate() == SAMPLE_RATE as i32,
        "the file must have a sample rate of {SAMPLE_RATE} Hz"
    );
    let mut samples = wave.samples().to_vec();
    samples.resize(samples.len() + SAMPLE_RATE as usize, 0.);

    let models = ModelStore::open_default()?;
    let choice = Settings::load().models;
    let mut pipeline = Pipeline::load(&models, choice.speech)?;
    let (requests, request_queue) = mpsc::channel();
    let (events, translations) = async_channel::unbounded();
    translation::spawn(models, choice, request_queue, events)?;
    ensure!(
        translations.recv_blocking()? == TranslationEvent::Ready,
        "the translation model could not be loaded"
    );

    let start = Instant::now();
    let printer = thread::spawn(move || {
        while let Ok(event) = translations.recv_blocking() {
            let elapsed = start.elapsed().as_secs_f32();
            match event {
                TranslationEvent::Translated { request, text } => match request.subject {
                    Subject::Sentence(index) => println!("{elapsed:6.2}  #{index:<3} = {text}"),
                    Subject::Draft(..) => println!("{elapsed:6.2}  draft = {text}"),
                },
                TranslationEvent::Ambiguous {
                    request,
                    alternative,
                } => println!("{elapsed:6.2}  {:?} or: {alternative}", request.subject),
                other => println!("{elapsed:6.2}  {other:?}"),
            }
        }
    });

    let (sender, audio) = async_channel::unbounded();
    let player = thread::spawn(move || {
        for (index, chunk) in samples.chunks(CHUNK).enumerate() {
            let due = Duration::from_secs_f64(((index + 1) * CHUNK) as f64 / SAMPLE_RATE as f64);
            thread::sleep(due.saturating_sub(start.elapsed()));
            let chunk = Chunk {
                track: Track::Conversation,
                samples: chunk.to_vec(),
            };
            if sender.send_blocking(chunk).is_err() {
                return;
            }
        }
    });

    let session = Session {
        audio,
        language: None,
        forget_speakers: false,
    };
    let mut transcript = Transcript::new(target);
    pipeline.run(session, |event| {
        let elapsed = start.elapsed();
        let seconds = elapsed.as_secs_f32();
        let request = match event {
            SpeechEvent::Draft {
                track,
                text,
                language,
            } => {
                if !text.is_empty() {
                    println!("{seconds:6.2}  draft {text}");
                }
                transcript.set_draft(track, text, language)
            }
            SpeechEvent::Sentence {
                id,
                track,
                text,
                language,
                speaker,
            } => {
                let index = transcript.entries().len();
                let name = transcript.speaker_name(speaker);
                let code = language.map_or("??", Language::code);
                println!("{seconds:6.2}  #{index:<3} {name} [{code}] {text}");
                transcript.push(id, track, text, language, speaker, elapsed)
            }
            SpeechEvent::SpeakerChanged { id, speaker } => {
                transcript.set_speaker(id, speaker);
                let name = transcript.speaker_name(speaker);
                println!("{seconds:6.2}  #{} was said by {name}", id.0);
                None
            }
            SpeechEvent::Ready | SpeechEvent::ModelRejected { .. } | SpeechEvent::Failed(_) => None,
        };
        if let Some(request) = request {
            // Fails only if translation did, which the printer reports.
            let _ = requests.send(Command::Translate(request));
        }
    })?;

    // Closing the channel lets the translation thread finish what is left.
    drop(requests);
    player.join().expect("the player does not panic");
    printer.join().expect("the printer does not panic");
    Ok(())
}

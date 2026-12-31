//! Plays a WAV file through the speech pipeline in real time, without a window.
//!
//! Every line starts with the seconds since playback began, which makes this
//! useful for judging latency and accuracy after changing the pipeline.
//!
//! ```sh
//! cargo run --release --example transcribe -- conversation.wav en
//! ```

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use sherpa_onnx::Wave;
use tracing_subscriber::EnvFilter;
use tuuwa::audio::SAMPLE_RATE;
use tuuwa::language::Language;
use tuuwa::models::ModelStore;
use tuuwa::speech::{Pipeline, Session, SpeechEvent};
use tuuwa::translation::{Request, Subject, Translator};

/// Audio sent at once, similar to what PipeWire delivers.
const CHUNK: usize = SAMPLE_RATE as usize / 50;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    whisper_rs::install_logging_hooks();
    let mut arguments = std::env::args().skip(1);
    let path = arguments
        .next()
        .context("usage: transcribe <file.wav> [target language code]")?;
    let target = match arguments.next() {
        Some(code) => Some(Language::from_code(&code).context("unknown target language")?),
        None => None,
    };

    let wave = Wave::read(&path).with_context(|| format!("could not read {path}"))?;
    ensure!(
        wave.sample_rate() == SAMPLE_RATE as i32,
        "the file must have a sample rate of {SAMPLE_RATE} Hz"
    );
    let mut samples = wave.samples().to_vec();
    samples.resize(samples.len() + SAMPLE_RATE as usize, 0.);

    let models = ModelStore::open_default()?;
    let mut pipeline = Pipeline::load(&models)?;
    let translator = Translator::load(&models.translation())?;

    let (sender, audio) = async_channel::unbounded();
    let start = Instant::now();
    let player = thread::spawn(move || {
        for (index, chunk) in samples.chunks(CHUNK).enumerate() {
            let due = Duration::from_secs_f64(((index + 1) * CHUNK) as f64 / SAMPLE_RATE as f64);
            thread::sleep(due.saturating_sub(start.elapsed()));
            if sender.send_blocking(chunk.to_vec()).is_err() {
                return;
            }
        }
    });

    let session = Session {
        audio,
        language: None,
        forget_speakers: false,
    };
    let mut translations = Ok(());
    pipeline.run(session, |event| {
        let elapsed = start.elapsed().as_secs_f32();
        match event {
            SpeechEvent::Draft { text, .. } if !text.is_empty() => {
                println!("{elapsed:6.2}  draft      {text}");
            }
            SpeechEvent::Sentence {
                text,
                language,
                speaker,
            } => {
                let speaker = speaker.map_or("?".into(), |speaker| (speaker.0 + 1).to_string());
                let code = language.map_or("??", Language::code);
                println!("{elapsed:6.2}  SPEAKER {speaker}  [{code}] {text}");
                if let (Some(from), Some(to)) = (language, target)
                    && from != to
                {
                    let request = Request {
                        subject: Subject::Sentence(0),
                        text,
                        from,
                        to,
                        generation: 0,
                    };
                    match translator.translate(&[request]) {
                        Ok(texts) => println!(
                            "{:6.2}             [{}] {}",
                            start.elapsed().as_secs_f32(),
                            to.code(),
                            texts.concat()
                        ),
                        Err(error) => translations = Err(error),
                    }
                }
            }
            _ => {}
        }
    })?;
    player.join().expect("the player does not panic");
    translations
}

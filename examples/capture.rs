//! Lists the available audio sources, or measures the level of one of them.
//!
//! ```sh
//! cargo run --release --example capture
//! cargo run --release --example capture -- "Firefox"
//! ```

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use tuuwa::audio::{AudioEvent, AudioService, SAMPLE_RATE, Track};

const DISCOVERY: Duration = Duration::from_millis(500);
const MEASUREMENT: Duration = Duration::from_secs(4);

fn main() -> Result<()> {
    let (sender, events) = async_channel::unbounded();
    let audio = AudioService::spawn(sender)?;
    std::thread::sleep(DISCOVERY);

    let mut sources = Vec::new();
    while let Ok(event) = events.try_recv() {
        match event {
            AudioEvent::SourcesChanged(current) => sources = current,
            other => println!("{other:?}"),
        }
    }
    let Some(name) = std::env::args().nth(1) else {
        for source in sources {
            let detail = source.detail.unwrap_or_default();
            println!("{:?}: {} {detail}", source.kind, source.name);
        }
        return Ok(());
    };

    let source = sources
        .iter()
        .find(|source| source.name == name)
        .with_context(|| format!("there is no source called {name}"))?;
    let (sink, samples) = async_channel::unbounded();
    audio.start(vec![(Track::Conversation, source.id)], sink);
    let start = Instant::now();
    let (mut count, mut peak) = (0, 0_f32);
    while start.elapsed() < MEASUREMENT {
        while let Ok(chunk) = samples.try_recv() {
            count += chunk.samples.len();
            peak = chunk
                .samples
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        while let Ok(event) = events.try_recv() {
            if !matches!(event, AudioEvent::SourcesChanged(_)) {
                println!("{:.2}s {event:?}", start.elapsed().as_secs_f32());
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let seconds = count as f32 / SAMPLE_RATE as f32;
    println!("received {seconds:.2}s of audio, peak level {peak:.3}");
    Ok(())
}

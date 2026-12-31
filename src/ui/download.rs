//! Downloading models, with a progress bar.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, EventEmitter, Task, Window};

use crate::models::{ModelChoice, ModelStore};

/// How often the progress is updated at most.
const UPDATE_INTERVAL: Duration = Duration::from_millis(100);

pub enum DownloadEvent {
    Finished,
    Failed(String),
    /// The user wants to stop. What was downloaded so far is kept.
    Paused,
}

/// A running download, which stops when this is dropped.
pub struct Download {
    /// Bytes to download, including what an earlier attempt already received.
    total: u64,
    received: u64,
    started: Instant,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl EventEmitter<DownloadEvent> for Download {}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Download {
    /// Downloads whatever is missing for `choice`.
    pub fn start(models: ModelStore, choice: ModelChoice, cx: &mut Context<Self>) -> Self {
        let total = models.missing_size(choice);
        let cancelled = Arc::new(AtomicBool::new(false));
        let (progress, updates) = async_channel::bounded(1);
        let download = cx.background_spawn({
            let cancelled = Arc::clone(&cancelled);
            async move {
                models.download(choice, &cancelled, |received| {
                    // Skip updates while the interface is busy with the last one.
                    let _ = progress.try_send(received);
                })
            }
        });
        let task = cx.spawn(async move |this, cx| {
            while let Ok(received) = updates.recv().await {
                let update = this.update(cx, |this, cx| {
                    this.received = received;
                    cx.notify();
                });
                if update.is_err() {
                    return;
                }
                cx.background_executor().timer(UPDATE_INTERVAL).await;
            }
            let event = match download.await {
                Ok(()) => DownloadEvent::Finished,
                Err(error) => DownloadEvent::Failed(format!("{error:#}")),
            };
            // Fails only if nobody is interested anymore.
            let _ = this.update(cx, |_, cx| cx.emit(event));
        });
        Self {
            total,
            received: 0,
            started: Instant::now(),
            cancelled,
            _task: task,
        }
    }
}

impl Render for Download {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut status = format!(
            "{} of {}",
            format_size(self.received),
            format_size(self.total)
        );
        let remaining = remaining_time(self.started.elapsed(), self.received, self.total);
        if let Some(remaining) = remaining {
            status = format!("{status}, {remaining}");
        }
        v_flex()
            .w_full()
            .gap_1()
            .child(
                Progress::new("progress")
                    .value(self.received as f32 / self.total.max(1) as f32 * 100.),
            )
            .child(
                h_flex()
                    .justify_between()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(status)
                    .child(
                        Button::new("pause")
                            .ghost()
                            .small()
                            .label("Pause")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DownloadEvent::Paused))),
                    ),
            )
    }
}

/// Estimates how long a download still takes, once there is something to go by.
fn remaining_time(elapsed: Duration, received: u64, total: u64) -> Option<String> {
    const MIN_ELAPSED: Duration = Duration::from_secs(5);
    if elapsed < MIN_ELAPSED || received == 0 {
        return None;
    }
    let speed = received as f64 / elapsed.as_secs_f64();
    let minutes = total.saturating_sub(received) as f64 / speed / 60.;
    Some(match minutes.ceil() as u64 {
        0 | 1 => "less than a minute left".into(),
        minutes => format!("about {minutes} minutes left"),
    })
}

pub fn format_size(bytes: u64) -> String {
    const MEGABYTE: f64 = 1e6;
    let megabytes = bytes as f64 / MEGABYTE;
    if megabytes < 1000. {
        format!("{megabytes:.0} MB")
    } else {
        format!("{:.1} GB", megabytes / 1000.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_time_needs_some_progress() {
        let second = Duration::from_secs(1);
        assert_eq!(remaining_time(second, 10, 100), None);
        assert_eq!(remaining_time(second * 60, 0, 100), None);
        assert_eq!(
            remaining_time(second * 60, 10, 100).as_deref(),
            Some("about 9 minutes left")
        );
        assert_eq!(
            remaining_time(second * 60, 99, 100).as_deref(),
            Some("less than a minute left")
        );
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(format_size(0), "0 MB");
        assert_eq!(format_size(574_041_195), "574 MB");
        assert_eq!(format_size(1_245_000_000), "1.2 GB");
    }
}

//! First run: explaining and downloading the models.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, EventEmitter, Task, Window, div, px};

use super::large_emblem;
use crate::models::ModelStore;

/// Emitted once all models are in place.
pub struct ModelsReady;

pub struct Setup {
    models: ModelStore,
    /// Bytes to download, including what an earlier attempt already received.
    total: u64,
    state: State,
}

enum State {
    Idle,
    Downloading(Download),
    Failed(String),
}

struct Download {
    received: u64,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl EventEmitter<ModelsReady> for Setup {}

impl Setup {
    pub fn new(models: ModelStore) -> Self {
        Self {
            total: models.missing_size(),
            models,
            state: State::Idle,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.total = self.models.missing_size();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (progress, updates) = async_channel::bounded(1);
        let download = cx.background_spawn({
            let models = self.models.clone();
            let cancelled = Arc::clone(&cancelled);
            async move {
                models.download(&cancelled, |received| {
                    // Skip updates while the interface is busy with the last one.
                    let _ = progress.try_send(received);
                })
            }
        });
        let task = cx.spawn(async move |this, cx| {
            while let Ok(received) = updates.recv().await {
                let update = this.update(cx, |this, cx| {
                    if let State::Downloading(download) = &mut this.state {
                        download.received = received;
                        cx.notify();
                    }
                });
                if update.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let result = download.await;
            // Fails only if the window was closed in the meantime.
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => cx.emit(ModelsReady),
                    Err(error) => this.state = State::Failed(format!("{error:#}")),
                }
                cx.notify();
            });
        });
        self.state = State::Downloading(Download {
            received: 0,
            cancelled,
            _task: task,
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.state = State::Idle;
        cx.notify();
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.total;
        let muted = cx.theme().muted_foreground;
        let start = |label: &'static str| {
            Button::new("download")
                .primary()
                .icon(IconName::Download)
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .child(large_emblem(cx))
            .child(
                div()
                    .text_xl()
                    .font_semibold()
                    .child("Understand every conversation"),
            )
            .child(
                div()
                    .max_w(px(440.))
                    .text_center()
                    .text_color(muted)
                    .child(format!(
                        "Tuuwa listens, transcribes and translates on this computer. \
                         Nothing you hear or say leaves it. \
                         Before it can start, it needs to download models once ({}).",
                        format_size(total)
                    )),
            )
            .map(|this| match &self.state {
                State::Idle => this.child(start("Download models")),
                State::Downloading(download) => this.child(
                    v_flex()
                        .w(px(360.))
                        .gap_2()
                        .child(
                            Progress::new("progress")
                                .value(download.received as f32 / total.max(1) as f32 * 100.),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .text_sm()
                                .text_color(muted)
                                .child(format!(
                                    "{} of {}",
                                    format_size(download.received),
                                    format_size(total)
                                ))
                                .child(
                                    Button::new("cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                                ),
                        ),
                ),
                State::Failed(error) => this
                    .child(
                        div()
                            .max_w(px(440.))
                            .text_center()
                            .text_color(cx.theme().danger)
                            .child(error.clone()),
                    )
                    .child(start("Try again")),
            })
    }
}

fn format_size(bytes: u64) -> String {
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
    use super::format_size;

    #[test]
    fn sizes_are_readable() {
        assert_eq!(format_size(0), "0 MB");
        assert_eq!(format_size(574_041_195), "574 MB");
        assert_eq!(format_size(1_245_000_000), "1.2 GB");
    }
}

//! First run: explaining and downloading the models.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FontWeight, Subscription, Task, Window, div, px,
};
use tracing::error;

use super::pickers::{LanguageItems, target_languages};
use super::{guide, large_emblem};
use crate::language::Language;
use crate::models::ModelStore;
use crate::settings::Settings;

/// Emitted once all models are in place.
pub struct ModelsReady;

pub struct Setup {
    models: ModelStore,
    /// Bytes to download, including what an earlier attempt already received.
    total: u64,
    state: State,
    settings: Settings,
    /// Whether the user is answering the questions for new users.
    has_started: bool,
    target_select: Entity<SelectState<LanguageItems<Language>>>,
    _subscription: Subscription,
}

enum State {
    Idle,
    Downloading(Download),
    Failed(String),
}

struct Download {
    started: Instant,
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
    pub fn new(
        models: ModelStore,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let target_select = cx.new(|cx| {
            let mut state = SelectState::new(target_languages(), None, window, cx).searchable(true);
            state.set_selected_value(&settings.target, window, cx);
            state
        });
        let subscription = cx.subscribe(&target_select, |this, _, event, _| {
            if let SelectEvent::Confirm(Some(language)) = event {
                this.settings.target = *language;
                this.save_settings();
            }
        });
        Self {
            total: models.missing_size(),
            models,
            state: State::Idle,
            settings,
            has_started: false,
            target_select,
            _subscription: subscription,
        }
    }

    fn save_settings(&self) {
        if let Err(error) = self.settings.save() {
            error!("{error:#}");
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.total = self.models.missing_size();
        // Remember that the questions were answered, even if with the defaults.
        self.settings.purpose.get_or_insert_default();
        self.has_started = true;
        self.save_settings();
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
            started: Instant::now(),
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

#[cfg(test)]
impl Setup {
    /// Shows what new or returning users see, whatever the settings on disk are.
    pub fn pretend(&mut self, is_new: bool, cx: &mut Context<Self>) {
        self.settings.purpose = (!is_new).then_some(crate::settings::Purpose::Call);
        cx.notify();
    }
}

impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_new = self.settings.purpose.is_none() || self.has_started;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_5()
            .p_4()
            .child(large_emblem(cx))
            .child(match (&self.state, is_new) {
                (State::Downloading(_), _) => self.render_tips(cx).into_any_element(),
                (_, true) => self.render_questions(cx).into_any_element(),
                (_, false) => heading(
                    "Tuuwa got better",
                    "This version uses new models, which need to be downloaded once.",
                    cx,
                )
                .into_any_element(),
            })
            .child(self.render_download(cx))
    }
}

impl Setup {
    fn render_questions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let purpose = self.settings.purpose.unwrap_or_default();
        let this = cx.entity();
        v_flex()
            .items_center()
            .gap_5()
            .child(heading(
                "Understand every conversation",
                "Tuuwa writes down what is said, tells you who said it, and translates it \
                 for you. It works on this computer, so nothing you hear or say leaves it.",
                cx,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .child("Which language do you want to read?")
                    .child(
                        div().w(px(200.)).child(
                            Select::new(&self.target_select)
                                .search_placeholder("Search")
                                .accessibility_label("Your language"),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_3()
                    .child("What do you want to follow?")
                    .child(guide::purposes(purpose, cx, move |purpose, cx| {
                        this.update(cx, |this, cx| {
                            this.settings.purpose = Some(purpose);
                            this.has_started = true;
                            this.save_settings();
                            cx.notify();
                        });
                    })),
            )
    }

    fn render_tips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let purpose = self.settings.purpose.unwrap_or_default();
        v_flex()
            .items_center()
            .gap_4()
            .child(heading(
                "Getting ready",
                "This is only needed once. You can close the window and continue later.",
                cx,
            ))
            .child(
                v_flex()
                    .w(px(480.))
                    .gap_2()
                    .children(guide::tips(purpose).map(|tip| {
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(Icon::new(IconName::Check).small().mt_1())
                            .child(div().min_w_0().child(tip))
                    })),
            )
    }

    fn render_download(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let start = |label: String| {
            Button::new("download")
                .primary()
                .icon(IconName::Download)
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };
        match &self.state {
            State::Idle => {
                start(format!("Download models ({})", format_size(self.total))).into_any_element()
            }
            State::Downloading(download) => {
                let mut status = format!(
                    "{} of {}",
                    format_size(download.received),
                    format_size(self.total)
                );
                if let Some(remaining) =
                    remaining_time(download.started.elapsed(), download.received, self.total)
                {
                    status = format!("{status}, {remaining}");
                }
                v_flex()
                    .w(px(480.))
                    .gap_2()
                    .child(
                        Progress::new("progress")
                            .value(download.received as f32 / self.total.max(1) as f32 * 100.),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .text_sm()
                            .text_color(muted)
                            .child(status)
                            .child(
                                Button::new("cancel")
                                    .ghost()
                                    .label("Pause")
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            ),
                    )
                    .into_any_element()
            }
            State::Failed(error) => v_flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .max_w(px(480.))
                        .text_center()
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                )
                .child(start("Try again".into()))
                .into_any_element(),
        }
    }
}

fn heading(title: &'static str, text: &'static str, cx: &App) -> impl IntoElement + use<> {
    v_flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .max_w(px(520.))
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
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

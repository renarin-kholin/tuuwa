//! First run: explaining and downloading the models.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, EventEmitter, FontWeight, Subscription, Window, div, px};
use tracing::error;

use super::download::{Download, DownloadEvent, format_size};
use super::pickers::{LanguageItems, option_card, target_languages};
use super::{guide, large_emblem};
use crate::language::Language;
use crate::models::{ModelChoice, ModelStore, TranslationModel};
use crate::settings::Settings;
use crate::translation;

/// Emitted once all models are in place.
pub struct ModelsReady;

pub struct Setup {
    models: ModelStore,
    state: State,
    settings: Settings,
    /// Whether the user is answering the questions for new users.
    has_started: bool,
    target_select: Entity<SelectState<LanguageItems<Language>>>,
    _subscription: Subscription,
}

enum State {
    Idle,
    Downloading(
        Entity<Download>,
        #[expect(unused, reason = "ends with it")] Subscription,
    ),
    Failed(String),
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
                let uses_light_models = this.settings.models == this.light_models();
                this.settings.target = *language;
                if uses_light_models {
                    this.settings.models = this.light_models();
                }
                this.save_settings();
            }
        });
        let mut this = Self {
            models,
            state: State::Idle,
            settings,
            has_started: false,
            target_select,
            _subscription: subscription,
        };
        // Most Macs take too long with the large models to keep up with speech.
        if cfg!(target_os = "macos") && this.settings.purpose.is_none() {
            this.settings.models = this.light_models();
        }
        this
    }

    fn save_settings(&self) {
        if let Err(error) = self.settings.save() {
            error!("{error:#}");
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        // Remember that the questions were answered, even if with the defaults.
        self.settings.purpose.get_or_insert_default();
        self.has_started = true;
        self.save_settings();

        let (models, choice) = (self.models.clone(), self.settings.models);
        let download = cx.new(|cx| Download::start(models, choice, cx));
        let subscription = cx.subscribe(&download, |this, _, event, cx| {
            this.state = match event {
                DownloadEvent::Finished => {
                    cx.emit(ModelsReady);
                    State::Idle
                }
                DownloadEvent::Failed(error) => State::Failed(error.clone()),
                DownloadEvent::Paused => State::Idle,
            };
            cx.notify();
        });
        self.state = State::Downloading(download, subscription);
        cx.notify();
    }

    /// Smaller models that know the user's language.
    fn light_models(&self) -> ModelChoice {
        let plamo = TranslationModel::Plamo2b;
        ModelChoice {
            translation: if translation::supports(plamo, self.settings.target) {
                plamo
            } else {
                TranslationModel::HyMt2b
            },
            ..ModelChoice::default()
        }
    }

    fn render_models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (best, light) = if cfg!(target_os = "macos") {
            (
                "For Macs with a Pro, Max or Ultra chip and 24 GB of memory.",
                "Recommended for most Macs. Translates a little less accurately.",
            )
        } else {
            (
                "Recommended. Needs a graphics card with 8 GB of memory.",
                "For smaller graphics cards. Translates a little less accurately.",
            )
        };
        let options = [
            ("Best quality", best, ModelChoice::default()),
            ("Light", light, self.light_models()),
        ];
        h_flex()
            .w_full()
            .items_stretch()
            .gap_2()
            .children(options.map(|(name, summary, choice)| {
                let size = format_size(self.models.missing_size(choice));
                let is_selected = self.settings.models == choice;
                let summary = Some(format!("{summary} Downloads {size}.").into());
                div().flex_1().min_w_0().child(
                    option_card(name, None, summary, is_selected, cx)
                        .h_full()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.models = choice;
                            this.has_started = true;
                            cx.notify();
                        })),
                )
            }))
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
        let content = v_flex()
            .w_full()
            .min_h_full()
            .items_center()
            .justify_center()
            .gap_5()
            .p_4()
            .child(large_emblem(cx))
            .child(match (&self.state, is_new) {
                (State::Downloading(..), _) => self.render_tips(cx).into_any_element(),
                (_, true) => self.render_questions(cx).into_any_element(),
                (_, false) => heading(
                    "Tuuwa got better",
                    "This version uses new models, which need to be downloaded once.",
                    cx,
                )
                .into_any_element(),
            })
            .child(self.render_download(cx));
        div()
            .id("setup")
            .size_full()
            .overflow_y_scroll()
            .child(content)
    }
}

impl Setup {
    fn render_questions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let question = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(text);
        v_flex()
            .w(px(520.))
            .max_w_full()
            .gap_6()
            .child(heading(
                "Understand every conversation",
                "Tuuwa writes down what is said, tells you who said it, and translates it \
                 for you. It works on this computer, so nothing you hear or say leaves it.",
                cx,
            ))
            .child(
                v_flex()
                    .gap_2()
                    .child(question("Which language do you want to read?"))
                    .child(
                        Select::new(&self.target_select)
                            .search_placeholder("Search")
                            .accessibility_label("Your language"),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(question("Which models fit your computer?"))
                    .child(self.render_models(cx))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("You can change both at any time."),
                    ),
            )
    }

    fn render_tips(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                    .children(guide::TIPS.map(|tip| {
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(Icon::new(IconName::Check).small().mt_1())
                            .child(div().min_w_0().child(tip))
                    })),
            )
    }

    fn render_download(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let size = format_size(self.models.missing_size(self.settings.models));
        let start = |label: String| {
            Button::new("download")
                .primary()
                .large()
                .icon(IconName::Download)
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };
        match &self.state {
            State::Idle => start(format!("Download {size} and continue")).into_any_element(),
            State::Downloading(download, _) => {
                div().w(px(480.)).child(download.clone()).into_any_element()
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

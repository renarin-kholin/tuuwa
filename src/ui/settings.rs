//! The page for everything that is rarely changed.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window, div,
    px,
};

use super::download::{Download, DownloadEvent, format_size};
use super::pickers::choices;
use crate::models::{Model, ModelChoice, ModelStore, SpeechModel, TranslationModel};
use crate::settings::{Appearance, CaptionPlace, Settings, TextSize};
use crate::translation;
use crate::update::CURRENT_VERSION;

pub enum SettingsEvent {
    Changed(Settings),
    /// Show the folder with the saved conversations.
    ShowConversations,
    Closed,
}

pub struct SettingsPage {
    models: ModelStore,
    settings: Settings,
    download: Option<ModelDownload>,
    problem: Option<SharedString>,
}

struct ModelDownload {
    model: Model,
    download: Entity<Download>,
    _subscription: Subscription,
}

impl EventEmitter<SettingsEvent> for SettingsPage {}

struct Description {
    name: &'static str,
    summary: &'static str,
}

fn describe(model: Model) -> Description {
    let (name, summary) = match model {
        Model::Speech(SpeechModel::WhisperTurbo) => (
            "Whisper large-v3-turbo",
            "Recommended. Fast, and as accurate as the largest model.",
        ),
        Model::Speech(SpeechModel::WhisperLarge) => (
            "Whisper large-v3",
            "The largest model. Slower, and only sometimes more accurate.",
        ),
        Model::Speech(SpeechModel::WhisperSmall) => (
            "Whisper small",
            "For weak graphics cards. Quick, but makes about a third more mistakes.",
        ),
        Model::Translation(TranslationModel::HyMt7b) => (
            "Hy-MT3 7B",
            "Recommended. Understands context well and knows the most languages.",
        ),
        Model::Translation(TranslationModel::Plamo8b) => (
            "PLaMo 3 Translate 8B",
            "Made for Japanese. As good as Hy-MT3 7B, but knows fewer languages. \
             Free for personal use, companies need to register.",
        ),
        Model::Translation(TranslationModel::Plamo2b) => (
            "PLaMo 3 Translate 2B",
            "The best small model for Japanese. Quick, but knows fewer languages. \
             Free for personal use, companies need to register.",
        ),
        Model::Translation(TranslationModel::HyMt2b) => (
            "Hy-MT3 1.8B",
            "The smallest. Knows the most languages, but often gets wrong who is meant.",
        ),
    };
    Description { name, summary }
}

impl SettingsPage {
    pub fn new(models: ModelStore, settings: Settings) -> Self {
        Self {
            models,
            settings,
            download: None,
            problem: None,
        }
    }

    /// Takes over settings that were changed elsewhere.
    pub fn sync(&mut self, settings: Settings, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        cx.emit(SettingsEvent::Changed(self.settings.clone()));
        cx.notify();
    }

    fn choice_with(&self, model: Model) -> ModelChoice {
        let mut choice = self.settings.models;
        match model {
            Model::Speech(model) => choice.speech = model,
            Model::Translation(model) => choice.translation = model,
        }
        choice
    }

    fn use_model(&mut self, model: Model, cx: &mut Context<Self>) {
        let choice = self.choice_with(model);
        self.change(|settings| settings.models = choice, cx);
    }

    fn remove(&mut self, model: Model, cx: &mut Context<Self>) {
        self.problem = self
            .models
            .remove(model)
            .err()
            .map(|error| format!("{error:#}").into());
        cx.notify();
    }

    /// Downloads a model and then uses it.
    fn download(&mut self, model: Model, cx: &mut Context<Self>) {
        self.problem = None;
        let (models, choice) = (self.models.clone(), self.choice_with(model));
        let download = cx.new(|cx| Download::start(models, choice, cx));
        let subscription = cx.subscribe(&download, move |this, _, event, cx| {
            this.download = None;
            match event {
                DownloadEvent::Finished => this.use_model(model, cx),
                DownloadEvent::Failed(error) => this.problem = Some(error.clone().into()),
                DownloadEvent::Paused => {}
            }
            cx.notify();
        });
        self.download = Some(ModelDownload {
            model,
            download,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn render_model(&self, index: usize, model: Model, cx: &mut Context<Self>) -> AnyElement {
        let Description { name, summary } = describe(model);
        let theme = cx.theme();
        let is_used = self.choice_with(model) == self.settings.models;
        let is_installed = self.models.is_installed(model);
        let target = self.settings.target;
        let is_unsuitable = match model {
            Model::Translation(model) => !translation::supports(model, target),
            Model::Speech(_) => false,
        };
        let download = self
            .download
            .as_ref()
            .filter(|download| download.model == model);
        let kind = match model {
            Model::Speech(_) => "speech-model",
            Model::Translation(_) => "translation-model",
        };
        let id = |action: &str| SharedString::from(format!("{action}-{kind}-{index}"));

        let actions = h_flex().flex_shrink_0().gap_1();
        let actions = if is_used {
            actions.child(
                div()
                    .px_2()
                    .text_sm()
                    .text_color(theme.success)
                    .child("In use"),
            )
        } else if is_installed {
            actions
                .child(
                    Button::new(id("remove"))
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .tooltip("Remove the model to free disk space")
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(model, cx))),
                )
                .child(
                    Button::new(id("use"))
                        .outline()
                        .small()
                        .label("Use")
                        .disabled(is_unsuitable)
                        .on_click(cx.listener(move |this, _, _, cx| this.use_model(model, cx))),
                )
        } else {
            actions.child(
                Button::new(id("download"))
                    .outline()
                    .small()
                    .icon(IconName::Download)
                    .label(format_size(model.size()))
                    .tooltip("Download and use this model")
                    .disabled(is_unsuitable || self.download.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.download(model, cx))),
            )
        };
        v_flex()
            .p_3()
            .gap_2()
            .border_1()
            .rounded(theme.radius)
            .border_color(if is_used {
                theme.foreground
            } else {
                theme.border
            })
            .child(
                h_flex()
                    .justify_between()
                    .gap_4()
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(name))
                            .child(div().text_sm().text_color(theme.muted_foreground).child(
                                if is_unsuitable {
                                    format!("Cannot translate to {}.", target.name())
                                } else {
                                    summary.to_owned()
                                },
                            )),
                    )
                    .child(actions),
            )
            .children(download.map(|download| download.download.clone()))
            .into_any_element()
    }

    fn render_general(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, that) = (cx.entity(), cx.entity());
        section("General")
            .child(row(
                "Appearance",
                "",
                choices(
                    "appearance",
                    [
                        (Appearance::System, "Like the system"),
                        (Appearance::Light, "Light"),
                        (Appearance::Dark, "Dark"),
                    ],
                    self.settings.appearance,
                    move |appearance, _, cx| {
                        this.update(cx, |this, cx| {
                            this.change(|settings| settings.appearance = appearance, cx);
                        });
                    },
                ),
                cx,
            ))
            .child(row(
                "Text size",
                "",
                choices(
                    "text-size",
                    text_sizes(),
                    self.settings.text_size,
                    move |size, _, cx| {
                        that.update(cx, |this, cx| {
                            this.change(|settings| settings.text_size = size, cx);
                        });
                    },
                ),
                cx,
            ))
            .child(row(
                "Mark doubtful translations",
                "Shows how else a short remark could be meant.",
                Switch::new("alternatives")
                    .checked(self.settings.shows_alternatives)
                    .accessibility_label("Mark doubtful translations")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.shows_alternatives = checked, cx);
                    })),
                cx,
            ))
    }

    fn render_models(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let speech = SpeechModel::ALL.map(Model::Speech);
        let translation = TranslationModel::ALL.map(Model::Translation);
        let muted = cx.theme().muted_foreground;
        let mut render = |models: &[Model]| -> Vec<_> {
            models
                .iter()
                .enumerate()
                .map(|(index, model)| self.render_model(index, *model, cx))
                .collect()
        };
        let (speech, translation) = (render(&speech), render(&translation));
        v_flex()
            .gap_6()
            .child(section("Speech recognition").children(speech))
            .child(
                section("Translation").children(translation).child(
                    div().text_sm().text_color(muted).child(
                        "Switching takes a few seconds. A conversation can go on meanwhile.",
                    ),
                ),
            )
    }

    fn render_conversations(&self, cx: &mut Context<Self>) -> impl IntoElement {
        section("Conversations")
            .child(row(
                "Save conversations",
                "Only the text is saved, and it stays on this computer.",
                Switch::new("save")
                    .checked(self.settings.saves_conversations)
                    .accessibility_label("Save conversations")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.saves_conversations = checked, cx);
                    })),
                cx,
            ))
            .child(row(
                "Saved conversations",
                "",
                Button::new("folder")
                    .outline()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label("Show folder")
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(SettingsEvent::ShowConversations);
                    })),
                cx,
            ))
    }

    fn render_application(&self, cx: &mut Context<Self>) -> impl IntoElement {
        section("Application")
            .child(row(
                "Show in the application menu",
                "Also gives the window its icon.",
                Switch::new("menu")
                    .checked(self.settings.shows_in_menu)
                    .accessibility_label("Show in the application menu")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.shows_in_menu = checked, cx);
                    })),
                cx,
            ))
            .child(row(
                "Check for updates",
                "Asks GitHub for the latest version whenever Tuuwa starts.",
                Switch::new("updates")
                    .checked(self.settings.checks_for_updates)
                    .accessibility_label("Check for updates")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let checked = *checked;
                        this.change(|settings| settings.checks_for_updates = checked, cx);
                    })),
                cx,
            ))
            .child(row(
                "Version",
                "",
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(CURRENT_VERSION),
                cx,
            ))
    }

    fn render_captions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        section("Captions")
            .child(row(
                "Text size",
                "",
                choices(
                    "caption-size",
                    text_sizes(),
                    self.settings.caption_size,
                    move |size, _, cx| {
                        this.update(cx, |this, cx| {
                            this.change(|settings| settings.caption_size = size, cx);
                        });
                    },
                ),
                cx,
            ))
            .child(row(
                "Position",
                "Drag the captions by their handle to move them.",
                Button::new("reset")
                    .outline()
                    .small()
                    .label("Reset")
                    .disabled(self.settings.caption_place == CaptionPlace::default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change(
                            |settings| settings.caption_place = CaptionPlace::default(),
                            cx,
                        );
                    })),
                cx,
            ))
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, danger) = (theme.border, theme.danger);
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .justify_between()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(
                        Button::new("done")
                            .primary()
                            .label("Done")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Closed))),
                    ),
            )
            .child(
                div()
                    .id("settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(720.))
                            .mx_auto()
                            .p_6()
                            .gap_8()
                            .children(self.problem.clone().map(|problem| {
                                div()
                                    .p_3()
                                    .rounded(cx.theme().radius)
                                    .bg(danger.opacity(0.12))
                                    .child(problem)
                            }))
                            .child(self.render_general(cx))
                            .child(self.render_models(cx))
                            .child(self.render_captions(cx))
                            .child(self.render_conversations(cx))
                            .child(self.render_application(cx)),
                    ),
            )
    }
}

fn text_sizes() -> [(TextSize, &'static str); 3] {
    TextSize::ALL.map(|size| {
        let label = match size {
            TextSize::Small => "Small",
            TextSize::Medium => "Medium",
            TextSize::Large => "Large",
        };
        (size, label)
    })
}

fn section(title: &'static str) -> gpui_kit::Div {
    v_flex()
        .gap_3()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

/// A setting with an optional explanation, and the control to change it.
fn row(
    title: &'static str,
    explanation: &'static str,
    control: impl IntoElement,
    cx: &Context<SettingsPage>,
) -> impl IntoElement {
    h_flex()
        .justify_between()
        .gap_4()
        .child(
            v_flex()
                .min_w_0()
                .child(title)
                .when(!explanation.is_empty(), |this| {
                    this.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(explanation),
                    )
                }),
        )
        .child(div().flex_shrink_0().child(control))
}

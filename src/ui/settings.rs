//! The page for everything that is rarely changed.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, Role, SharedString, Subscription,
    Window, div, px,
};

use super::GoBack;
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

/// A part of the settings that is shown at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    General,
    Models,
    Captions,
    Conversations,
    Application,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Models,
        Self::Captions,
        Self::Conversations,
        Self::Application,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Models => "Models",
            Self::Captions => "Captions",
            Self::Conversations => "Conversations",
            Self::Application => "Application",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings,
            Self::Models => IconName::Cpu,
            Self::Captions => IconName::Captions,
            Self::Conversations => IconName::MessageSquare,
            Self::Application => IconName::AppWindow,
        }
    }
}

pub struct SettingsPage {
    section: Section,
    /// The model the user has to confirm the removal of.
    removing: Option<Model>,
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
            section: Section::General,
            removing: None,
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
        self.removing = None;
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
        let is_removing = self.removing == Some(model);
        let actions = if is_used {
            actions.child(
                h_flex()
                    .px_2()
                    .gap_1()
                    .text_sm()
                    .child(Icon::new(IconName::Check).small())
                    .child("In use"),
            )
        } else if is_installed && is_removing {
            // Getting it back would take a long download.
            actions
                .child(
                    Button::new(id("confirm"))
                        .danger()
                        .small()
                        .label(format!("Remove {}", format_size(model.size())))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(model, cx))),
                )
                .child(
                    Button::new(id("keep"))
                        .ghost()
                        .small()
                        .label("Keep")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.removing = None;
                            cx.notify();
                        })),
                )
        } else if is_installed {
            actions
                .child(
                    Button::new(id("remove"))
                        .ghost()
                        .small()
                        .icon(IconName::Trash)
                        .tooltip("Remove the model to free disk space")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.removing = Some(model);
                            cx.notify();
                        })),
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
            .when(is_used, |this| this.bg(theme.accent))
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
        group(cx)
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
                    cx,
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
                    cx,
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
        group(cx)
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
        group(cx)
            // Elsewhere, the installer takes care of that.
            .when(cfg!(target_os = "linux"), |this| {
                this.child(row(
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
            })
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
        group(cx)
            .child(row(
                "Text size",
                "",
                choices(
                    "caption-size",
                    text_sizes(),
                    self.settings.caption_size,
                    cx,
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

impl SettingsPage {
    fn render_navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w(px(200.))
            .flex_shrink_0()
            .p_2()
            .gap_0p5()
            .border_r_1()
            .border_color(theme.border)
            .children(Section::ALL.map(|section| {
                let is_selected = section == self.section;
                h_flex()
                    .id(section.title())
                    .role(Role::Tab)
                    .aria_label(section.title())
                    .h(px(36.))
                    .px_3()
                    .gap_2()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.muted))
                    .when(is_selected, |this| {
                        this.bg(theme.accent).font_weight(FontWeight::MEDIUM)
                    })
                    .child(Icon::new(section.icon()).small())
                    .child(section.title())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.section = section;
                        this.removing = None;
                        cx.notify();
                    }))
            }))
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, danger, radius) = (theme.border, theme.danger, theme.radius);
        let content = match self.section {
            Section::General => self.render_general(cx).into_any_element(),
            Section::Models => self.render_models(cx).into_any_element(),
            Section::Captions => self.render_captions(cx).into_any_element(),
            Section::Conversations => self.render_conversations(cx).into_any_element(),
            Section::Application => self.render_application(cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        Button::new("back")
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("Back")
                            .tooltip_with_action("Back to the conversation", &GoBack, None)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Closed))),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Settings")),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_navigation(cx))
                    .child(
                        div()
                            // Each section starts at its top.
                            .id(SharedString::from(format!("settings-{:?}", self.section)))
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(720.))
                                    .mx_auto()
                                    .p_6()
                                    .gap_4()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(self.section.title()),
                                    )
                                    .children(self.problem.clone().map(|problem| {
                                        div()
                                            .p_3()
                                            .rounded(radius)
                                            .bg(danger.opacity(0.12))
                                            .child(problem)
                                    }))
                                    .child(content),
                            ),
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

/// Settings that belong together, in an area of their own.
fn group(cx: &Context<SettingsPage>) -> gpui_kit::Div {
    v_flex()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
}

/// Models for the same purpose.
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
        .px_4()
        .py_3()
        .min_h(px(56.))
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

//! Entries of the dropdowns for sources and languages.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{SearchableVec, SelectGroup, SelectItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Div, FontWeight, Role, SharedString, Stateful, Window, div, px};

use crate::audio::{AudioSource, SourceId, SourceKind};
use crate::language::Language;

pub type SourceItems = SearchableVec<SelectGroup<SourceItem>>;
pub type MicrophoneItems = SearchableVec<MicrophoneItem>;
pub type LanguageItems<T> = SearchableVec<LanguageItem<T>>;

/// A control for choosing one of a few options, all of which can be seen at once.
pub fn choices<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, impl Into<SharedString>)>,
    selected: T,
    cx: &App,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .p_0p5()
        .gap_0p5()
        // One area shows that the options belong together and exclude each other.
        .bg(theme.muted)
        .rounded(theme.radius)
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    let on_select = on_select.clone();
                    let button = Button::new((id, index)).small().label(label);
                    let button = if value == selected {
                        button.outline()
                    } else {
                        button.ghost()
                    };
                    button.on_click(move |_, window, cx| on_select(value, window, cx))
                }),
        )
}

/// An option that needs more room than a word, such as an explanation.
pub fn option_card(
    title: impl Into<SharedString>,
    icon: Option<IconName>,
    summary: Option<SharedString>,
    is_selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let title = title.into();
    v_flex()
        .id(title.clone())
        .role(Role::RadioButton)
        .aria_label(title.clone())
        .w_full()
        .gap_1()
        .p_3()
        .border_1()
        .rounded(theme.radius)
        .cursor_pointer()
        .border_color(if is_selected {
            theme.foreground
        } else {
            theme.border
        })
        .when(is_selected, |this| this.bg(theme.accent))
        .when(!is_selected, |this| {
            this.hover(|style| style.bg(theme.muted))
        })
        .child(
            h_flex()
                .gap_2()
                .children(icon.map(|icon| Icon::new(icon).small().flex_shrink_0()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                ),
        )
        .children(summary.map(|summary| {
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(summary)
        }))
}

/// An audio source in a list that is always open.
pub fn source_row(source: &AudioSource, is_selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(SharedString::from(format!("source-{}", source.id)))
        .role(Role::RadioButton)
        .aria_label(source.name.clone())
        .flex_shrink_0()
        .h(px(52.))
        .px_2()
        .gap_3()
        .rounded_lg()
        .cursor_pointer()
        .map(|this| {
            if is_selected {
                this.bg(theme.accent)
            } else {
                this.hover(|style| style.bg(theme.muted))
            }
        })
        .child(
            h_flex()
                .size(px(36.))
                .flex_shrink_0()
                .justify_center()
                .rounded_md()
                .map(|this| {
                    if is_selected {
                        this.bg(theme.primary).text_color(theme.primary_foreground)
                    } else {
                        this.bg(theme.muted).text_color(theme.muted_foreground)
                    }
                })
                .child(Icon::new(kind_icon(source.kind)).small()),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(source.name.clone()),
                )
                .children(source.detail.clone().map(|detail| {
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail)
                })),
        )
        .when(is_selected, |this| {
            this.child(Icon::new(IconName::Check).small().flex_shrink_0().mr_1())
        })
}

/// An audio source to listen to.
#[derive(Clone)]
pub struct SourceItem(AudioSource);

impl SourceItem {
    fn element(&self, cx: &App) -> impl IntoElement + use<> {
        h_flex()
            .gap_2()
            .min_w_0()
            .child(Icon::new(kind_icon(self.0.kind)).small())
            .child(div().flex_shrink_0().child(self.0.name.clone()))
            .when_some(self.0.detail.clone(), |this, detail| {
                this.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                )
            })
    }
}

impl SelectItem for SourceItem {
    type Value = SourceId;

    fn title(&self) -> SharedString {
        match &self.0.detail {
            Some(detail) => format!("{}: {detail}", self.0.name).into(),
            None => self.0.name.clone().into(),
        }
    }

    fn display_title(&self) -> Option<AnyElement> {
        let name = div().truncate().child(self.title());
        let icon = Icon::new(kind_icon(self.0.kind)).small();
        Some(
            h_flex()
                .gap_2()
                .min_w_0()
                .child(icon)
                .child(name)
                .into_any_element(),
        )
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.element(cx)
    }

    fn value(&self) -> &SourceId {
        &self.0.id
    }
}

/// Groups sources by kind, leaving out kinds without any.
pub fn source_items(sources: &[AudioSource]) -> SourceItems {
    let groups: Vec<_> = SourceKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let items: Vec<_> = sources
                .iter()
                .filter(|source| source.kind == kind)
                .cloned()
                .map(SourceItem)
                .collect();
            (!items.is_empty()).then(|| SelectGroup::new(kind_title(kind)).items(items))
        })
        .collect();
    SearchableVec::new(groups)
}

fn kind_title(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Application => "Applications",
        SourceKind::Microphone => "Microphones",
        SourceKind::Output => "Everything playing on",
    }
}

fn kind_icon(kind: SourceKind) -> IconName {
    match kind {
        SourceKind::Application => IconName::AppWindow,
        SourceKind::Microphone => IconName::Mic,
        SourceKind::Output => IconName::Volume2,
    }
}

/// One of the user's microphones by name, or `None` to leave out their voice.
#[derive(Clone)]
pub struct MicrophoneItem(Option<String>);

impl SelectItem for MicrophoneItem {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        match &self.0 {
            Some(name) => name.clone().into(),
            None => "Not included".into(),
        }
    }

    fn value(&self) -> &Option<String> {
        &self.0
    }
}

pub fn microphone_items(sources: &[AudioSource]) -> MicrophoneItems {
    let names = sources
        .iter()
        .filter(|source| source.kind == SourceKind::Microphone)
        .map(|source| MicrophoneItem(Some(source.name.clone())));
    SearchableVec::new(
        std::iter::once(MicrophoneItem(None))
            .chain(names)
            .collect::<Vec<_>>(),
    )
}

/// A language, or a special entry such as automatic detection.
#[derive(Clone)]
pub struct LanguageItem<T> {
    title: &'static str,
    value: T,
}

impl<T: Clone + PartialEq> SelectItem for LanguageItem<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.title.into()
    }

    fn value(&self) -> &T {
        &self.value
    }
}

pub fn target_languages() -> LanguageItems<Language> {
    let items: Vec<_> = Language::all()
        .iter()
        .filter(|language| language.translation_name().is_some())
        .map(|language| LanguageItem {
            title: language.name(),
            value: *language,
        })
        .collect();
    SearchableVec::new(items)
}

pub fn spoken_languages() -> LanguageItems<Option<Language>> {
    let detect = LanguageItem {
        title: "Any language",
        value: None,
    };
    let languages = Language::all().iter().map(|language| LanguageItem {
        title: language.name(),
        value: Some(*language),
    });
    SearchableVec::new(std::iter::once(detect).chain(languages).collect::<Vec<_>>())
}

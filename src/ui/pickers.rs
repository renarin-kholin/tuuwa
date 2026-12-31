//! Entries of the dropdowns for sources and languages.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{SearchableVec, SelectGroup, SelectItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, SharedString, Window, div};

use crate::audio::{AudioSource, SourceId, SourceKind};
use crate::language::Language;

pub type SourceItems = SearchableVec<SelectGroup<SourceItem>>;
pub type MicrophoneItems = SearchableVec<MicrophoneItem>;
pub type LanguageItems<T> = SearchableVec<LanguageItem<T>>;

/// Buttons for choosing one of a few options.
pub fn choices<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, impl Into<SharedString>)>,
    selected: T,
    on_select: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    h_flex().gap_1().children(
        options
            .into_iter()
            .enumerate()
            .map(|(index, (value, label))| {
                let on_select = on_select.clone();
                let button = Button::new((id, index)).small().label(label);
                let button = if value == selected {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(move |_, window, cx| on_select(value, window, cx))
            }),
    )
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

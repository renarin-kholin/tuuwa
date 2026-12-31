//! The panel that lists saved conversations.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, Subscription, Window, div, px,
};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, Zoned};
use tracing::error;

use crate::history::{ConversationId, Library, Summary};

/// What the user asked for.
pub enum HistoryEvent {
    /// Show a saved conversation, or the current one.
    Open(Option<ConversationId>),
    /// Whether to save conversations from now on.
    SavingChanged(bool),
}

pub struct History {
    library: Library,
    /// `None` until the conversations were read.
    summaries: Option<Vec<Summary>>,
    search: Entity<InputState>,
    /// The conversation being shown, or `None` for the current one.
    selected: Option<ConversationId>,
    /// The file of the current conversation, which has an entry of its own.
    current: Option<ConversationId>,
    /// The conversation the user has to confirm the deletion of.
    deleting: Option<ConversationId>,
    is_saving: bool,
    _subscription: Subscription,
}

impl EventEmitter<HistoryEvent> for History {}

impl History {
    pub fn new(
        library: Library,
        is_saving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search conversations"));
        let subscription = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            library,
            summaries: None,
            search,
            selected: None,
            current: None,
            deleting: None,
            is_saving,
            _subscription: subscription,
        }
    }

    /// Reads the saved conversations again.
    pub fn refresh(&mut self, current: Option<ConversationId>, cx: &mut Context<Self>) {
        self.current = current;
        let library = self.library.clone();
        let list = cx.background_spawn(async move { library.list() });
        cx.spawn(async move |this, cx| {
            let summaries = list.await.unwrap_or_else(|error| {
                error!("{error:#}");
                Vec::new()
            });
            // Fails only if the window was closed in the meantime.
            let _ = this.update(cx, |this, cx| {
                this.summaries = Some(summaries);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open(&mut self, id: Option<ConversationId>, cx: &mut Context<Self>) {
        self.selected.clone_from(&id);
        self.deleting = None;
        cx.emit(HistoryEvent::Open(id));
        cx.notify();
    }

    /// Takes over whether conversations are saved.
    pub fn set_saving(&mut self, is_saving: bool, cx: &mut Context<Self>) {
        self.is_saving = is_saving;
        cx.notify();
    }

    /// Notes that the current conversation is shown again.
    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.notify();
    }

    fn delete(&mut self, id: &ConversationId, cx: &mut Context<Self>) {
        self.deleting = None;
        if let Err(error) = self.library.delete(id) {
            error!("{error:#}");
            return;
        }
        if let Some(summaries) = &mut self.summaries {
            summaries.retain(|summary| summary.id != *id);
        }
        if self.selected.as_ref() == Some(id) {
            self.open(None, cx);
        }
        cx.notify();
    }

    fn render_current(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .id("current")
            .gap_2()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|style| style.bg(theme.muted))
            .when(self.selected.is_none(), |this| this.bg(theme.accent))
            .child(Icon::new(IconName::Radio).small())
            .child("Current conversation")
            .on_click(cx.listener(|this, _, _, cx| this.open(None, cx)))
    }

    fn render_summary(
        &self,
        index: usize,
        summary: &Summary,
        now: &Zoned,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = &summary.id;
        let is_selected = self.selected.as_ref() == Some(id);
        let is_deleting = self.deleting.as_ref() == Some(id);
        let (open, ask, delete) = (id.clone(), id.clone(), id.clone());
        v_flex()
            .id(("conversation", index))
            .group("conversation")
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|style| style.bg(theme.muted))
            .when(is_selected, |this| this.bg(theme.accent))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(summary.source.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(describe_time(summary.started, now)),
                    ),
            )
            .child(if is_deleting {
                h_flex()
                    .pt_1()
                    .gap_2()
                    .child(
                        Button::new(("delete", index))
                            .danger()
                            .xsmall()
                            .label("Delete for good")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete(&delete, cx);
                            })),
                    )
                    .child(
                        Button::new(("keep", index))
                            .ghost()
                            .xsmall()
                            .label("Keep")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.deleting = None;
                                cx.notify();
                            })),
                    )
            } else {
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(summary.preview.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .invisible()
                            .group_hover("conversation", |style| style.visible())
                            .child(
                                Button::new(("ask", index))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Trash)
                                    .tooltip("Delete")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.deleting = Some(ask.clone());
                                        cx.notify();
                                    })),
                            ),
                    )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open(Some(open.clone()), cx)))
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.search.read(cx).value();
        let now = Zoned::now();
        let Some(summaries) = &self.summaries else {
            return div().into_any_element();
        };
        let past: Vec<_> = summaries
            .iter()
            .filter(|summary| self.current.as_ref() != Some(&summary.id))
            .collect();
        let found: Vec<_> = past
            .iter()
            .filter(|summary| summary.matches(&query))
            .collect();
        if found.is_empty() {
            let message = if past.is_empty() {
                "Finished conversations will appear here."
            } else {
                "No conversation contains these words."
            };
            return div()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message)
                .into_any_element();
        }
        v_flex()
            .gap_1()
            .children(
                found
                    .into_iter()
                    .enumerate()
                    .map(|(index, summary)| self.render_summary(index, summary, &now, cx))
                    .collect::<Vec<_>>(),
            )
            .into_any_element()
    }
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        v_flex()
            .w(px(280.))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(border)
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .child(
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .aria_label("Search conversations"),
                    )
                    .child(self.render_current(cx)),
            )
            .child(
                div()
                    .id("conversations")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .child(self.render_list(cx)),
            )
            .child(
                v_flex()
                    .p_3()
                    .gap_1()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        Switch::new("save")
                            .checked(self.is_saving)
                            .label("Save conversations")
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.is_saving = *checked;
                                cx.emit(HistoryEvent::SavingChanged(*checked));
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("They stay on this computer."),
                    ),
            )
    }
}

/// Describes when a conversation started, as briefly as possible.
pub fn describe_time(time: Timestamp, now: &Zoned) -> String {
    let time = time.to_zoned(now.time_zone().clone());
    let clock = time.strftime("%H:%M");
    let is_yesterday = now
        .date()
        .checked_sub(1.day())
        .is_ok_and(|yesterday| yesterday == time.date());
    if time.date() == now.date() {
        clock.to_string()
    } else if is_yesterday {
        format!("Yesterday {clock}")
    } else if time.year() == now.year() {
        time.strftime("%-d %b, %H:%M").to_string()
    } else {
        time.strftime("%-d %b %Y").to_string()
    }
}

/// Describes when a conversation started, in full.
pub fn describe_date(time: Timestamp) -> String {
    time.to_zoned(TimeZone::system())
        .strftime("%A, %-d %B %Y, %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_brief() {
        let now: Zoned = "2027-01-02T10:00:00+00:00[UTC]".parse().unwrap();
        let describe = |time: &str| describe_time(time.parse().unwrap(), &now);
        assert_eq!(describe("2027-01-02T08:05:00Z"), "08:05");
        assert_eq!(describe("2027-01-01T23:59:00Z"), "Yesterday 23:59");
        assert_eq!(describe("2026-12-24T18:00:00Z"), "24 Dec 2026");
    }
}

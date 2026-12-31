//! The panel that lists saved conversations.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Window, div,
};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, Zoned};
use tracing::error;

use crate::history::{ConversationId, Library, Summary};

/// How long a deleted conversation can be brought back.
const UNDO_TIME: Duration = Duration::from_secs(10);

/// What the user asked for.
pub enum HistoryEvent {
    /// Show a saved conversation, or the current one.
    Open(Option<ConversationId>),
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

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Deletes a conversation right away, but offers to bring it back.
    ///
    /// Asking first would slow down everyone who meant it, and people soon confirm
    /// such questions without reading them.
    fn delete(&mut self, id: &ConversationId, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.library.load(id).and_then(|conversation| {
            self.library.delete(id)?;
            Ok(conversation)
        });
        let conversation = match result {
            Ok(conversation) => conversation,
            Err(error) => {
                window.push_notification(Notification::error(format!("{error:#}")), cx);
                return;
            }
        };
        if let Some(summaries) = &mut self.summaries {
            summaries.retain(|summary| summary.id != *id);
        }
        if self.selected.as_ref() == Some(id) {
            self.open(None, cx);
        }
        cx.notify();

        let (this, id) = (cx.weak_entity(), id.clone());
        let undo = Notification::new()
            .message("Conversation deleted")
            .action(move |_, _, _| {
                let (this, id, conversation) = (this.clone(), id.clone(), conversation.clone());
                Button::new("undo")
                    .outline()
                    .small()
                    .label("Undo")
                    .on_click(move |_, window, cx| {
                        // Fails only if the window is closing.
                        let _ = this.update(cx, |this, cx| {
                            if let Err(error) = this.library.save(&id, &conversation) {
                                error!("{error:#}");
                            }
                            this.refresh(this.current.clone(), cx);
                        });
                        window.clear_notifications(cx);
                    })
            })
            .timeout(Some(UNDO_TIME));
        window.push_notification(undo, cx);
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
            .child(Icon::new(IconName::Radio).small().flex_shrink_0())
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
        let is_selected = self.selected.as_ref() == Some(&summary.id);
        let (open, delete) = (summary.id.clone(), summary.id.clone());
        let group = SharedString::from(format!("conversation-{index}"));
        v_flex()
            .id(("conversation", index))
            .relative()
            .group(group.clone())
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
                            // The button takes its place.
                            .group_hover(group.clone(), |style| style.invisible())
                            .child(describe_time(summary.started, now)),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(summary.preview.clone()),
            )
            .child(
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        Button::new(("delete", index))
                            .ghost()
                            .small()
                            .icon(IconName::Trash)
                            .tooltip("Delete")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.delete(&delete, window, cx);
                            })),
                    ),
            )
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
        let muted = cx.theme().muted_foreground;
        if found.is_empty() {
            let message = if past.is_empty() {
                "Conversations you have finished appear here."
            } else {
                "No conversation contains these words."
            };
            return div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child(message)
                .into_any_element();
        }
        let mut list = v_flex().gap_0p5().pb_3();
        let mut last_age = None;
        for (index, summary) in found.into_iter().enumerate() {
            let date = summary.started.to_zoned(now.time_zone().clone()).date();
            let age = Age::of(date, now.date());
            if last_age != Some(age) {
                last_age = Some(age);
                list = list.child(
                    div()
                        .px_3()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(muted)
                        .child(age.title()),
                );
            }
            list = list.child(self.render_summary(index, summary, &now, cx));
        }
        list.into_any_element()
    }
}

/// Roughly how long ago something was, for grouping a long list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Age {
    Today,
    Yesterday,
    Week,
    Month,
    Older,
}

impl Age {
    fn of(date: Date, today: Date) -> Self {
        let is_within = |days: i32| {
            today
                .checked_sub(days.days())
                .is_ok_and(|start| date >= start)
        };
        match () {
            () if is_within(0) => Self::Today,
            () if is_within(1) => Self::Yesterday,
            () if is_within(7) => Self::Week,
            () if is_within(30) => Self::Month,
            () => Self::Older,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Week => "Last 7 days",
            Self::Month => "Last 30 days",
            Self::Older => "Older",
        }
    }
}

impl Render for History {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .child(
                        Input::new(&self.search)
                            .prefix(Icon::new(IconName::Search).small().text_color(muted))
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
            .when(!self.is_saving, |this| {
                this.child(
                    div()
                        .p_3()
                        .border_t_1()
                        .border_color(border)
                        .text_sm()
                        .text_color(muted)
                        .child(
                            "New conversations are not saved. You can change that in the settings.",
                        ),
                )
            })
    }
}

/// Describes when a conversation started, as briefly as its group allows.
fn describe_time(time: Timestamp, now: &Zoned) -> String {
    let time = time.to_zoned(now.time_zone().clone());
    let format = match Age::of(time.date(), now.date()) {
        Age::Today | Age::Yesterday => "%H:%M",
        _ if time.year() == now.year() => "%-d %b",
        _ => "%-d %b %Y",
    };
    time.strftime(format).to_string()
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
        let now: Zoned = "2027-03-20T10:00:00+00:00[UTC]".parse().unwrap();
        let describe = |time: &str| describe_time(time.parse().unwrap(), &now);
        assert_eq!(describe("2027-03-20T08:05:00Z"), "08:05");
        assert_eq!(describe("2027-03-19T23:59:00Z"), "23:59");
        assert_eq!(describe("2027-02-01T18:00:00Z"), "1 Feb");
        assert_eq!(describe("2026-12-24T18:00:00Z"), "24 Dec 2026");
    }

    #[test]
    fn conversations_are_grouped_by_age() {
        let today: Date = "2027-03-20".parse().unwrap();
        let age = |date: &str| Age::of(date.parse().unwrap(), today);
        assert_eq!(age("2027-03-20"), Age::Today);
        assert_eq!(age("2027-03-19"), Age::Yesterday);
        assert_eq!(age("2027-03-13"), Age::Week);
        assert_eq!(age("2027-03-12"), Age::Month);
        assert_eq!(age("2026-03-20"), Age::Older);
    }
}

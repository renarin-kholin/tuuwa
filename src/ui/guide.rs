//! Guidance for new users, depending on what they want to do.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, Role, div, px};

use crate::settings::Purpose;

/// What the user did already.
pub struct Progress {
    pub source: Option<String>,
    pub has_microphone: bool,
    pub is_listening: bool,
}

struct Description {
    icon: IconName,
    title: &'static str,
    summary: &'static str,
}

fn describe(purpose: Purpose) -> Description {
    match purpose {
        Purpose::Call => Description {
            icon: IconName::Phone,
            title: "Calls and meetings",
            summary: "Follow everyone, including yourself",
        },
        Purpose::Playback => Description {
            icon: IconName::CirclePlay,
            title: "Videos and streams",
            summary: "Get subtitles for anything you play",
        },
        Purpose::Room => Description {
            icon: IconName::Users,
            title: "People around you",
            summary: "Listen through your microphone",
        },
    }
}

/// Lets the user choose what to get guidance for.
pub fn purposes(
    selected: Purpose,
    cx: &App,
    on_select: impl Fn(Purpose, &mut App) + Clone + 'static,
) -> impl IntoElement {
    h_flex().gap_3().children(Purpose::ALL.map(|purpose| {
        let Description {
            icon,
            title,
            summary,
        } = describe(purpose);
        let is_selected = purpose == selected;
        let theme = cx.theme();
        let on_select = on_select.clone();
        v_flex()
            .id(title)
            .role(Role::RadioButton)
            .aria_label(title)
            .w(px(200.))
            .gap_1()
            .p_3()
            .border_1()
            .rounded(theme.radius)
            .border_color(if is_selected {
                theme.foreground
            } else {
                theme.border
            })
            .cursor_pointer()
            .hover(|style| style.bg(theme.muted))
            .child(Icon::new(icon))
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .on_click(move |_, _, cx| on_select(purpose, cx))
    }))
}

/// The steps to get going, ticked off as they are done.
pub fn checklist(purpose: Purpose, progress: &Progress, cx: &App) -> impl IntoElement {
    let steps = steps(purpose, progress);
    let theme = cx.theme();
    let current = steps.iter().position(|step| !step.is_done);
    v_flex()
        .w(px(624.))
        .gap_3()
        .children(steps.into_iter().enumerate().map(|(index, step)| {
            let is_current = current == Some(index);
            let marker = if step.is_done {
                Icon::new(IconName::Check).small().into_any_element()
            } else {
                div()
                    .text_sm()
                    .child((index + 1).to_string())
                    .into_any_element()
            };
            h_flex()
                .items_start()
                .gap_3()
                .when(!is_current, |this| this.text_color(theme.muted_foreground))
                .child(
                    h_flex()
                        .size(px(24.))
                        .flex_shrink_0()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(if is_current {
                            theme.foreground
                        } else {
                            theme.border
                        })
                        .child(marker),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(step.title))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(step.hint),
                        ),
                )
        }))
}

struct Step {
    title: String,
    hint: &'static str,
    is_done: bool,
}

fn steps(purpose: Purpose, progress: &Progress) -> Vec<Step> {
    let source = |title: &str, hint| Step {
        title: match &progress.source {
            Some(name) => format!("{title}: {name}"),
            None => title.to_owned(),
        },
        hint,
        is_done: progress.source.is_some(),
    };
    let start = |hint| Step {
        title: "Press Start".into(),
        hint,
        is_done: progress.is_listening,
    };
    match purpose {
        Purpose::Call => vec![
            source(
                "Under Listen to, choose the app you are calling with",
                "Join the call first. Apps only appear in the list while they play sound.",
            ),
            Step {
                title: "Under Your voice, choose your microphone".into(),
                hint: "Optional. Your side makes the translation of the answers better. \
                       Headphones keep the others out of your microphone.",
                is_done: progress.has_microphone,
            },
            start("What is said appears here, a moment after it is spoken."),
        ],
        Purpose::Playback => vec![
            source(
                "Under Listen to, choose the app that is playing",
                "Start the video first. Apps only appear in the list while they play sound.",
            ),
            start("Subtitles appear here. You can pause the video at any time."),
        ],
        Purpose::Room => vec![
            source(
                "Under Listen to, choose your microphone",
                "Put it where it hears everyone. Close and quiet works best.",
            ),
            start("Everyone is told apart by their voice. Click on a name to change it."),
        ],
    }
}

/// Things worth knowing while the models are downloaded.
pub fn tips(purpose: Purpose) -> [&'static str; 5] {
    let first = match purpose {
        Purpose::Call => {
            "Join your call before choosing it. Apps are listed while they play sound."
        }
        Purpose::Playback => "Any app works, including your browser and media player.",
        Purpose::Room => "A microphone in the middle of the table hears everyone best.",
    };
    [
        first,
        "Gray text is what was said, the text below it is the translation.",
        "Remarks marked with a question mark could be meant differently. Do not rely on them.",
        "Captions float above other windows, so you can keep looking at the call or video.",
        "Conversations are saved on this computer. You can turn that off in the history.",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_ticked_off() {
        let progress = Progress {
            source: Some("Firefox".into()),
            has_microphone: false,
            is_listening: false,
        };
        let steps = steps(Purpose::Call, &progress);
        assert!(steps[0].is_done && steps[0].title.ends_with("Firefox"));
        assert!(!steps[1].is_done && !steps[2].is_done);
    }
}

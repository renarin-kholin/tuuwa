//! What the start screen offers, depending on what the user wants to do.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, Role, Window, px};

use crate::audio::SourceKind;
use crate::settings::Purpose;

/// How to put a purpose to the user.
pub struct Wording {
    icon: IconName,
    title: &'static str,
    /// What to do if there is no source to choose.
    pub nothing_yet: &'static str,
    /// What the start button says as long as nothing was chosen.
    pub not_ready: &'static str,
}

pub fn wording(purpose: Purpose) -> Wording {
    match purpose {
        Purpose::Call => Wording {
            icon: IconName::Phone,
            title: "Call or meeting",
            nothing_yet: "Join the call, and the app appears here.",
            not_ready: "Choose an app to start",
        },
        Purpose::Playback => Wording {
            icon: IconName::CirclePlay,
            title: "Video or stream",
            nothing_yet: "Start the video, and the app appears here.",
            not_ready: "Choose an app to start",
        },
        Purpose::Room => Wording {
            icon: IconName::Users,
            title: "People nearby",
            nothing_yet: "Connect a microphone, and it appears here.",
            not_ready: "Choose a microphone to start",
        },
    }
}

/// The kinds of sources that make sense for `purpose`, the most likely first.
pub fn source_kinds(purpose: Purpose) -> &'static [SourceKind] {
    match purpose {
        Purpose::Call | Purpose::Playback => &[SourceKind::Application, SourceKind::Output],
        Purpose::Room => &[SourceKind::Microphone],
    }
}

/// Lets the user say what they want to follow.
pub fn purposes(
    selected: Purpose,
    cx: &App,
    on_select: impl Fn(Purpose, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .p_1()
        .gap_1()
        .rounded_full()
        .bg(if theme.is_dark() {
            theme.foreground.opacity(0.06)
        } else {
            theme.muted
        })
        .children(Purpose::ALL.map(|purpose| {
            let Wording { icon, title, .. } = wording(purpose);
            let is_selected = purpose == selected;
            let on_select = on_select.clone();
            h_flex()
                .id(title)
                .role(Role::RadioButton)
                .aria_label(title)
                .h(px(34.))
                .px_4()
                .gap_2()
                .rounded_full()
                .cursor_pointer()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .map(|this| {
                    if is_selected {
                        this.bg(if theme.is_dark() {
                            theme.foreground.opacity(0.14)
                        } else {
                            theme.background
                        })
                        .shadow_sm()
                    } else {
                        this.text_color(theme.muted_foreground)
                            .hover(|style| style.text_color(theme.foreground))
                    }
                })
                .child(Icon::new(icon).small())
                .child(title)
                .on_click(move |_, window, cx| on_select(purpose, window, cx))
        }))
}

/// Things worth knowing while the models are downloaded.
pub const TIPS: [&str; 5] = [
    "Join a call or start a video before choosing it. Apps are listed while they play sound.",
    "Gray text is what was said, the text below it is the translation.",
    "Remarks marked with a question mark could be meant differently. Do not rely on them.",
    "Captions float above other windows, so you can keep looking at the call or video.",
    "Conversations are saved on this computer. You can turn that off in the settings.",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_source_can_be_chosen() {
        for kind in SourceKind::ALL {
            assert!(
                Purpose::ALL
                    .into_iter()
                    .any(|purpose| source_kinds(purpose).contains(&kind))
            );
        }
    }
}

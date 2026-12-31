//! The application window.

mod assets;
mod guide;
mod pickers;
mod setup;
mod workspace;

use gpui_kit::component::{ActiveTheme as _, Theme, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Subscription, Window, WindowOptions, div, px, size, svg};

pub use self::assets::Assets;
use self::setup::{ModelsReady, Setup};
use self::workspace::Workspace;
use crate::models::ModelStore;
use crate::settings::Settings;

const APP_ID: &str = "tuuwa";

/// Runs the application until its window is closed.
pub fn run(models: ModelStore) {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        gpui_kit::open_window(window_options(), cx, |window, cx| {
            cx.new(|cx| Tuuwa::new(models, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

fn window_options() -> WindowOptions {
    WindowOptions {
        app_id: Some(APP_ID.into()),
        window_min_size: Some(size(px(840.), px(480.))),
        ..TitleBar::window_options()
    }
}

/// The root view, which shows the setup until all models are present.
pub struct Tuuwa {
    screen: Screen,
    _subscriptions: Vec<Subscription>,
}

enum Screen {
    Setup(Entity<Setup>),
    Workspace(Entity<Workspace>),
}

impl Tuuwa {
    pub fn new(models: ModelStore, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Theme::sync_system_appearance(Some(window), cx);
        let mut subscriptions = vec![cx.observe_window_appearance(window, |_, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
        })];

        let screen = if models.is_complete() {
            Screen::Workspace(cx.new(|cx| Workspace::new(models, window, cx)))
        } else {
            let setup = cx.new(|cx| Setup::new(models.clone(), Settings::load(), window, cx));
            subscriptions.push(cx.subscribe_in(
                &setup,
                window,
                move |this, _, ModelsReady, window, cx| {
                    let models = models.clone();
                    let workspace = cx.new(|cx| Workspace::new(models, window, cx));
                    this.screen = Screen::Workspace(workspace);
                    cx.notify();
                },
            ));
            Screen::Setup(setup)
        };
        Self {
            screen,
            _subscriptions: subscriptions,
        }
    }
}

#[cfg(test)]
impl Tuuwa {
    fn with_workspace(workspace: Entity<Workspace>) -> Self {
        Self {
            screen: Screen::Workspace(workspace),
            _subscriptions: Vec::new(),
        }
    }

    fn workspace(&self) -> Option<Entity<Workspace>> {
        match &self.screen {
            Screen::Workspace(workspace) => Some(workspace.clone()),
            Screen::Setup(_) => None,
        }
    }
}

impl Render for Tuuwa {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(brand(cx)))
            .child(div().flex_1().min_h_0().map(|this| match &self.screen {
                Screen::Setup(setup) => this.child(setup.clone()),
                Screen::Workspace(workspace) => this.child(workspace.clone()),
            }))
    }
}

/// The emblem and the wordmark, tinted to stay readable in either theme.
fn brand(cx: &App) -> impl IntoElement {
    let color = cx.theme().foreground;
    h_flex()
        .gap_2()
        .child(
            svg()
                .path(assets::EMBLEM)
                .w(px(12.))
                .h(px(16.))
                .text_color(color),
        )
        .child(
            svg()
                .path(assets::WORDMARK)
                .w(px(60.))
                .h(px(12.))
                .text_color(color),
        )
}

/// The emblem at the size used on otherwise empty screens.
fn large_emblem(cx: &App) -> impl IntoElement {
    svg()
        .path(assets::EMBLEM)
        .w(px(48.))
        .h(px(64.))
        .text_color(cx.theme().foreground)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::HeadlessAppContext;

    use super::*;

    /// Renders the first start to the directory in `TUUWA_SCREENSHOTS`.
    #[test]
    #[ignore = "needs a GPU and writes files"]
    fn setup_screenshots() {
        let directory = std::env::var("TUUWA_SCREENSHOTS").expect("TUUWA_SCREENSHOTS is set");
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        let models = ModelStore::new("/nonexistent");
        let window = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                cx.new(|cx| Tuuwa::new(models, window, cx))
            })
            .unwrap();
        cx.run_until_parked();
        for state in ["questions", "update"] {
            window
                .update(&mut cx, |this, _, cx| {
                    let Screen::Setup(setup) = &this.screen else {
                        panic!("the models are missing");
                    };
                    setup.update(cx, |setup, cx| setup.pretend(state == "questions", cx));
                })
                .unwrap();
            cx.run_until_parked();
            cx.capture_screenshot(window.into())
                .unwrap()
                .save(format!("{directory}/setup-{state}.png"))
                .unwrap();
        }
    }
}

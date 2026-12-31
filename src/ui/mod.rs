//! The application window.

mod assets;
mod captions;
mod download;
mod guide;
mod history;
mod pickers;
mod settings;
mod setup;
mod workspace;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, Global, Pixels, Size, Subscription, Window, WindowBounds, WindowOptions,
    div, px, size, svg,
};

use tracing::warn;

pub use self::assets::Assets;
use self::setup::{ModelsReady, Setup};
use self::workspace::Workspace;
use crate::desktop;
use crate::models::ModelStore;
use crate::settings::{Appearance, Settings, TextSize};

const APP_ID: &str = "tuuwa";

/// Runs the application until its window is closed.
pub fn run(models: ModelStore) {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(window_options(cx), cx, |window, cx| {
            // Captions may still be open, but are of no use on their own.
            let main_window = window.window_handle().window_id();
            cx.on_window_closed(move |cx, closed| {
                if closed == main_window {
                    cx.quit();
                }
            })
            .detach();
            cx.new(|cx| Tuuwa::new(models, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Large enough to read along comfortably, but leaving room for other windows.
const WINDOW_SIZE: Size<Pixels> = size(px(1040.), px(720.));
const MIN_WINDOW_SIZE: Size<Pixels> = size(px(840.), px(480.));

fn window_options(cx: &App) -> WindowOptions {
    let screen = cx.primary_display().map(|display| display.bounds().size);
    let size = fit_window(screen);
    WindowOptions {
        app_id: Some(APP_ID.into()),
        window_bounds: Some(WindowBounds::centered(None, size, cx)),
        window_min_size: Some(MIN_WINDOW_SIZE),
        ..TitleBar::window_options()
    }
}

/// Chooses the size of a new window, which is smaller than usual on small screens.
fn fit_window(screen: Option<Size<Pixels>>) -> Size<Pixels> {
    const SHARE: f32 = 0.85;
    let Some(screen) = screen.filter(|screen| screen.width > px(0.) && screen.height > px(0.))
    else {
        return WINDOW_SIZE;
    };
    size(
        WINDOW_SIZE
            .width
            .min(screen.width * SHARE)
            .max(MIN_WINDOW_SIZE.width),
        WINDOW_SIZE
            .height
            .min(screen.height * SHARE)
            .max(MIN_WINDOW_SIZE.height),
    )
}

/// The user's wish regarding light and dark colors, for whenever the system changes.
struct ChosenAppearance(Appearance);

impl Global for ChosenAppearance {}

/// Makes the interface look the way the user wants.
fn apply_appearance(settings: &Settings, window: &mut Window, cx: &mut App) {
    cx.set_global(ChosenAppearance(settings.appearance));
    update_theme(window, cx);
    Theme::global_mut(cx).font_size = match settings.text_size {
        TextSize::Small => px(14.),
        TextSize::Medium => px(16.),
        TextSize::Large => px(19.),
    };
    cx.refresh_windows();
}

fn update_theme(window: &mut Window, cx: &mut App) {
    let appearance = cx
        .try_global::<ChosenAppearance>()
        .map_or(Appearance::System, |chosen| chosen.0);
    match appearance {
        Appearance::System => Theme::sync_system_appearance(Some(window), cx),
        Appearance::Light => Theme::change(ThemeMode::Light, Some(window), cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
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
        let settings = Settings::load();
        apply_appearance(&settings, window, cx);
        if settings.shows_in_menu
            && let Err(error) = desktop::add_to_menu()
        {
            warn!("could not add Tuuwa to the application menu: {error:#}");
        }
        let mut subscriptions = vec![cx.observe_window_appearance(window, |_, window, cx| {
            update_theme(window, cx);
        })];

        let screen = if models.is_complete(settings.models) {
            Screen::Workspace(cx.new(|cx| Workspace::new(models, window, cx)))
        } else {
            let setup = cx.new(|cx| Setup::new(models.clone(), settings, window, cx));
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

    #[test]
    fn windows_fit_the_screen() {
        assert_eq!(fit_window(None), WINDOW_SIZE);
        assert_eq!(fit_window(Some(size(px(2560.), px(1440.)))), WINDOW_SIZE);
        let laptop = fit_window(Some(size(px(1366.), px(768.))));
        assert_eq!(laptop.width, WINDOW_SIZE.width);
        assert!(laptop.height < px(768. * 0.9));
        assert_eq!(
            fit_window(Some(size(px(800.), px(600.)))).width,
            MIN_WINDOW_SIZE.width
        );
    }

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

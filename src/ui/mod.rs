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

use std::ops::DerefMut as _;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeMode, TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Action, App, Context, Entity, Global, Hsla, KeyBinding, Pixels, Size, Subscription, Window,
    WindowBounds, WindowOptions, actions, div, px, size, svg,
};
#[cfg(target_os = "macos")]
use gpui_kit::{Menu, MenuItem};

pub use self::assets::Assets;
use self::setup::{ModelsReady, Setup};
use self::workspace::Workspace;
use crate::models::ModelStore;
use crate::settings::{Appearance, Settings, TextSize};

const APP_ID: &str = "tuuwa";

actions!(
    tuuwa,
    [
        ToggleHistory,
        SearchHistory,
        ToggleCaptions,
        OpenSettings,
        NewConversation,
        GoBack,
    ]
);
#[cfg(target_os = "macos")]
actions!(tuuwa, [Quit]);

/// The same shortcuts that other applications use for these, with Command on a Mac and
/// Control elsewhere.
fn key_bindings() -> [KeyBinding; 6] {
    macro_rules! key {
        ($key:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $key)
            } else {
                concat!("ctrl-", $key)
            }
        };
    }
    [
        KeyBinding::new(key!("b"), ToggleHistory, None),
        KeyBinding::new(key!("f"), SearchHistory, None),
        KeyBinding::new(key!("shift-c"), ToggleCaptions, None),
        KeyBinding::new(key!(","), OpenSettings, None),
        KeyBinding::new(key!("n"), NewConversation, None),
        KeyBinding::new("escape", GoBack, None),
    ]
}

/// Adds what every application on a Mac has at the top of the screen.
#[cfg(target_os = "macos")]
fn add_menu_bar(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus([
        Menu::new("Tuuwa").items([
            MenuItem::action("Settings...", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Quit Tuuwa", Quit),
        ]),
        Menu::new("Conversation").items([
            MenuItem::action("New", NewConversation),
            MenuItem::action("Search", SearchHistory),
        ]),
        Menu::new("View").items([
            MenuItem::action("Conversations", ToggleHistory),
            MenuItem::action("Captions", ToggleCaptions),
        ]),
    ]);
}

/// Runs the application until its window is closed.
pub fn run(models: ModelStore) {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys(key_bindings());
        #[cfg(target_os = "macos")]
        add_menu_bar(cx);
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
const MIN_WINDOW_SIZE: Size<Pixels> = size(px(840.), px(560.));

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
        #[cfg(target_os = "linux")]
        if settings.shows_in_menu
            && let Err(error) = crate::desktop::add_to_menu()
        {
            tracing::warn!("could not add Tuuwa to the application menu: {error:#}");
        }
        let mut subscriptions = vec![cx.observe_window_appearance(window, |_, window, cx| {
            update_theme(window, cx);
        })];

        Self::handle_action(Workspace::toggle_history, ToggleHistory, window, cx);
        Self::handle_action(Workspace::search_history, SearchHistory, window, cx);
        Self::handle_action(Workspace::toggle_captions, ToggleCaptions, window, cx);
        Self::handle_action(Workspace::open_settings, OpenSettings, window, cx);
        Self::handle_action(Workspace::start_over, NewConversation, window, cx);
        Self::handle_action(Workspace::go_back, GoBack, window, cx);

        let screen = if models.is_complete(settings.models) {
            let workspace = cx.new(|cx| Workspace::new(models, window, cx));
            // The title bar shows which parts of it are open.
            cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
            Screen::Workspace(workspace)
        } else {
            let setup = cx.new(|cx| Setup::new(models.clone(), settings, window, cx));
            subscriptions.push(cx.subscribe_in(
                &setup,
                window,
                move |this, _, ModelsReady, window, cx| {
                    let models = models.clone();
                    let workspace = cx.new(|cx| Workspace::new(models, window, cx));
                    cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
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
}

impl Tuuwa {
    /// Has the workspace handle an action, whatever has the focus.
    fn handle_action<A: Action>(
        handler: fn(&mut Workspace, &mut Window, &mut Context<Workspace>),
        _: A,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (this, window) = (cx.weak_entity(), window.window_handle());
        cx.deref_mut().on_action(move |_: &A, cx| {
            let this = this.clone();
            // The window is still busy with the key that caused this.
            cx.defer(move |cx| {
                // Fails only if the window is closing.
                let _ = window.update(cx, |_, window, cx| {
                    let workspace = this.upgrade().and_then(|this| this.read(cx).workspace());
                    if let Some(workspace) = workspace {
                        workspace.update(cx, |workspace, cx| handler(workspace, window, cx));
                    }
                });
            });
        });
    }

    fn workspace(&self) -> Option<Entity<Workspace>> {
        match &self.screen {
            Screen::Workspace(workspace) => Some(workspace.clone()),
            Screen::Setup(_) => None,
        }
    }

    /// What concerns the window as a whole, where people look for it.
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workspace) = self.workspace() else {
            return TitleBar::new().child(brand(cx));
        };
        let (shows_history, shows_captions, shows_settings) = workspace.read(cx).open_parts();
        let button = |id: &'static str, icon| Button::new(id).ghost().small().icon(icon);
        // On Windows, clicks move the window wherever the title bar is not covered.
        let covered = || h_flex().occlude();
        TitleBar::new().child(
            h_flex()
                .w_full()
                .justify_between()
                .pr_2()
                .child(
                    h_flex()
                        .gap_3()
                        .when(!shows_settings, |this| {
                            this.child(
                                covered().child(
                                    button("history", IconName::PanelLeft)
                                        .tooltip_with_action("Conversations", &ToggleHistory, None)
                                        .toggled(shows_history)
                                        .on_click(|_, window, cx| {
                                            window.dispatch_action(Box::new(ToggleHistory), cx);
                                        }),
                                ),
                            )
                        })
                        .child(brand(cx)),
                )
                .child(
                    covered()
                        .gap_1()
                        .child(
                            button("captions", IconName::Captions)
                                .label("Captions")
                                .tooltip_with_action(
                                    "Show captions above all other windows",
                                    &ToggleCaptions,
                                    None,
                                )
                                .toggled(shows_captions)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(ToggleCaptions), cx);
                                }),
                        )
                        .child(
                            button("settings", IconName::Settings)
                                .label("Settings")
                                .tooltip_with_action("Settings", &OpenSettings, None)
                                .toggled(shows_settings)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(OpenSettings), cx);
                                }),
                        ),
                ),
        )
    }
}

impl Render for Tuuwa {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_title_bar(cx))
            .child(div().flex_1().min_h_0().map(|this| match &self.screen {
                Screen::Setup(setup) => this.child(setup.clone()),
                Screen::Workspace(workspace) => this.child(workspace.clone()),
            }))
    }
}

/// The background of something that lies above the rest. Shadows cannot be seen on
/// dark backgrounds, so it is lighter there.
fn raised(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        theme.background.blend(theme.foreground.opacity(0.045))
    } else {
        theme.background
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
    fn shortcuts_are_valid() {
        // Creating an invalid one panics.
        assert!(!key_bindings().is_empty());
    }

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

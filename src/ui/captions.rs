//! Captions that float above all other windows.
//!
//! They are as unobtrusive as possible: they disappear when nobody speaks, and
//! clicks go through to whatever is below, except on a few small buttons.
//!
//! Desktops do not let users move an overlay. It therefore covers the whole screen,
//! invisibly, and the captions are moved within it.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
#[cfg(target_os = "linux")]
use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, LayerShellOptions};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, AsyncApp, Bounds, Context, CursorStyle, DisplayId, Entity, FontWeight, Hsla,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Result, Role, Size, Subscription,
    Task, Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowKind,
    WindowOptions, black, div, hsla, point, px, size, white,
};
#[cfg(target_os = "linux")]
use tracing::warn;

use super::APP_ID;
use super::workspace::{Workspace, speaker_color};
use crate::settings::{CaptionPlace, TextSize};
use crate::speech::Speaker;

const MAX_SIZE: Size<Pixels> = size(px(960.), px(240.));
/// Large enough to hit without aiming, as the text around it lets clicks through.
const BUTTON: Pixels = px(34.);
const BUTTONS: usize = 3;
/// How often to check whether captions are outdated.
const REFRESH_INTERVAL: Duration = Duration::from_millis(500);
/// How long the buttons can be seen after opening, even if nobody speaks.
const INTRODUCTION: Duration = Duration::from_secs(8);

/// Something that was just said.
pub struct Caption {
    pub speaker: Option<Speaker>,
    pub name: String,
    pub text: String,
    /// Whether the text may still change.
    pub is_draft: bool,
}

pub struct Captions {
    workspace: Entity<Workspace>,
    kind: Kind,
    is_new: bool,
    /// Whether anything is shown at the moment.
    is_visible: bool,
    /// While being moved: the new place, and where the user grabbed it.
    moving: Option<(CaptionPlace, Point<Pixels>)>,
    /// Where clicks are accepted at the moment.
    clickable: Option<Bounds<Pixels>>,
    _subscription: Subscription,
    _tasks: [Task<()>; 2],
}

/// How the captions stay above other windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// As a part of an overlay that covers the screen.
    #[cfg_attr(not(target_os = "linux"), expect(dead_code))]
    Overlay,
    /// As an ordinary window, on desktops without overlays.
    Popup,
}

/// The part of a screen to show captions on.
#[derive(Clone, Copy)]
pub struct Screen {
    pub display: Option<DisplayId>,
    pub size: Size<Pixels>,
}

/// Opens the captions above all other windows, if the desktop supports that.
pub async fn open(
    workspace: Entity<Workspace>,
    screen: Screen,
    cx: &mut AsyncApp,
) -> Result<AnyWindowHandle> {
    let open = |cx: &mut AsyncApp, kind| {
        let workspace = workspace.clone();
        cx.update(|cx| {
            cx.open_window(window_options(kind, screen), move |_, cx| {
                cx.new(|cx| Captions::new(workspace, kind, cx))
            })
        })
    };
    #[cfg(target_os = "linux")]
    match open(cx, Kind::Overlay).await {
        Ok(window) => return Ok(window.into()),
        // X11 and GNOME do not know overlays, but keep popups above other windows.
        Err(error) => warn!("could not open an overlay, using a popup instead: {error:#}"),
    }
    Ok(open(cx, Kind::Popup).await?.into())
}

fn window_options(kind: Kind, screen: Screen) -> WindowOptions {
    let bounds = match kind {
        Kind::Overlay => Bounds {
            origin: Point::default(),
            size: screen.size,
        },
        Kind::Popup => Bounds {
            origin: point(
                (screen.size.width - MAX_SIZE.width) / 2.,
                screen.size.height * 0.9 - MAX_SIZE.height,
            ),
            size: MAX_SIZE,
        },
    };
    let window_kind = match kind {
        #[cfg(target_os = "linux")]
        Kind::Overlay => WindowKind::LayerShell(LayerShellOptions {
            namespace: format!("{APP_ID}-captions"),
            anchor: Anchor::all(),
            // Cover panels as well, instead of leaving room for them.
            exclusive_zone: Some(px(-1.)),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..LayerShellOptions::default()
        }),
        _ => WindowKind::PopUp,
    };
    WindowOptions {
        app_id: Some(APP_ID.into()),
        titlebar: None,
        display_id: screen.display,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        focus: false,
        kind: window_kind,
        ..WindowOptions::default()
    }
}

/// Where the captions and their buttons are within the window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    area: Bounds<Pixels>,
    buttons: Bounds<Pixels>,
    /// Whether the text grows upwards from the buttons.
    is_lower: bool,
}

impl Layout {
    fn new(place: CaptionPlace, screen: Size<Pixels>) -> Self {
        let area = Size {
            width: MAX_SIZE.width.min(screen.width),
            height: MAX_SIZE.height.min(screen.height),
        };
        let is_lower = place.y >= 0.5;
        // The center of the row with the buttons, which stays where it is when
        // moving the captions from one half of the screen to the other.
        let row = (screen.height * place.y).clamp(BUTTON / 2., screen.height - BUTTON / 2.);
        let origin = point(
            (screen.width * place.x - area.width / 2.).clamp(px(0.), screen.width - area.width),
            if is_lower {
                row + BUTTON / 2. - area.height
            } else {
                row - BUTTON / 2.
            },
        );
        let area = Bounds { origin, size: area };
        let buttons = size(BUTTON * BUTTONS as f32, BUTTON);
        Self {
            area,
            buttons: Bounds {
                origin: point(area.right() - buttons.width, row - BUTTON / 2.),
                size: buttons,
            },
            is_lower,
        }
    }

    /// The place that corresponds to this layout, which is always on the screen.
    fn place(&self, screen: Size<Pixels>) -> CaptionPlace {
        CaptionPlace {
            x: self.area.center().x / screen.width,
            y: self.buttons.center().y / screen.height,
        }
    }
}

impl Captions {
    pub fn new(workspace: Entity<Workspace>, kind: Kind, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&workspace, |_, _, cx| cx.notify());
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                let update = this.update(cx, |this, cx| {
                    // Only captions that are there can be outdated.
                    if this.is_visible {
                        cx.notify();
                    }
                });
                if update.is_err() {
                    return;
                }
            }
        });
        let introduction = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(INTRODUCTION).await;
            // Fails only if the captions were closed in the meantime.
            let _ = this.update(cx, |this, cx| {
                this.is_new = false;
                cx.notify();
            });
        });
        Self {
            workspace,
            kind,
            is_new: true,
            is_visible: false,
            moving: None,
            clickable: None,
            _subscription: subscription,
            _tasks: [refresh, introduction],
        }
    }

    fn layout(&self, window: &Window, cx: &Context<Self>) -> Layout {
        let place = match self.kind {
            // The window itself is moved.
            Kind::Popup => CaptionPlace { x: 0.5, y: 1. },
            Kind::Overlay => match self.moving {
                Some((place, _)) => place,
                None => self.workspace.read(cx).settings().caption_place,
            },
        };
        Layout::new(place, window.viewport_size())
    }

    fn start_moving(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.kind == Kind::Popup {
            window.start_window_move();
            return;
        }
        let layout = self.layout(window, cx);
        let grabbed = event.position - point(layout.area.center().x, layout.buttons.center().y);
        self.moving = Some((layout.place(window.viewport_size()), grabbed));
        cx.notify();
    }

    fn continue_moving(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((place, grabbed)) = &mut self.moving else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_moving(cx);
            return;
        }
        let screen = window.viewport_size();
        let center = event.position - *grabbed;
        let wanted = CaptionPlace {
            x: center.x / screen.width,
            y: center.y / screen.height,
        };
        *place = Layout::new(wanted, screen).place(screen);
        cx.notify();
    }

    fn finish_moving(&mut self, cx: &mut Context<Self>) {
        if let Some((place, _)) = self.moving.take() {
            self.workspace.update(cx, |workspace, cx| {
                workspace.change_settings(|settings| settings.caption_place = place, cx);
            });
            cx.notify();
        }
    }

    /// Lets clicks through to the windows below, except on `clickable`.
    fn update_input_region(&mut self, clickable: Option<Bounds<Pixels>>, window: &Window) {
        // An empty region is different from none, which would catch all clicks.
        let clickable = clickable.unwrap_or_default();
        if self.clickable != Some(clickable) {
            self.clickable = Some(clickable);
            window.set_input_region(Some(&[clickable]));
        }
    }

    fn render_buttons(&self, layout: Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |label: &'static str, icon: IconName| {
            h_flex()
                .id(label)
                .role(Role::Button)
                .aria_label(label)
                .size(BUTTON)
                .justify_center()
                .cursor_pointer()
                .hover(|style| style.bg(white().opacity(0.2)))
                .child(Icon::new(icon).small())
        };
        let cursor = if self.moving.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        h_flex()
            .absolute()
            .left(layout.buttons.left())
            .top(layout.buttons.top())
            .rounded_md()
            .overflow_hidden()
            .bg(black().opacity(0.6))
            .text_color(white().opacity(0.8))
            .child(
                button("Drag to move", IconName::GripVertical)
                    .cursor(cursor)
                    // Windows moves the window itself when this is dragged.
                    .when(self.kind == Kind::Popup, |this| {
                        this.window_control_area(WindowControlArea::Drag)
                    })
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::start_moving)),
            )
            .child(
                button("Change the text size", IconName::ALargeSmall).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.workspace.update(cx, |workspace, cx| {
                            workspace.change_settings(
                                |settings| settings.caption_size = settings.caption_size.next(),
                                cx,
                            );
                        });
                    },
                )),
            )
            .child(
                button("Close captions", IconName::X).on_click(cx.listener(|this, _, _, cx| {
                    this.workspace
                        .update(cx, |workspace, cx| workspace.close_captions(cx));
                })),
            )
    }
}

impl Render for Captions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.layout(window, cx);
        let captions = self.workspace.read(cx).captions();
        let is_moving = self.moving.is_some();
        self.is_visible = self.is_new || is_moving || !captions.is_empty();
        self.update_input_region(self.is_visible.then_some(layout.buttons), window);

        let text_size = match self.workspace.read(cx).settings().caption_size {
            TextSize::Small => px(16.),
            TextSize::Medium => px(21.),
            TextSize::Large => px(28.),
        };
        let is_empty = captions.is_empty();
        let area = v_flex()
            .absolute()
            .left(layout.area.left())
            .top(layout.area.top())
            .w(layout.area.size.width)
            .h(layout.area.size.height)
            .items_center()
            .map(|this| {
                if layout.is_lower {
                    this.justify_end()
                } else {
                    this.justify_start()
                }
            })
            // Keep clear of the buttons.
            .px(BUTTON * BUTTONS as f32 + px(12.))
            .text_size(text_size)
            .line_height(text_size * 1.35)
            .text_color(white())
            .when(is_empty, |this| {
                this.child(caption_box().child("Captions appear here when someone speaks."))
            })
            .when(!is_empty, |this| {
                this.child(caption_box().children(captions.into_iter().map(render_caption)))
            });
        div()
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(Self::continue_moving))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_moving(cx)),
            )
            .when(self.is_visible, |this| {
                this.child(area).child(self.render_buttons(layout, cx))
            })
    }
}

/// Holds the captions, cutting off the oldest if there is too much text.
fn caption_box() -> gpui_kit::Div {
    v_flex()
        .max_w_full()
        .max_h_full()
        .overflow_hidden()
        .justify_end()
        .gap_1()
        .px_4()
        .py_2()
        .rounded_lg()
        .bg(black().opacity(0.78))
}

fn render_caption(caption: Caption) -> impl IntoElement {
    let color: Hsla = match caption.speaker {
        None | Some(Speaker::User) => hsla(0., 0., 0.75, 1.),
        speaker => speaker_color(speaker, true),
    };
    h_flex()
        .w_full()
        .items_start()
        .gap_3()
        .when(caption.is_draft, |this| this.opacity(0.85))
        .child(
            div()
                .flex_shrink_0()
                .text_color(color)
                .font_weight(FontWeight::MEDIUM)
                .child(caption.name),
        )
        .child(div().flex_1().min_w_0().child(caption.text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size<Pixels> = size(px(1920.), px(1080.));

    #[test]
    fn captions_never_leave_the_screen() {
        for (x, y) in [(-1., -1.), (2., 2.), (0., 1.), (0.5, 0.5)] {
            let layout = Layout::new(CaptionPlace { x, y }, SCREEN);
            assert!(layout.area.left() >= px(0.) && layout.area.right() <= SCREEN.width);
            assert!(layout.buttons.top() >= px(0.) && layout.buttons.bottom() <= SCREEN.height);
        }
    }

    #[test]
    fn the_handle_stays_under_the_pointer() {
        // Crossing the middle of the screen turns the text around, but not the buttons.
        let above = Layout::new(CaptionPlace { x: 0.5, y: 0.499 }, SCREEN);
        let below = Layout::new(CaptionPlace { x: 0.5, y: 0.501 }, SCREEN);
        assert!(!above.is_lower && below.is_lower);
        assert!((below.buttons.top() - above.buttons.top()).abs() < px(3.));
    }

    #[test]
    fn places_survive_being_laid_out() {
        let place = CaptionPlace { x: 0.6, y: 0.25 };
        let restored = Layout::new(place, SCREEN).place(SCREEN);
        assert!((restored.x - place.x).abs() < 1e-3 && (restored.y - place.y).abs() < 1e-3);
    }
}

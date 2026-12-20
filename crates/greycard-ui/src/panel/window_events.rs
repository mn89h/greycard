//! The window's own winit events, heard before Slint routes them: the
//! mouse's side buttons and what goes with them (`side_buttons`), the
//! pointer over the filmstrip, and no frame drawn while the window is
//! minimized.
//!
//! A minimized window shows nothing, but Slint draws whenever it is
//! asked to: a develop landing, a scope's bins, a slider's timer. On
//! Windows winit reports no occlusion, and Slint's winit backend passes
//! over the zero size a minimize resizes the window to, so the surface
//! keeps its full size. A frame then finds the swapchain out of date,
//! and femtovg's wgpu renderer configures it again at that size; when
//! the frame still fails it is skipped and the next asked for. Each
//! configure is a new swapchain on a window that has no size, and one
//! AMD Vulkan driver held on to their memory until the device ran out
//! (issue 195). So a `RedrawRequested` while winit says the window is
//! minimized goes no further: Slint neither draws nor configures. The
//! frame it wanted is asked for again as the window comes back.
//!
//! Nothing else waits on a frame: a develop is taken in as it is
//! delivered (its state, its pictures, its saves), and only goes up
//! onto the GPU at the start of the next frame drawn, the one the
//! window comes back with. Where winit cannot say (Wayland), every
//! frame is drawn as before; so is a frame Slint draws from macOS's
//! display link, which never passes through here.

use slint::ComponentHandle;
use slint::winit_030::EventResult;
use slint::winit_030::winit::event::WindowEvent;

use crate::App;
use crate::panel::side_buttons::SideButtons;

/// Whether a redraw is drawn: not while the window is minimized, and
/// always where the platform does not say (`None`, Wayland).
pub(crate) fn draws(minimized: Option<bool>) -> bool {
    minimized != Some(true)
}

/// What the hook does with one event, as far as drawing goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frame {
    /// Slint has the event as ever.
    Go,
    /// A redraw while minimized: Slint does not have it.
    Hold,
    /// The first event since redraws were held, with the window shown
    /// again: Slint has it, and a frame is asked for.
    Restored { held: u64 },
}

/// The redraws held while the window is minimized.
#[derive(Debug, Default)]
pub(crate) struct Held {
    count: u64,
}

impl Held {
    /// One event: `redraw` whether it is a `RedrawRequested`, and
    /// `minimized` winit's word on the window, asked only for a redraw
    /// or while redraws are held (on X11 it is a round trip to the
    /// server, which every mouse move should not make).
    pub(crate) fn event(
        &mut self,
        redraw: bool,
        minimized: impl FnOnce() -> Option<bool>,
    ) -> Frame {
        if !redraw && self.count == 0 {
            return Frame::Go;
        }
        if !draws(minimized()) {
            if redraw {
                self.count += 1;
                return Frame::Hold;
            }
            return Frame::Go;
        }
        match std::mem::take(&mut self.count) {
            0 => Frame::Go,
            held => Frame::Restored { held },
        }
    }
}

/// winit's word on whether `window` is minimized: None on Wayland, and
/// on a window that has no winit window (the tests' backend).
pub(crate) fn minimized(window: &slint::Window) -> Option<bool> {
    use slint::winit_030::WinitWindowAccessor;
    window.with_winit_window(|w| w.is_minimized()).flatten()
}

/// The frame the window comes back with. Slint's own request goes
/// nowhere while it holds one as pending, which a held redraw leaves
/// it doing until its frame timer next looks, so winit is asked too.
fn ask_for_frame(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    window.request_redraw();
    window.with_winit_window(|w| w.request_redraw());
}

/// Returns whether `at` lies inside `area` (`(left, top, width, height)` in
/// logical pixels). Returns `false` when `at` is `None`.
fn over_area(at: Option<(f32, f32)>, area: (f32, f32, f32, f32)) -> bool {
    let (left, top, wide, high) = area;
    at.is_some_and(|(x, y)| x >= left && x < left + wide && y >= top && y < top + high)
}

/// Tracks pointer position and button state for filmstrip hover reveal.
#[derive(Debug, Default)]
struct Pointer {
    at: Option<(f32, f32)>,
    down: bool,
}

impl Pointer {
    /// Updates pointer state from `event` and returns whether the pointer is
    /// over the filmstrip area, or `None` if the state should not change.
    /// While a mouse button is held, leaving the strip does not clear hover
    /// until the button is released or the window loses focus.
    fn event(&mut self, app: &App, window: &slint::Window, event: &WindowEvent) -> Option<bool> {
        use slint::winit_030::winit::event::ElementState;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let at = position.to_logical::<f32>(f64::from(window.scale_factor()));
                self.at = Some((at.x, at.y));
            }
            WindowEvent::CursorLeft { .. } => self.at = None,
            WindowEvent::MouseInput { state, .. } => {
                self.down = *state == ElementState::Pressed;
            }
            WindowEvent::Focused(false) => {
                self.down = false;
                self.at = None;
                return Some(false);
            }
            _ => return None,
        }
        let strip = (
            app.get_strip_area_left(),
            app.get_strip_area_top(),
            app.get_strip_area_wide(),
            app.get_strip_area_high(),
        );
        let over = over_area(self.at, strip);
        (over || !self.down).then_some(over)
    }
}

/// The environment variable overriding integrated client-side window
/// decorations: `0` / `false` disables them, `1` / `true` enables them.
const CSD_ENV: &str = "GREYCARD_CSD";

/// Whether integrated client-side window decorations (no separate OS/winit
/// titlebar, controls folded into the top bar) are active for this launch:
/// off for headless captures, else `GREYCARD_CSD` when set, defaulting to
/// enabled on Linux.
pub(crate) fn integrated_chrome_enabled(capture: bool) -> bool {
    integrated_chrome_in(
        capture,
        cfg!(target_os = "linux"),
        std::env::var(CSD_ENV).ok().as_deref(),
    )
}

fn integrated_chrome_in(capture: bool, default_on: bool, env: Option<&str>) -> bool {
    if capture {
        return false;
    }
    match env.map(str::trim) {
        Some("0" | "false" | "FALSE" | "no" | "NO" | "off" | "OFF") => false,
        Some("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON") => true,
        _ => default_on,
    }
}

/// Maps the Slint resize-edge code (`0..=7`) to winit's `ResizeDirection`.
fn resize_direction(code: i32) -> Option<slint::winit_030::winit::window::ResizeDirection> {
    use slint::winit_030::winit::window::ResizeDirection as D;
    Some(match code {
        0 => D::North,
        1 => D::South,
        2 => D::West,
        3 => D::East,
        4 => D::NorthWest,
        5 => D::NorthEast,
        6 => D::SouthWest,
        7 => D::SouthEast,
        _ => return None,
    })
}

/// Installs the winit window-event hook for mouse side buttons, filmstrip
/// pointer tracking, integrated window chrome controls, and pausing
/// redraws while minimized. No-op on other backends.
pub(crate) fn install(app: &App) {
    use slint::winit_030::WinitWindowAccessor;
    let weak = app.as_weak();
    let mut buttons = SideButtons::default();
    let mut held = Held::default();
    let mut pointer = Pointer::default();
    app.window().on_winit_window_event(move |window, event| {
        let redraw = matches!(event, WindowEvent::RedrawRequested);
        let frame = held.event(redraw, || minimized(window));
        if matches!(event, WindowEvent::Resized(_))
            && let Some(app) = weak.upgrade()
            && app.get_integrated_chrome()
            && let Some(maximized) =
                window.with_winit_window(|w| w.is_maximized() || w.fullscreen().is_some())
            && app.get_window_maximized() != maximized
        {
            app.set_window_maximized(maximized);
        }
        if let Some(app) = weak.upgrade()
            && let Some(over) = pointer.event(&app, window, event)
        {
            let marks = app.global::<crate::StripMarks>();
            if marks.get_pointer_in() != over {
                marks.set_pointer_in(over);
            }
        }
        let result = weak
            .upgrade()
            .map_or(EventResult::Propagate, |app| buttons.event(&app, event));
        match frame {
            Frame::Go => result,
            Frame::Hold => {
                if held.count == 1 {
                    tracing::info!("window: minimized; its frames are held until it is shown");
                }
                EventResult::PreventDefault
            }
            Frame::Restored { held } => {
                tracing::info!("window: shown again, {held} redraw(s) held while minimized");
                // A redraw is drawn as it goes on.
                if !redraw {
                    ask_for_frame(window);
                }
                result
            }
        }
    });
    // Integrated header bar controls (no-ops when no winit window exists).
    {
        let weak = app.as_weak();
        app.on_window_drag(move || {
            if let Some(app) = weak.upgrade() {
                app.window().with_winit_window(|w| {
                    let _ = w.drag_window();
                });
            }
        });
    }
    {
        let weak = app.as_weak();
        app.on_window_minimize(move || {
            if let Some(app) = weak.upgrade() {
                app.window().with_winit_window(|w| {
                    w.set_minimized(true);
                });
            }
        });
    }
    {
        let weak = app.as_weak();
        app.on_window_maximize_toggle(move || {
            if let Some(app) = weak.upgrade()
                && let Some(next) = app.window().with_winit_window(|w| {
                    let next = !w.is_maximized();
                    w.set_maximized(next);
                    next
                })
            {
                app.set_window_maximized(next);
            }
        });
    }
    {
        let weak = app.as_weak();
        app.on_window_menu(move |x, y| {
            if let Some(app) = weak.upgrade() {
                app.window().with_winit_window(|w| {
                    w.show_window_menu(slint::winit_030::winit::dpi::LogicalPosition::new(x, y));
                });
            }
        });
    }
    {
        let weak = app.as_weak();
        app.on_window_resize(move |code| {
            if let Some(dir) = resize_direction(code)
                && let Some(app) = weak.upgrade()
            {
                app.window().with_winit_window(|w| {
                    let _ = w.drag_resize_window(dir);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_over_an_area_inside_its_box() {
        let strip = (48.0, 700.0, 1200.0, 200.0);
        assert!(over_area(Some((48.0, 700.0)), strip));
        assert!(over_area(Some((1247.0, 899.0)), strip));
        assert!(!over_area(Some((1248.0, 800.0)), strip), "right edge");
        assert!(!over_area(Some((600.0, 699.0)), strip), "above strip");
        assert!(!over_area(None, strip));
    }

    /// Events as winit hands them, each with the window minimized or
    /// not as winit says; what the hook does with each, and how often
    /// it asked.
    fn run(events: &[(bool, Option<bool>)]) -> (Vec<Frame>, usize) {
        let mut held = Held::default();
        let mut asked = 0;
        let frames = events
            .iter()
            .map(|&(redraw, minimized)| {
                held.event(redraw, || {
                    asked += 1;
                    minimized
                })
            })
            .collect();
        (frames, asked)
    }

    #[test]
    fn a_redraw_is_drawn_unless_the_window_is_minimized() {
        assert!(draws(Some(false)));
        assert!(!draws(Some(true)));
        assert!(draws(None), "Wayland: as before");
    }

    /// Minimized: every redraw held, the other events Slint's; the
    /// first event shown again asks for the frame, once.
    #[test]
    fn redraws_are_held_while_minimized_and_asked_for_on_restore() {
        let (redraw, other) = (true, false);
        let (frames, _) = run(&[
            (redraw, Some(false)),
            (other, Some(true)),
            (redraw, Some(true)),
            (redraw, Some(true)),
            (other, Some(true)),
            (redraw, Some(true)),
            (other, Some(false)),
            (redraw, Some(false)),
            (other, Some(false)),
        ]);
        use Frame::*;
        assert_eq!(
            frames,
            [Go, Go, Hold, Hold, Go, Hold, Restored { held: 3 }, Go, Go]
        );
    }

    /// The window back with a redraw of its own (an X11 expose): that
    /// redraw is the frame.
    #[test]
    fn a_redraw_on_restore_is_drawn() {
        let (frames, _) = run(&[(true, Some(true)), (true, Some(false))]);
        assert_eq!(frames, [Frame::Hold, Frame::Restored { held: 1 }]);
    }

    /// Where winit cannot say, nothing is held.
    #[test]
    fn nothing_is_held_on_wayland() {
        let (frames, _) = run(&[(true, None), (false, None), (true, None)]);
        assert!(frames.iter().all(|&f| f == Frame::Go), "{frames:?}");
    }

    /// The window is asked of only for a redraw, or while redraws are
    /// held: not for every mouse move.
    #[test]
    fn the_window_is_asked_only_when_it_matters() {
        let (_, asked) = run(&[
            (false, Some(false)),
            (false, Some(false)),
            (true, Some(false)),
        ]);
        assert_eq!(asked, 1);
        let (_, asked) = run(&[
            (true, Some(true)),
            (false, Some(true)),
            (false, Some(false)),
        ]);
        assert_eq!(asked, 3);
        let (_, asked) = run(&[
            (true, Some(true)),
            (false, Some(false)),
            (false, Some(false)),
        ]);
        assert_eq!(asked, 2, "none after the restore");
    }

    /// On the tests' backend there is no winit window: nothing to say,
    /// so every frame is drawn.
    #[test]
    fn a_window_with_no_winit_window_draws() {
        let app = crate::testing::window(1);
        assert_eq!(minimized(app.window()), None);
        assert!(draws(minimized(app.window())));
    }

    #[test]
    fn integrated_chrome_honors_capture_and_env() {
        assert!(!integrated_chrome_in(true, true, Some("1")));
        assert!(integrated_chrome_in(false, true, None));
        assert!(!integrated_chrome_in(false, false, None));
        assert!(!integrated_chrome_in(false, true, Some("0")));
        assert!(!integrated_chrome_in(false, true, Some("false")));
        assert!(integrated_chrome_in(false, false, Some("1")));
        assert!(integrated_chrome_in(false, false, Some("true")));
    }

    #[test]
    fn resize_direction_maps_all_eight_edges_and_corners() {
        use slint::winit_030::winit::window::ResizeDirection as D;
        assert_eq!(resize_direction(0), Some(D::North));
        assert_eq!(resize_direction(1), Some(D::South));
        assert_eq!(resize_direction(2), Some(D::West));
        assert_eq!(resize_direction(3), Some(D::East));
        assert_eq!(resize_direction(4), Some(D::NorthWest));
        assert_eq!(resize_direction(5), Some(D::NorthEast));
        assert_eq!(resize_direction(6), Some(D::SouthWest));
        assert_eq!(resize_direction(7), Some(D::SouthEast));
        assert_eq!(resize_direction(-1), None);
        assert_eq!(resize_direction(8), None);
    }
}

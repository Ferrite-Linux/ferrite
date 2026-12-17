//! ferrite-ui: Ferrite's own GUI toolkit.
//!
//! - Rendering: tiny-skia (software 2D), text via cosmic-text.
//! - Model: immediate mode. An [`App`] draws its whole window in
//!   [`App::frame`] every time something changes.
//! - Windows: Wayland (xdg-shell) through smithay-client-toolkit, or offscreen
//!   to a PNG with [`render_png`] (used for screenshots and tests).

pub mod canvas;
pub mod cursor;
pub mod editor;
pub mod glyphs;
pub mod icons;
mod motion;
pub mod picker;
pub mod search;
pub mod theme;
pub mod touch;
pub mod ui;
pub mod wallpaper;
#[cfg(feature = "wayland")]
mod wayland;
pub mod widgets;

pub use canvas::{FontWeight, Rect, TextEngine};
pub use cursor::CursorIcon;
pub use glyphs::Glyph;
pub use icons::Image;
pub use motion::{Motion, Wheel};
pub use theme::{Color, Hue, Shadow, Theme, elevation, radius, size, space};
pub use touch::{Drag, Touch};
pub use ui::{
    ButtonKind, Clip, Input, Key, Mods, Pasted, Row, StepState, Ui, UiMemory, check_mark,
};
pub use widgets::{MenuItem, TabEvent};

#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub title: String,
    pub app_id: String,
    pub size: (u32, u32),
    /// Ask the compositor for a fullscreen window.
    pub fullscreen: bool,
}

pub trait App {
    /// Draw the whole window. Called after input and whenever [`App::poll`]
    /// reports a change.
    fn frame(&mut self, ui: &mut Ui);

    /// Called about ten times a second; return true if the window should be
    /// redrawn (e.g. a background job made progress).
    fn poll(&mut self) -> bool {
        false
    }

    /// The user asked to close the window (its close button or a shortcut).
    /// Return false to stay open, e.g. to ask about unsaved changes first.
    fn close_requested(&mut self) -> bool {
        true
    }

    /// Whether the window should be fullscreen (checked every frame); None
    /// leaves it as it is.
    fn fullscreen(&self) -> Option<bool> {
        None
    }

    /// The size the window should have (checked every frame). The window opens
    /// at it, and takes it again only when it changes, so the user can still
    /// resize it. None leaves the size alone.
    fn window_size(&self) -> Option<(u32, u32)> {
        None
    }

    /// Return true to be drawn every display frame (e.g. while video plays).
    fn wants_frames(&self) -> bool {
        false
    }

    /// Return true to close the window.
    fn should_exit(&self) -> bool {
        false
    }

    /// The theme to draw with (checked every frame); None keeps the default.
    fn theme(&self) -> Option<Theme> {
        None
    }

    /// The window title (checked every frame); None keeps the one it opened with.
    fn title(&self) -> Option<String> {
        None
    }
}

/// Draw one frame into an RGBA (premultiplied) pixel buffer.
#[allow(clippy::too_many_arguments)] // one call per backend; a struct would only rename them
pub fn draw_frame(
    app: &mut dyn App,
    pixels: &mut [u8],
    width: u32,
    height: u32,
    text: &mut TextEngine,
    input: &Input,
    mem: &mut UiMemory,
    theme: &Theme,
) {
    let mut pix = tiny_skia::PixmapMut::from_bytes(pixels, width, height).expect("pixmap size");
    pix.fill(theme.bg.skia());
    let mut ui = Ui::new(&mut pix, text, input, mem, theme);
    app.frame(&mut ui);
}

/// Draw with `f` into an RGBA (premultiplied) pixel buffer cleared to `clear`
/// (which may be transparent). Used by ferrite-comp for its panel, menus and
/// titlebars.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    text: &mut TextEngine,
    input: &Input,
    mem: &mut UiMemory,
    theme: &Theme,
    clear: Color,
    f: impl FnOnce(&mut Ui),
) {
    let mut pix = tiny_skia::PixmapMut::from_bytes(pixels, width, height).expect("pixmap size");
    pix.fill(clear.skia());
    let mut ui = Ui::new(&mut pix, text, input, mem, theme);
    f(&mut ui);
}

/// Render `app` offscreen and write a PNG. Useful for screenshots and tests.
pub fn render_png(
    app: &mut dyn App,
    width: u32,
    height: u32,
    path: &std::path::Path,
) -> Result<(), String> {
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("bad size")?;
    let mut text = TextEngine::new();
    let mut mem = UiMemory::default();
    let input = Input::default();
    // A few passes so layout-dependent state (focus order, group and page
    // heights) settles.
    let cfg = ferrite_config::Config::load();
    for _ in 0..3 {
        let theme = app.theme().unwrap_or_else(|| Theme::for_config(&cfg));
        draw_frame(
            app,
            pixmap.data_mut(),
            width,
            height,
            &mut text,
            &input,
            &mut mem,
            &theme,
        );
    }
    pixmap.save_png(path).map_err(|e| e.to_string())
}

/// Open a Wayland window and run `app` until it exits or is closed.
#[cfg(feature = "wayland")]
pub fn run(app: Box<dyn App>, options: WindowOptions) -> Result<(), Box<dyn std::error::Error>> {
    wayland::run(app, options)
}

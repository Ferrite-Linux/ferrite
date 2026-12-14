# ferrite-ui

The GUI toolkit of [Ferrite](https://github.com/Ferrite-Linux/ferrite): every Ferrite app,
the login screen, the installer and the desktop shell are drawn with it. No GTK, no Qt.

- Immediate mode: an `App` draws its whole window in `frame()` whenever something changes.
- Software rendering with [tiny-skia](https://github.com/RazrFalcon/tiny-skia), text with
  [cosmic-text](https://github.com/pop-os/cosmic-text), one line-icon set, Ferrite's design
  tokens (spacing, colours, type).
- Wayland windows (xdg-shell) through smithay-client-toolkit, HiDPI and fractional scaling,
  or offscreen to a PNG with `render_png` for screenshots and tests.
- Widgets: buttons, switches, sliders, segmented controls, text fields, lists, menus, tabs,
  dialogs, file picker, banners and more.

**This repository is a read-only mirror** of `crates/ferrite-ui` in
[Ferrite-Linux/ferrite](https://github.com/Ferrite-Linux/ferrite), with its history. It builds
inside that workspace (the `wayland` feature uses `ferrite-config` from there), so send issues
and changes there.

License: MIT OR Apache-2.0.

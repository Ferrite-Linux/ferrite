//! Ferrite's visual language. Every size, radius, colour and type style the
//! desktop uses comes from here; see docs/design.md for how to use them.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
    pub const TRANSPARENT: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    /// Linear mix towards `other` by `t` (0..=1).
    pub fn mix(self, other: Color, t: f32) -> Color {
        let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color {
            r: l(self.r, other.r),
            g: l(self.g, other.g),
            b: l(self.b, other.b),
            a: l(self.a, other.a),
        }
    }
    /// The same colour with its hue turned by `deg` degrees (lightness and
    /// saturation kept): the partner colour of a gradient.
    pub fn shift_hue(self, deg: f32) -> Color {
        let (h, s, l) = self.hsl();
        Color::from_hsl((h + deg).rem_euclid(360.0), s, l).with_alpha(self.a)
    }
    /// Relative brightness, 0 (black) to 1 (white).
    pub fn luma(self) -> f32 {
        (0.2126 * self.r as f32 + 0.7152 * self.g as f32 + 0.0722 * self.b as f32) / 255.0
    }
    fn hsl(self) -> (f32, f32, f32) {
        let (r, g, b) = (
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) / 2.0;
        if max == min {
            return (0.0, 0.0, l);
        }
        let d = max - min;
        let s = if l > 0.5 {
            d / (2.0 - max - min)
        } else {
            d / (max + min)
        };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h * 60.0, s, l)
    }
    fn from_hsl(h: f32, s: f32, l: f32) -> Color {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let m = l - c / 2.0;
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let u = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Color::rgb(u(r), u(g), u(b))
    }
    pub(crate) fn skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }
}

/// Spacing scale (pixels). Use these for every gap and padding.
pub mod space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
    pub const XXXL: f32 = 48.0;
}

/// Corner radii.
pub mod radius {
    /// Small things inside controls: checkmarks, segment thumbs, tags.
    pub const S: f32 = 6.0;
    /// Controls: buttons, fields, rows, list selections.
    pub const M: f32 = 8.0;
    /// Containers: groups, cards, menus, notifications.
    pub const L: f32 = 12.0;
    /// Top-level surfaces: windows, the launcher, dialogs.
    pub const XL: f32 = 14.0;
}

/// Heights of controls and rows.
pub mod size {
    /// Buttons, text fields, segmented controls.
    pub const CONTROL: f32 = 36.0;
    /// Compact controls (titlebar buttons, small icon buttons).
    pub const CONTROL_S: f32 = 28.0;
    /// A row in a group with one line of text.
    pub const ROW: f32 = 48.0;
    /// A row in a group with a title and a detail line.
    pub const ROW_TALL: f32 = 60.0;
    /// Line icons drawn with strokes.
    pub const ICON: f32 = 16.0;
    pub const ICON_M: f32 = 20.0;
    /// Width of a settings-style sidebar.
    pub const SIDEBAR: f32 = 232.0;
    /// Widest a page of content should get.
    pub const CONTENT_MAX: f32 = 680.0;
    /// Stroke width of line icons.
    pub const STROKE: f32 = 1.6;
}

/// Type scale (pixel sizes). Inter for text, Inter Display from TITLE2 up.
pub mod text {
    pub const CAPTION: f32 = 12.0;
    pub const SMALL: f32 = 13.0;
    pub const BODY: f32 = 14.0;
    pub const LARGE: f32 = 15.0;
    pub const TITLE3: f32 = 17.0;
    pub const TITLE2: f32 = 22.0;
    pub const TITLE1: f32 = 28.0;
    pub const DISPLAY: f32 = 84.0;
}

/// A drop shadow: how far it spreads, how far down it sits, how dark it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub blur: f32,
    pub y: f32,
    pub alpha: f32,
}

/// Elevation levels.
pub mod elevation {
    use super::Shadow;
    /// Buttons and switch knobs.
    pub const LOW: Shadow = Shadow {
        blur: 3.0,
        y: 1.0,
        alpha: 0.35,
    };
    /// Notifications, popovers.
    pub const MID: Shadow = Shadow {
        blur: 20.0,
        y: 6.0,
        alpha: 0.6,
    };
    /// Windows, menus, the launcher.
    pub const HIGH: Shadow = Shadow {
        blur: 36.0,
        y: 12.0,
        alpha: 0.8,
    };
}

/// Ferrite's mineral palette: the colours iron and its neighbours take on
/// (rust, ochre, malachite, verdigris, azurite, amethyst, rhodochrosite,
/// slate). The accent is one of them; the rest give apps, settings pages,
/// folders and categories their own colour, so the desktop isn't only accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Rust,
    Amber,
    Moss,
    Teal,
    Ocean,
    Violet,
    Rose,
    Slate,
}

impl Hue {
    pub const ALL: [Hue; 8] = [
        Hue::Rust,
        Hue::Amber,
        Hue::Moss,
        Hue::Teal,
        Hue::Ocean,
        Hue::Violet,
        Hue::Rose,
        Hue::Slate,
    ];
    /// The colour, as a fill behind white glyphs.
    pub fn color(self) -> Color {
        Color::hex(match self {
            Hue::Rust => 0xe0662a,
            Hue::Amber => 0xdc9a26,
            Hue::Moss => 0x4fa457,
            Hue::Teal => 0x22a596,
            Hue::Ocean => 0x3a82dc,
            Hue::Violet => 0x8a62dc,
            Hue::Rose => 0xdc4f7c,
            Hue::Slate => 0x66748a,
        })
    }
    /// A stable colour for any name (apps without an icon, people, tags).
    pub fn for_name(name: &str) -> Hue {
        let h = name
            .to_lowercase()
            .bytes()
            .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
        Hue::ALL[(h >> 7) as usize % Hue::ALL.len()]
    }
    /// The two ends of this hue's gradient, lighter at the top.
    pub fn gradient(self) -> (Color, Color) {
        let c = self.color();
        (
            c.shift_hue(8.0).mix(Color::hex(0xffffff), 0.14),
            c.shift_hue(-10.0).mix(Color::hex(0x000000), 0.06),
        )
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    /// Light or dark: things drawn outside the tokens (shadows, wallpapers,
    /// images) follow this.
    pub dark: bool,
    /// Window content background.
    pub bg: Color,
    /// Window chrome: sidebars, titlebars, the panel.
    pub chrome: Color,
    /// Groups, cards, menus.
    pub surface: Color,
    pub surface_hover: Color,
    pub surface_active: Color,
    /// Inside text fields.
    pub field: Color,
    /// Outlines of groups and controls.
    pub border: Color,
    /// Hairlines between rows.
    pub separator: Color,
    /// Primary text.
    pub text: Color,
    /// Secondary text: details, labels, section headers.
    pub text_dim: Color,
    /// Placeholders, disabled text, hints.
    pub text_faint: Color,
    pub accent: Color,
    pub accent_hover: Color,
    /// The accent's gradient partner, a little warmer: primary buttons,
    /// switches and the current page fade from `accent` into this.
    pub accent_2: Color,
    /// Text and glyphs in the accent colour on `bg` (readable in both styles).
    pub accent_text: Color,
    /// Background of selected rows and the sidebar's current page.
    pub accent_subtle: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub danger_hover: Color,
    pub success: Color,
    pub warning: Color,
    /// A switch or slider track that is off.
    pub track: Color,
    pub track_hover: Color,
    // Kept for older call sites; same values as the token modules.
    pub radius: f32,
    pub body: f32,
    pub small: f32,
    pub heading: f32,
    pub title: f32,
    pub spacing: f32,
    /// Every text size is multiplied by this (1.0, or 1.2 for large text).
    pub text_scale: f32,
}

impl Theme {
    /// The theme for the desktop settings: accent, high contrast, large text.
    pub fn for_settings(accent: u32, light: bool, high_contrast: bool, large_text: bool) -> Self {
        let mut t = if high_contrast {
            Self::high_contrast(accent)
        } else if light {
            Self::light(accent)
        } else {
            Self::with_accent(accent)
        };
        if large_text {
            t.text_scale = 1.2;
        }
        t
    }

    /// The theme the desktop settings file asks for.
    pub fn for_config(cfg: &ferrite_config::Config) -> Self {
        let a = &cfg.accessibility;
        Self::for_settings(cfg.accent(), cfg.light(), a.high_contrast, a.large_text)
    }

    /// Black and white with strong outlines, for low vision.
    pub fn high_contrast(accent: u32) -> Self {
        let base = Self::default();
        let a = Color::hex(accent).mix(Color::hex(0xffffff), 0.25);
        Self {
            bg: Color::hex(0x000000),
            chrome: Color::hex(0x000000),
            surface: Color::hex(0x0d0d0d),
            surface_hover: Color::hex(0x303030),
            surface_active: Color::hex(0x404040),
            field: Color::hex(0x000000),
            border: Color::hex(0xffffff),
            separator: Color::hex(0xbdbdbd),
            text: Color::hex(0xffffff),
            text_dim: Color::hex(0xf0f0f0),
            text_faint: Color::hex(0xd0d0d0),
            accent: a,
            accent_hover: a.mix(Color::hex(0xffffff), 0.2),
            accent_2: a,
            accent_text: a,
            accent_subtle: Color::hex(0x000000).mix(a, 0.45),
            track: Color::hex(0x303030),
            track_hover: Color::hex(0x404040),
            on_accent: Color::hex(0x000000),
            danger: Color::hex(0xff6b6b),
            danger_hover: Color::hex(0xff8f8f),
            success: Color::hex(0x7ee787),
            warning: Color::hex(0xffd75e),
            ..base
        }
    }

    /// The default theme with another accent colour.
    pub fn with_accent(accent: u32) -> Self {
        let base = Self::default();
        let a = Color::hex(accent);
        Self {
            accent: a,
            accent_hover: a.mix(Color::hex(0xffffff), 0.14),
            accent_2: a.shift_hue(-16.0).mix(Color::hex(0x000000), 0.04),
            accent_text: a.mix(Color::hex(0xffffff), 0.12),
            accent_subtle: base.surface.mix(a, 0.22),
            ..base
        }
    }

    /// The light style: warm paper whites, the same accent a shade deeper.
    pub fn light(accent: u32) -> Self {
        let a = Color::hex(accent);
        let surface = Color::hex(0xffffff);
        Self {
            dark: false,
            bg: Color::hex(0xf7f3f0),
            chrome: Color::hex(0xeee8e3),
            surface,
            surface_hover: Color::hex(0xf0eae5),
            surface_active: Color::hex(0xe5ddd7),
            field: Color::hex(0xffffff),
            border: Color::hex(0xdcd3cc),
            separator: Color::hex(0xebe5e0),
            text: Color::hex(0x221c19),
            text_dim: Color::hex(0x6a615b),
            text_faint: Color::hex(0x9d948e),
            accent: a,
            accent_hover: a.mix(Color::hex(0xffffff), 0.12),
            accent_2: a.shift_hue(-16.0),
            accent_text: a.mix(Color::hex(0x000000), 0.18),
            accent_subtle: surface.mix(a, 0.14),
            on_accent: Color::hex(0xffffff),
            danger: Color::hex(0xd0433a),
            danger_hover: Color::hex(0xdc5a50),
            success: Color::hex(0x3c9650),
            warning: Color::hex(0xc4861a),
            track: Color::hex(0xd8d0ca),
            track_hover: Color::hex(0xcdc4bd),
            ..Self::default()
        }
    }

    /// Fill and glyph colour of a badge in `hue` (a coloured square with a
    /// white glyph).
    pub fn badge(&self, hue: Hue) -> (Color, Color, Color) {
        let (top, bottom) = hue.gradient();
        (top, bottom, Color::hex(0xffffff))
    }
}

impl Default for Theme {
    fn default() -> Self {
        let surface = Color::hex(0x221e1c);
        let accent = Color::hex(0xdf6a2b);
        Self {
            dark: true,
            bg: Color::hex(0x161312),
            chrome: Color::hex(0x1c1917),
            surface,
            surface_hover: Color::hex(0x2a2522),
            surface_active: Color::hex(0x332d29),
            field: Color::hex(0x1a1716),
            border: Color::hex(0x36302c),
            separator: Color::hex(0x2e2926),
            text: Color::hex(0xf4efec),
            text_dim: Color::hex(0xaca39c),
            text_faint: Color::hex(0x766d67),
            accent,
            accent_hover: accent.mix(Color::hex(0xffffff), 0.14),
            accent_2: accent.shift_hue(-16.0).mix(Color::hex(0x000000), 0.04),
            accent_text: accent.mix(Color::hex(0xffffff), 0.12),
            accent_subtle: surface.mix(accent, 0.22),
            on_accent: Color::hex(0xfff8f3),
            danger: Color::hex(0xdf5446),
            danger_hover: Color::hex(0xec6a5c),
            success: Color::hex(0x5cb46f),
            warning: Color::hex(0xe2a33e),
            track: Color::hex(0x433c37),
            track_hover: Color::hex(0x4d4540),
            radius: radius::M,
            body: text::BODY,
            small: text::SMALL,
            heading: text::TITLE3,
            title: text::TITLE1,
            spacing: space::M,
            text_scale: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hue_round_trip() {
        let c = Color::hex(0xdf6a2b);
        let back = c.shift_hue(0.0);
        assert!((c.r as i32 - back.r as i32).abs() <= 1, "{back:?}");
        assert!((c.g as i32 - back.g as i32).abs() <= 1, "{back:?}");
        let shifted = c.shift_hue(120.0);
        assert!(shifted.g > shifted.r, "{shifted:?}");
    }
}

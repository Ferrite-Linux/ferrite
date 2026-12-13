//! Ferrite's visual language: colors, radii, type sizes.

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
    pub(crate) fn skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    /// Window background.
    pub bg: Color,
    /// Cards, inputs, list rows.
    pub surface: Color,
    pub surface_hover: Color,
    pub border: Color,
    pub text: Color,
    pub text_dim: Color,
    /// Ferrite rust orange.
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub danger_hover: Color,
    pub success: Color,
    pub radius: f32,
    pub body: f32,
    pub small: f32,
    pub heading: f32,
    pub title: f32,
    pub spacing: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bg: Color::hex(0x15110e),
            surface: Color::hex(0x211a16),
            surface_hover: Color::hex(0x2c231d),
            border: Color::hex(0x3b2f27),
            text: Color::hex(0xf3ebe6),
            text_dim: Color::hex(0xa8978c),
            accent: Color::hex(0xd9631e),
            accent_hover: Color::hex(0xef7a32),
            on_accent: Color::hex(0xfff8f2),
            danger: Color::hex(0xc7402f),
            danger_hover: Color::hex(0xdd5543),
            success: Color::hex(0x5fae6a),
            radius: 10.0,
            body: 16.0,
            small: 13.5,
            heading: 22.0,
            title: 34.0,
            spacing: 12.0,
        }
    }
}

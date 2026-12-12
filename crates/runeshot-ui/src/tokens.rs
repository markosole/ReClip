//! Semantic visual tokens shared by both editor workspace layouts.

#![allow(clippy::cast_precision_loss, clippy::unreadable_literal)]

use rune::{Color, SystemContrast};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContrastMode {
    Normal,
    High,
}

#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub dark: bool,
    pub high_contrast: bool,
    pub app_bg: Color,
    pub bar_bg: Color,
    pub surface_1: Color,
    pub surface_2: Color,
    pub surface_3: Color,
    pub canvas_gutter: Color,
    pub transparency_base: Color,
    pub transparency_alternate: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_disabled: Color,
    pub button_face: Color,
    pub button_text: Color,
    pub selection: Color,
    pub selection_text: Color,
    pub focus: Color,
    pub link: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub active_mark: Color,
    pub warning: Color,
    pub danger: Color,
    pub shadow: Color,
}

fn srgb_channel(byte: u32) -> f32 {
    decode_srgb(byte as f32 / 255.0)
}

fn decode_srgb(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// Document colors use encoded sRGB and Rune paints linear RGB with straight alpha.
pub(crate) fn annotation_color(c: runeshot_editor::Rgba) -> Color {
    Color {
        r: decode_srgb(c.red()),
        g: decode_srgb(c.green()),
        b: decode_srgb(c.blue()),
        a: c.alpha(),
    }
}

/// Rune colors are linear sRGB. Design-token hex values are authored in sRGB, so decode them
/// before handing the channels to the renderer.
fn rgb(hex: u32) -> Color {
    Color {
        r: srgb_channel((hex >> 16) & 0xff),
        g: srgb_channel((hex >> 8) & 0xff),
        b: srgb_channel(hex & 0xff),
        a: 1.0,
    }
}

pub(crate) fn text_on_accent(dark: bool, high_contrast: bool, selection_text: Color) -> Color {
    if high_contrast {
        selection_text
    } else if dark {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

impl Tokens {
    pub fn resolve(dark: bool, contrast: ContrastMode) -> Self {
        match contrast {
            ContrastMode::High => {
                if dark {
                    Self::high_dark()
                } else {
                    Self::high_light()
                }
            }
            ContrastMode::Normal => {
                if dark {
                    Self::dark()
                } else {
                    Self::light()
                }
            }
        }
    }

    /// Resolve native forced-colour roles before the app's manual high-contrast fixture.
    /// Native contrast themes are authoritative because their colours can be user-authored.
    pub fn resolve_system(
        dark: bool,
        contrast: ContrastMode,
        system: Option<SystemContrast>,
    ) -> Self {
        system.map_or_else(|| Self::resolve(dark, contrast), Self::system_contrast)
    }

    fn system_contrast(system: SystemContrast) -> Self {
        let dark =
            system.window.r * 0.2126 + system.window.g * 0.7152 + system.window.b * 0.0722 < 0.5;
        Self {
            dark,
            high_contrast: true,
            app_bg: system.window,
            bar_bg: system.button,
            surface_1: system.button,
            surface_2: system.highlight,
            surface_3: system.highlight,
            canvas_gutter: system.window,
            transparency_base: system.window,
            transparency_alternate: system.button,
            border_subtle: system.text,
            border_strong: system.highlight_text,
            text_primary: system.text,
            text_secondary: system.text,
            text_disabled: system.disabled,
            button_face: system.button,
            button_text: system.button_text,
            selection: system.highlight,
            selection_text: system.highlight_text,
            focus: system.highlight,
            link: system.link,
            accent: system.highlight,
            accent_hover: system.link,
            active_mark: system.highlight,
            warning: system.link,
            danger: system.link,
            shadow: Color::TRANSPARENT,
        }
    }

    /// Approved near-black Obsidian palette.
    pub fn dark() -> Self {
        Self {
            dark: true,
            high_contrast: false,
            app_bg: rgb(0x07080b),
            bar_bg: rgb(0x0e1014),
            surface_1: rgb(0x15181d),
            surface_2: rgb(0x1c2027),
            surface_3: rgb(0x252b34),
            canvas_gutter: rgb(0x090a0d),
            transparency_base: rgb(0xb8bdc5),
            transparency_alternate: rgb(0x8f96a0),
            border_subtle: rgb(0x2b313a),
            border_strong: rgb(0x3a424e),
            text_primary: rgb(0xf3f5f7),
            text_secondary: rgb(0x9aa3b1),
            text_disabled: rgb(0x626b78),
            button_face: rgb(0x15181d),
            button_text: rgb(0xf3f5f7),
            selection: rgb(0x252b34),
            selection_text: rgb(0xf3f5f7),
            focus: rgb(0x4fa8ff),
            link: rgb(0x4fa8ff),
            accent: rgb(0x4fa8ff),
            accent_hover: rgb(0x70b8ff),
            active_mark: rgb(0xff7866),
            warning: rgb(0xf3b64c),
            danger: rgb(0xff5f66),
            shadow: Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.56,
            },
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            high_contrast: false,
            app_bg: rgb(0xf3f5f8),
            bar_bg: rgb(0xffffff),
            surface_1: rgb(0xe9edf3),
            surface_2: rgb(0xdde3eb),
            surface_3: rgb(0xcdd5e0),
            canvas_gutter: rgb(0xd8dde5),
            transparency_base: rgb(0xffffff),
            transparency_alternate: rgb(0xd9dee5),
            border_subtle: rgb(0xb6c0cd),
            border_strong: rgb(0x7b8796),
            text_primary: rgb(0x11151b),
            text_secondary: rgb(0x46515f),
            text_disabled: rgb(0x747e8a),
            button_face: rgb(0xe9edf3),
            button_text: rgb(0x11151b),
            selection: rgb(0xcdd5e0),
            selection_text: rgb(0x11151b),
            focus: rgb(0x0067c5),
            link: rgb(0x0067c5),
            accent: rgb(0x0067c5),
            accent_hover: rgb(0x0057aa),
            active_mark: rgb(0xc53f32),
            warning: rgb(0x815500),
            danger: rgb(0xb51f2a),
            shadow: Color {
                r: 0.08,
                g: 0.10,
                b: 0.14,
                a: 0.18,
            },
        }
    }

    fn high_dark() -> Self {
        Self {
            high_contrast: true,
            border_subtle: rgb(0xffffff),
            border_strong: rgb(0xffffff),
            surface_1: rgb(0x000000),
            surface_2: rgb(0x111111),
            surface_3: rgb(0x222222),
            canvas_gutter: rgb(0x000000),
            transparency_base: rgb(0x000000),
            transparency_alternate: rgb(0xffffff),
            app_bg: rgb(0x000000),
            bar_bg: rgb(0x000000),
            text_primary: rgb(0xffffff),
            text_secondary: rgb(0xffffff),
            text_disabled: rgb(0xbfbfbf),
            button_face: rgb(0x000000),
            button_text: rgb(0xffffff),
            selection: rgb(0x00ffff),
            selection_text: rgb(0x000000),
            focus: rgb(0x00ffff),
            link: rgb(0x00ffff),
            accent: rgb(0x00ffff),
            accent_hover: rgb(0xffff00),
            active_mark: rgb(0xffff00),
            warning: rgb(0xffff00),
            danger: rgb(0xff8080),
            shadow: Color::TRANSPARENT,
            dark: true,
        }
    }

    fn high_light() -> Self {
        Self {
            high_contrast: true,
            border_subtle: rgb(0x000000),
            border_strong: rgb(0x000000),
            surface_1: rgb(0xffffff),
            surface_2: rgb(0xeeeeee),
            surface_3: rgb(0xdddddd),
            canvas_gutter: rgb(0xffffff),
            transparency_base: rgb(0xffffff),
            transparency_alternate: rgb(0x000000),
            app_bg: rgb(0xffffff),
            bar_bg: rgb(0xffffff),
            text_primary: rgb(0x000000),
            text_secondary: rgb(0x000000),
            text_disabled: rgb(0x555555),
            button_face: rgb(0xffffff),
            button_text: rgb(0x000000),
            selection: rgb(0x0000aa),
            selection_text: rgb(0xffffff),
            focus: rgb(0x0000aa),
            link: rgb(0x0000aa),
            accent: rgb(0x0000aa),
            accent_hover: rgb(0x000066),
            active_mark: rgb(0x990000),
            warning: rgb(0x644000),
            danger: rgb(0x990000),
            shadow: Color::TRANSPARENT,
            dark: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Color) -> f32 {
        color.r * 0.2126 + color.g * 0.7152 + color.b * 0.0722
    }
    fn contrast(a: Color, b: Color) -> f32 {
        let (bright, dark) = if luminance(a) >= luminance(b) {
            (a, b)
        } else {
            (b, a)
        };
        (luminance(bright) + 0.05) / (luminance(dark) + 0.05)
    }

    #[test]
    fn dark_and_light_text_tokens_meet_wcag_aa() {
        for tokens in [
            Tokens::dark(),
            Tokens::light(),
            Tokens::high_dark(),
            Tokens::high_light(),
        ] {
            assert!(contrast(tokens.text_primary, tokens.app_bg) >= 4.5);
            assert!(contrast(tokens.text_primary, tokens.surface_1) >= 4.5);
            assert!(contrast(tokens.text_secondary, tokens.bar_bg) >= 4.5);
            assert!(contrast(tokens.accent, tokens.app_bg) >= 3.0);
        }
    }

    #[test]
    fn filled_capture_actions_have_readable_ink_in_each_appearance() {
        for (dark, high_contrast) in [(true, false), (false, false), (true, true), (false, true)] {
            let palette = crate::Palette::for_mode(dark, high_contrast);
            let ratio = contrast(palette.accent, palette.text_on_accent());
            assert!(
                ratio >= 4.5,
                "dark={dark}, high_contrast={high_contrast}, ratio={ratio}"
            );
        }
    }

    #[test]
    fn authored_srgb_hex_values_survive_linear_renderer_conversion() {
        let dark = Tokens::dark();
        assert_eq!(dark.app_bg.hex(), "#07080bff");
        assert_eq!(dark.bar_bg.hex(), "#0e1014ff");
        assert_eq!(dark.accent.hex(), "#4fa8ffff");
        assert_eq!(dark.transparency_base.hex(), "#b8bdc5ff");
        assert_eq!(dark.transparency_alternate.hex(), "#8f96a0ff");
        assert_eq!(Tokens::light().app_bg.hex(), "#f3f5f8ff");
        assert_eq!(Tokens::light().transparency_base.hex(), "#ffffffff");
        assert_eq!(Tokens::light().transparency_alternate.hex(), "#d9dee5ff");
        assert_eq!(Tokens::high_dark().app_bg.hex(), "#000000ff");
        assert_eq!(Tokens::high_light().app_bg.hex(), "#ffffffff");
    }

    #[test]
    fn native_system_contrast_roles_are_preserved_exactly() {
        let system = SystemContrast {
            window: rgb(0x102030),
            text: rgb(0xf0e0d0),
            highlight: rgb(0x2468ac),
            highlight_text: rgb(0xffffff),
            disabled: rgb(0x708090),
            button: rgb(0x203040),
            button_text: rgb(0xe8edf2),
            link: rgb(0x70d0ff),
        };
        let tokens = Tokens::resolve_system(false, ContrastMode::Normal, Some(system));
        assert!(tokens.high_contrast);
        assert_eq!(tokens.app_bg, system.window);
        assert_eq!(tokens.text_primary, system.text);
        assert_eq!(tokens.button_face, system.button);
        assert_eq!(tokens.button_text, system.button_text);
        assert_eq!(tokens.selection, system.highlight);
        assert_eq!(tokens.selection_text, system.highlight_text);
        assert_eq!(tokens.focus, system.highlight);
        assert_eq!(tokens.text_disabled, system.disabled);
        assert_eq!(tokens.link, system.link);
        assert_eq!(tokens.shadow, Color::TRANSPARENT);
        assert_eq!(tokens.transparency_base, system.window);
        assert_eq!(tokens.transparency_alternate, system.button);
    }
}

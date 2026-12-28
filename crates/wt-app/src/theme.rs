//! Colour palettes for the dashboard. Both themes are dark; Widetok carries the
//! blue-on-navy identity, Noir strips it to black, white and grey with low-contrast
//! blue, red and green accents.

use rune::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeId {
    Widetok,
    Noir,
}

impl ThemeId {
    #[cfg(test)]
    pub const ALL: [ThemeId; 2] = [ThemeId::Widetok, ThemeId::Noir];

    pub fn name(self) -> &'static str {
        match self {
            ThemeId::Widetok => "Widetok",
            ThemeId::Noir => "Noir",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeId::Widetok => "widetok",
            ThemeId::Noir => "noir",
        }
    }

    pub fn parse(s: &str) -> Option<ThemeId> {
        match s.trim().to_ascii_lowercase().as_str() {
            "widetok" => Some(ThemeId::Widetok),
            "noir" => Some(ThemeId::Noir),
            _ => None,
        }
    }

    pub fn pal(self) -> Pal {
        match self {
            ThemeId::Widetok => widetok(),
            ThemeId::Noir => noir(),
        }
    }
}

/// One theme's colour tokens. Surfaces run `bg` → `surface` → `card_lo` → `card`,
/// `glow` drives the ambient bloom, and accent hues stay reserved for small
/// highlights so the screen reads calm first.
#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub bg: Color,
    pub bg_soft: Color,
    pub surface: Color,
    pub card: Color,
    pub card_lo: Color,
    pub raised: Color,
    pub border: Color,
    pub border_soft: Color,
    pub border_hi: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub primary: Color,
    pub primary_hi: Color,
    pub primary_lo: Color,
    pub on_primary: Color,
    pub accent_soft: Color,
    pub bar: Color,
    pub bar_hi: Color,
    pub bar_lo: Color,
    pub track: Color,
    pub positive: Color,
    pub negative: Color,
    pub warning: Color,
    pub info: Color,
    pub violet: Color,
    pub cyan: Color,
    pub glow: Color,
    pub shadow: Color,
}

fn widetok() -> Pal {
    Pal {
        bg: Color::srgb(0x060a11),
        bg_soft: Color::srgb(0x0b1424),
        surface: Color::srgb(0x080d16),
        card: Color::srgb(0x101b2d),
        card_lo: Color::srgb(0x0a1220),
        raised: Color::srgb(0x1a2a44),
        border: Color::srgb(0x1e2f49),
        border_soft: Color::srgb(0x152238),
        border_hi: Color::srgb(0x37567f),
        text: Color::srgb(0xf2f6ff),
        text_secondary: Color::srgb(0xa3b6d1),
        text_muted: Color::srgb(0x677c99),
        primary: Color::srgb(0x4d9bff),
        primary_hi: Color::srgb(0xa4d2ff),
        primary_lo: Color::srgb(0x245cd4),
        on_primary: Color::srgb(0x04101f),
        accent_soft: Color::srgb(0x14263f),
        bar: Color::srgb(0x4d9bff),
        bar_hi: Color::srgb(0x9cd0ff),
        bar_lo: Color::srgb(0x1f54c0),
        track: Color::srgb(0x15233a),
        positive: Color::srgb(0x4fd1a1),
        negative: Color::srgb(0xff7086),
        warning: Color::srgb(0xf6b756),
        info: Color::srgb(0x5fb0ff),
        violet: Color::srgb(0xa78bfa),
        cyan: Color::srgb(0x3ad3e6),
        glow: Color::srgb(0x2f7cf6),
        shadow: Color::srgb(0).alpha(0.55),
    }
}

fn noir() -> Pal {
    Pal {
        bg: Color::srgb(0x030303),
        bg_soft: Color::srgb(0x0a0a0a),
        surface: Color::srgb(0x060606),
        card: Color::srgb(0x111111),
        card_lo: Color::srgb(0x0b0b0b),
        raised: Color::srgb(0x1c1c1c),
        border: Color::srgb(0x252525),
        border_soft: Color::srgb(0x171717),
        border_hi: Color::srgb(0x404040),
        text: Color::srgb(0xf5f5f5),
        text_secondary: Color::srgb(0xb2b2b2),
        text_muted: Color::srgb(0x6f6f6f),
        primary: Color::srgb(0xf0f0f0),
        primary_hi: Color::srgb(0xffffff),
        primary_lo: Color::srgb(0xb5b5b5),
        on_primary: Color::srgb(0x090909),
        accent_soft: Color::srgb(0x1f1f1f),
        bar: Color::srgb(0xededed),
        bar_hi: Color::srgb(0xffffff),
        bar_lo: Color::srgb(0x8a8a8a),
        track: Color::srgb(0x1b1b1b),
        positive: Color::srgb(0x86b193),
        negative: Color::srgb(0xc28189),
        warning: Color::srgb(0xc8b17f),
        info: Color::srgb(0x8ea6c2),
        violet: Color::srgb(0xa99cc4),
        cyan: Color::srgb(0x8fb6bd),
        glow: Color::srgb(0x8a8a8a),
        shadow: Color::srgb(0).alpha(0.6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color) -> f32 {
        0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
    }

    #[test]
    fn theme_ids_round_trip() {
        for id in ThemeId::ALL {
            assert_eq!(ThemeId::parse(id.as_str()), Some(id));
            assert_eq!(ThemeId::parse(id.name()), Some(id));
        }
        assert_eq!(ThemeId::parse("  NOIR "), Some(ThemeId::Noir));
        assert_eq!(ThemeId::parse("solarized"), None);
    }

    #[test]
    fn widetok_keeps_its_blue_and_dark_surfaces() {
        let p = ThemeId::Widetok.pal();
        assert!(luminance(p.bg) < 0.05, "background stays near-black");
        assert!(p.primary.b > p.primary.r + 0.3, "primary is blue");
        assert_eq!(p.primary, Color::srgb(0x4d9bff));
        assert!(luminance(p.text) > 0.85);
        assert!(luminance(p.card) > luminance(p.card_lo));
        assert!(luminance(p.raised) > luminance(p.card));
    }

    #[test]
    fn noir_is_black_white_and_grey_with_quiet_accents() {
        let p = ThemeId::Noir.pal();
        assert!(luminance(p.bg) < 0.01);
        assert!(luminance(p.card) < 0.03);
        // Colour channels are stored linear; measure saturation in display sRGB.
        let enc = |v: f32| {
            if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        };
        let sat = |c: Color| {
            let (r, g, b) = (enc(c.r), enc(c.g), enc(c.b));
            r.max(g).max(b) - r.min(g).min(b)
        };
        for accent in [p.primary, p.bar] {
            assert!(sat(accent) < 0.02, "neutral accents stay grey");
        }
        for accent in [p.positive, p.negative, p.info] {
            assert!(sat(accent) < 0.3, "accents should be muted, not neon");
            assert!(luminance(accent) > 0.2 && luminance(accent) < 0.7);
        }
    }
}

//! Hand-tuned palettes for the two desktop themes. Colour values are authored as
//! sRGB hex; Rune converts them to linear light internally.

use rune::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeId {
    /// Blue-on-navy Widetok look, taken from the M0 spike.
    Widetok,
    /// Black / white / gray, with low-contrast blue, red and green accents.
    Noir,
}

impl ThemeId {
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

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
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

#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color,
    pub surface: Color,
    pub card: Color,
    pub raised: Color,
    pub border: Color,
    pub border_soft: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    /// Fill of primary buttons and active segments; text on it uses `on_primary`.
    pub primary: Color,
    pub on_primary: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub bar: Color,
    pub track: Color,
    pub positive: Color,
    pub negative: Color,
    pub warning: Color,
    pub info: Color,
    pub violet: Color,
}

fn widetok() -> Pal {
    let accent = Color::srgb(0x4d9bff);
    Pal {
        bg: Color::srgb(0x0b0e14),
        surface: Color::srgb(0x0f131b),
        card: Color::srgb(0x141a24),
        raised: Color::srgb(0x1c2432),
        border: Color::srgb(0x212a3a),
        border_soft: Color::srgb(0x1a212e),
        text: Color::srgb(0xf2f5fb),
        text_secondary: Color::srgb(0x93a0b5),
        text_muted: Color::srgb(0x66758e),
        primary: accent,
        on_primary: Color::srgb(0x06111f),
        accent,
        accent_soft: accent.alpha(0.16),
        bar: accent,
        track: Color::srgb(0x1d2635),
        positive: Color::srgb(0x3ddc97),
        negative: Color::srgb(0xff6b7a),
        warning: Color::srgb(0xf6b756),
        info: Color::srgb(0x5cc8ff),
        violet: Color::srgb(0x9b8cff),
    }
}

fn noir() -> Pal {
    let white = Color::srgb(0xf5f5f5);
    Pal {
        bg: Color::srgb(0x050505),
        surface: Color::srgb(0x0a0a0a),
        card: Color::srgb(0x101010),
        raised: Color::srgb(0x1a1a1a),
        border: Color::srgb(0x242424),
        border_soft: Color::srgb(0x1a1a1a),
        text: white,
        text_secondary: Color::srgb(0xa3a3a3),
        text_muted: Color::srgb(0x686868),
        primary: Color::srgb(0xf0f0f0),
        on_primary: Color::srgb(0x0a0a0a),
        accent: Color::srgb(0xd6d6d6),
        accent_soft: white.alpha(0.08),
        bar: Color::srgb(0xe8e8e8),
        track: Color::srgb(0x1e1e1e),
        positive: Color::srgb(0x7da58a),
        negative: Color::srgb(0xb57d82),
        warning: Color::srgb(0xa99a7f),
        info: Color::srgb(0x7f95b0),
        violet: Color::srgb(0x9a9a9a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_ids_round_trip() {
        assert_eq!(ThemeId::parse("noir"), Some(ThemeId::Noir));
        assert_eq!(ThemeId::parse(" WIDETOK "), Some(ThemeId::Widetok));
        assert_eq!(ThemeId::parse("other"), None);
    }

    #[test]
    fn widetok_uses_the_spike_blue() {
        let p = ThemeId::Widetok.pal();
        assert!(p.bar.b > p.bar.r, "widetok bars should be blue");
        assert!(p.text.luminance() > p.bg.luminance());
    }

    #[test]
    fn noir_stays_monochrome_with_muted_accents() {
        let p = ThemeId::Noir.pal();
        let (r, g, b) = (p.bar.r, p.bar.g, p.bar.b);
        assert!(
            (r - g).abs() < 1e-3 && (g - b).abs() < 1e-3,
            "bars are pure gray"
        );
        assert!(r > 0.7, "bars are near-white");
        assert!(p.primary.r > 0.8 && (p.primary.r - p.primary.b).abs() < 1e-3);
        // Accents exist but stay quiet: clearly darker than white and low chroma.
        for c in [p.positive, p.negative, p.info] {
            assert!(c.luminance() < 0.45, "accent should be low contrast");
            let max = c.r.max(c.g).max(c.b);
            let min = c.r.min(c.g).min(c.b);
            assert!(max - min < 0.3, "accent should be muted, not neon");
        }
        assert!(p.blue_is_blue(p.info));
    }

    impl Pal {
        fn blue_is_blue(&self, c: Color) -> bool {
            c.b > c.r && c.b > c.g
        }
    }
}

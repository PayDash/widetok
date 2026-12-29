//! Bundled agent marks (herdr-radar, MIT, plus a Widetok-drawn ZCode mark) and the
//! hourglass logo. Marks are rasterized once at startup so every frame just blits.

use rune::{Image, ImageCache, Waker};
use std::sync::Arc;

pub const LOGO_SVG: &[u8] = include_bytes!("../assets/logo.svg");

const FILES: &[(&str, &[u8])] = &[
    ("amp", include_bytes!("../assets/marks/amp.svg")),
    ("claude", include_bytes!("../assets/marks/claude.svg")),
    ("cline", include_bytes!("../assets/marks/cline.svg")),
    ("codex", include_bytes!("../assets/marks/codex.svg")),
    ("copilot", include_bytes!("../assets/marks/copilot.svg")),
    ("crush", include_bytes!("../assets/marks/crush.svg")),
    ("deepseek", include_bytes!("../assets/marks/deepseek.svg")),
    ("gemini", include_bytes!("../assets/marks/gemini.svg")),
    ("glm", include_bytes!("../assets/marks/glm.svg")),
    ("grok", include_bytes!("../assets/marks/grok.svg")),
    ("kilo", include_bytes!("../assets/marks/kilo.svg")),
    ("kimi", include_bytes!("../assets/marks/kimi.svg")),
    ("kiro", include_bytes!("../assets/marks/kiro.svg")),
    ("omp", include_bytes!("../assets/marks/omp.svg")),
    ("opencode", include_bytes!("../assets/marks/opencode.svg")),
    ("pi", include_bytes!("../assets/marks/pi.svg")),
    ("qwen", include_bytes!("../assets/marks/qwen.svg")),
    ("zcode", include_bytes!("../assets/marks/zcode.svg")),
];

pub struct Marks {
    // Keeps the decode runtime alive for the images it produced.
    _cache: ImageCache,
    marks: Vec<(&'static str, Image)>,
    logo: Option<Image>,
    noir_logo: Option<rune::Pixels>,
}

impl Marks {
    pub fn load(waker: Waker) -> Self {
        let cache = ImageCache::new(waker);
        let load = |bytes: &'static [u8], pt: f32| {
            let img = cache.load_scaled(Arc::<[u8]>::from(bytes), pt, 2.0);
            img.wait().is_ok().then_some(img)
        };
        let marks = FILES
            .iter()
            .filter_map(|(id, bytes)| load(bytes, 28.0).map(|img| (*id, img)))
            .collect();
        let logo = load(LOGO_SVG, 72.0);
        let noir_logo = logo.as_ref().and_then(|image| {
            let (width, height, mut rgba) = image.pixels().to_rgba()?;
            for pixel in rgba.as_chunks_mut::<4>().0 {
                let gray = (0.2126 * f32::from(pixel[0])
                    + 0.7152 * f32::from(pixel[1])
                    + 0.0722 * f32::from(pixel[2]))
                .round() as u8;
                pixel[..3].fill(gray);
            }
            Some(rune::Pixels::from_rgba(width, height, rgba))
        });
        Self {
            _cache: cache,
            marks,
            logo,
            noir_logo,
        }
    }

    pub fn avatar(&self, bytes: Arc<[u8]>) -> Result<Image, String> {
        let image = self._cache.load(bytes);
        image.wait().map_err(|e| e.to_string())?;
        Ok(image)
    }

    pub fn logo(&self, theme: super::ThemeId) -> Option<&rune::Pixels> {
        if theme == super::ThemeId::Noir {
            return self.noir_logo.as_ref();
        }
        self.logo.as_ref().map(Image::pixels)
    }

    pub fn get(&self, id: &str) -> Option<&Image> {
        self.marks
            .iter()
            .find(|(name, _)| *name == id)
            .map(|(_, img)| img)
    }

    pub fn agent(&self, agent: &str) -> Option<&Image> {
        self.get(agent_mark(agent))
    }
}

/// Mark id for an agent id from the store, or `""` when there is no vendor mark.
pub fn agent_mark(agent: &str) -> &'static str {
    let a = agent.trim().to_ascii_lowercase();
    if a.contains("opencode") {
        "opencode"
    } else if a.contains("claude") {
        "claude"
    } else if a.contains("codex") {
        "codex"
    } else if a == "omp" {
        "omp"
    } else if a == "pi" {
        "pi"
    } else if a.contains("zcode") {
        "zcode"
    } else if a.contains("gemini") {
        "gemini"
    } else if a.contains("qwen") {
        "qwen"
    } else if a.contains("kimi") {
        "kimi"
    } else if a.contains("kilo") || a.contains("cline") || a.contains("roo") {
        "kilo"
    } else if a.contains("crush") {
        "crush"
    } else if a.contains("copilot") {
        "copilot"
    } else if a == "amp" {
        "amp"
    } else if a.contains("kiro") {
        "kiro"
    } else {
        ""
    }
}

/// Provider mark for a model name, or `""` when no bundled mark fits.
pub fn model_mark(model: &str) -> &'static str {
    let m = model.trim().to_ascii_lowercase();
    if m.is_empty() {
        ""
    } else if m.contains("claude") {
        "claude"
    } else if m.starts_with("gpt")
        || m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.contains("codex")
    {
        "codex"
    } else if m.contains("gemini") {
        "gemini"
    } else if m.contains("qwen") {
        "qwen"
    } else if m.contains("deepseek") {
        "deepseek"
    } else if m.contains("glm") || m.contains("zhipu") {
        "glm"
    } else if m.contains("kimi") || m.contains("moonshot") {
        "kimi"
    } else if m.contains("grok") {
        "grok"
    } else if m.contains("opencode") {
        "opencode"
    } else if m.contains("kilo") {
        "kilo"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noir_logo_is_monochrome() {
        let marks = Marks::load(super::super::noop_waker());
        let logo = marks.logo(super::super::ThemeId::Noir).unwrap();
        let bytes = logo.rgba();
        assert!(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0] == p[1] && p[1] == p[2])
        );
        assert!(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 175 && p[3] > 0)
        );
    }

    #[test]
    fn agents_and_models_resolve_to_bundled_marks() {
        assert_eq!(agent_mark("opencode"), "opencode");
        assert_eq!(agent_mark("claude-code"), "claude");
        assert_eq!(agent_mark("zcode"), "zcode");
        assert_eq!(agent_mark("omp"), "omp");
        assert_eq!(agent_mark("pi"), "pi");
        assert_eq!(agent_mark("roo-code"), "kilo");
        assert_eq!(agent_mark("goose"), "");
        assert_eq!(model_mark("gpt-6.1-sol"), "codex");
        assert_eq!(model_mark("deepseek-v4.1-flash-free"), "deepseek");
        assert_eq!(model_mark("claude-sonnet-4.5"), "claude");
        assert_eq!(model_mark("unknown-local"), "");
    }
}

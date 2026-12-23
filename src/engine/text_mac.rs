//! Text clips on macOS: which face a font name means here, and what draws a character its font lacks.
//!
//! - A project made on Windows names Windows' fonts. Those a Mac lacks map to the closest installed family
//!   and weight (`stand_in`); the project keeps the name it was saved with.
//! - Bold and weights of a variable font (the system font) come from its `wght` axis.
//! - Helvetica Neue has no Arabic, Hebrew, Thai or Han (Segoe UI has most of them): a character the font
//!   lacks is drawn with one that has it, emoji in one colour from the Mac build's icon font.

use super::TextRasterizer;
use ab_glyph::{point, Font, FontArc, FontRef, FontVec, Glyph, OutlinedGlyph, PxScale, VariableFont};
use fontdb::{Family, Query, Source, Style, Weight, ID};
use std::collections::HashMap;

/// New text is made in it, and it stands in for "any sans font".
pub const DEFAULT_FAMILY: &str = "Helvetica Neue";

/// Windows' (and Office's) fonts a Mac does not have: (its name, families here in order, weight).
/// A bold style always asks for bold. Fonts of the same name on both systems (Arial, Impact, Georgia,
/// Verdana, Tahoma, Trebuchet MS, Times New Roman, Courier New, Comic Sans MS, Rockwell …) are not here.
const STAND_INS: &[(&str, &[&str], u16)] = &[
    ("Segoe UI", &[DEFAULT_FAMILY], 400),
    ("Segoe UI Variable", &[DEFAULT_FAMILY], 400),
    ("Segoe UI Variable Display", &[DEFAULT_FAMILY], 400),
    ("Segoe UI Variable Text", &[DEFAULT_FAMILY], 400),
    ("Segoe UI Light", &[DEFAULT_FAMILY], 300),
    ("Segoe UI Semilight", &[DEFAULT_FAMILY], 300),
    ("Segoe UI Semibold", &[DEFAULT_FAMILY], 500),
    ("Segoe UI Black", &["Arial Black", DEFAULT_FAMILY], 900),
    ("Segoe UI Emoji", &["Apple Symbols"], 400),
    ("Segoe UI Symbol", &["Apple Symbols"], 400),
    ("Segoe Print", &["Bradley Hand"], 400),
    ("Segoe Script", &["Snell Roundhand"], 400),
    ("Ink Free", &["Bradley Hand"], 400),
    ("Bahnschrift", &["DIN Alternate"], 400),
    ("Consolas", &["Menlo"], 400),
    ("Cascadia Mono", &["Menlo"], 400),
    ("Cascadia Code", &["Menlo"], 400),
    ("Lucida Console", &["Menlo"], 400),
    ("Lucida Sans", &["Lucida Grande"], 400),
    ("Lucida Sans Unicode", &["Lucida Grande"], 400),
    ("Calibri", &[DEFAULT_FAMILY], 400),
    ("Calibri Light", &[DEFAULT_FAMILY], 300),
    ("Aptos", &[DEFAULT_FAMILY], 400),
    ("Candara", &["Optima"], 400),
    ("Corbel", &["Avenir Next"], 400),
    ("Century Gothic", &["Avenir Next", "Futura"], 400),
    ("Franklin Gothic Medium", &[DEFAULT_FAMILY], 500),
    ("Cambria", &["Georgia"], 400),
    ("Constantia", &["Palatino"], 400),
    ("Sitka", &["Georgia"], 400),
    ("Palatino Linotype", &["Palatino"], 400),
    ("Book Antiqua", &["Palatino"], 400),
    ("Garamond", &["Hoefler Text", "Baskerville"], 400),
    ("Gabriola", &["Apple Chancery"], 400),
    ("MS Sans Serif", &["Geneva"], 400),
    ("Yu Gothic", &["Hiragino Sans"], 400),
    ("Yu Gothic UI", &["Hiragino Sans"], 400),
    ("Meiryo", &["Hiragino Sans"], 400),
    ("MS Gothic", &["Hiragino Sans"], 400),
    ("MS Mincho", &["Hiragino Mincho ProN"], 400),
    ("Yu Mincho", &["Hiragino Mincho ProN"], 400),
    ("Microsoft YaHei", &["PingFang SC", "Hiragino Sans GB"], 400),
    ("Microsoft YaHei UI", &["PingFang SC", "Hiragino Sans GB"], 400),
    ("SimHei", &["PingFang SC", "Hiragino Sans GB"], 400),
    ("DengXian", &["PingFang SC", "Hiragino Sans GB"], 400),
    ("SimSun", &["Songti SC"], 400),
    ("Microsoft JhengHei", &["PingFang TC", "Heiti TC"], 400),
    ("Malgun Gothic", &["Apple SD Gothic Neo"], 400),
    ("Leelawadee UI", &["Sukhumvit Set"], 400),
    ("Nirmala UI", &["Kohinoor Devanagari"], 400),
];

/// What draws a character the clip's font lacks, first match first. Han: Hiragino Sans GB has the
/// Chinese, Japanese and traditional forms in one look.
const FALLBACKS: &[&str] = &[
    DEFAULT_FAMILY, "Hiragino Sans GB", "Hiragino Sans", "Apple SD Gothic Neo", "Heiti TC", "Geeza Pro", "Arial Hebrew",
    // Thonburi and others draw a dotted circle under each vowel sign, which only shaping (we have none) replaces
    "Sukhumvit Set", "Tahoma",
    "Kohinoor Devanagari", "Kohinoor Bangla", "Kohinoor Gujarati", "Kohinoor Telugu", "Mukta Mahee", "Noto Sans Kannada",
    "Noto Sans Oriya", "Noto Sans Myanmar", "Noto Sans Armenian", "Tamil Sangam MN", "Malayalam Sangam MN", "Sinhala Sangam MN",
    "Khmer Sangam MN", "Lao Sangam MN", "Kailasa", "Apple Symbols", "Menlo", "Arial Unicode MS",
];

/// The families here that stand in for a font only Windows has, and the weight to ask them for.
pub fn stand_in(family: &str) -> Option<(&'static [&'static str], u16)> {
    STAND_INS.iter().find(|(n, ..)| n.eq_ignore_ascii_case(family.trim())).map(|&(_, f, w)| (f, w))
}

/// Families nobody can title with: the system's private ones (".SF NS"), and those with no outlines
/// (colour emoji) or only placeholders.
pub fn listed(family: &str) -> bool {
    !family.starts_with('.') && !matches!(family, "Apple Color Emoji" | "LastResort" | "NISC18030" | "GB18030 Bitmap")
}

#[derive(Default)]
pub(super) struct Mac {
    /// A face at a weight (a variable font is one face for all of them).
    faces: HashMap<(ID, u16), Option<FontArc>>,
    /// Who draws a character: (character, bold).
    by_char: HashMap<(char, bool), Option<FontArc>>,
}

impl TextRasterizer {
    /// The face a family list resolves to and the weight wanted of it: the first installed name, or the
    /// stand-in of the first Windows font named, then `DEFAULT_FAMILY`, any sans font, the first face loaded.
    pub(super) fn mac_face(&self, family: &str, bold: bool, italic: bool) -> Option<(ID, u16)> {
        let query = |name: Family, weight: u16| {
            let weight = if bold { 700.max(weight) } else { weight };
            let style = if italic { Style::Italic } else { Style::Normal };
            self.db.query(&Query { families: &[name], weight: Weight(weight), style, stretch: Default::default() }).map(|id| (id, weight))
        };
        for name in family.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            if let Some(hit) = query(Family::Name(name), 400) {
                return Some(hit);
            }
            let (names, weight) = stand_in(name).unwrap_or((&[], 400));
            if let Some(hit) = names.iter().find_map(|n| query(Family::Name(n), weight)) {
                return Some(hit);
            }
        }
        query(Family::Name(DEFAULT_FAMILY), 400)
            .or_else(|| query(Family::SansSerif, 400))
            .or_else(|| self.db.faces().next().map(|f| (f.id, 400)))
    }

    pub(super) fn mac_font(&mut self, family: &str, bold: bool, italic: bool) -> Option<FontArc> {
        let (id, weight) = self.mac_face(family, bold, italic)?;
        self.load_face(id, weight)
    }

    fn load_face(&mut self, id: ID, weight: u16) -> Option<FontArc> {
        if let Some(f) = self.mac.faces.get(&(id, weight)) {
            return f.clone();
        }
        let font = self.open_face(id, weight);
        self.mac.faces.insert((id, weight), font.clone());
        font
    }

    fn open_face(&self, id: ID, weight: u16) -> Option<FontArc> {
        fn at_weight<F: VariableFont + Font + Send + Sync + 'static>(mut f: F, weight: u16) -> FontArc {
            f.set_variation(b"wght", weight as f32); // false on a font with one weight: nothing to do
            FontArc::new(f)
        }
        // the system's own fonts are mapped (some are 50 MB); a user's could change under a mapping: read
        let (source, index) = self.db.face_source(id)?;
        if let Source::File(p) = &source {
            if p.starts_with("/System/Library") {
                if let Some(d) = p.to_str().and_then(crate::mac::fonts::map_original) {
                    return FontRef::try_from_slice_and_index(d, index).ok().map(|f| at_weight(f, weight));
                }
            }
        }
        self.db
            .with_face_data(id, |d, i| FontVec::try_from_vec_and_index(d.to_vec(), i).ok())
            .flatten()
            .map(|f| at_weight(f, weight))
    }

    /// The fonts for the characters of `text` that `font` lacks.
    pub(super) fn missing(&mut self, text: &str, font: &FontArc, bold: bool) -> Missing {
        let mut out = Missing::default();
        for c in text.chars().filter(|c| !c.is_control()) {
            if font.glyph_id(c).0 == 0 && !out.0.contains_key(&c) {
                if let Some(f) = self.font_with(c, bold) {
                    out.0.insert(c, f);
                }
            }
        }
        out
    }

    fn font_with(&mut self, c: char, bold: bool) -> Option<FontArc> {
        if let Some(f) = self.mac.by_char.get(&(c, bold)) {
            return f.clone();
        }
        let icons = FontArc::try_from_slice(crate::mac::fonts::ICONS).ok();
        let has = |f: &FontArc| f.glyph_id(c).0 != 0;
        // emoji first: Apple Symbols and others have a few of them, in another style
        let mut hit = icons.filter(has);
        for name in FALLBACKS {
            if hit.is_some() {
                break;
            }
            let q = Query { families: &[Family::Name(name)], weight: if bold { Weight::BOLD } else { Weight::NORMAL }, ..Default::default() };
            if let Some(id) = self.db.query(&q) {
                hit = self.load_face(id, q.weight.0).filter(has);
            }
        }
        self.mac.by_char.insert((c, bold), hit.clone());
        hit
    }
}

/// Characters a font lacks, each with the font that draws it.
#[derive(Default)]
pub(super) struct Missing(HashMap<char, FontArc>);

/// ab_glyph's scale (its height is ascent - descent) for an em size of `px`, as `rasterize` works it out.
fn scale_for(font: &FontArc, px: f32) -> PxScale {
    PxScale::from(px * font.height_unscaled() / font.units_per_em().unwrap_or(font.height_unscaled()))
}

impl Missing {
    /// How much further `c` moves the pen than the `drawn` advance of the base font's missing-glyph box.
    pub(super) fn extra(&self, c: char, px: f32, drawn: f32) -> f32 {
        self.0.get(&c).map_or(0.0, |f| f.h_advance_unscaled(f.glyph_id(c)) * px / f.units_per_em().unwrap_or(1.0) - drawn)
    }

    /// `c` drawn at `g`'s place by the font that has it, or `base` when the clip's own font has it.
    pub(super) fn outline(&self, c: char, g: &Glyph, px: f32, base: Option<OutlinedGlyph>) -> Option<OutlinedGlyph> {
        match self.0.get(&c) {
            Some(f) => f.outline_glyph(f.glyph_id(c).with_scale_and_position(scale_for(f, px), point(g.position.x, g.position.y))),
            None => base,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Animated, TextSpan, TextStyle};

    fn tr() -> TextRasterizer {
        let mut t = TextRasterizer::new();
        t.load_system_fonts();
        t
    }

    fn name_weight(t: &TextRasterizer, family: &str, bold: bool) -> (String, u16) {
        let (id, _) = t.mac_face(family, bold, false).unwrap();
        let f = t.db.face(id).unwrap();
        (f.families[0].0.clone(), f.weight.0)
    }

    #[test]
    fn windows_font_names_find_a_mac_family_of_the_same_weight() {
        let t = tr();
        for (name, bold, want, weight) in [
            ("Segoe UI", false, "Helvetica Neue", 400),
            ("Segoe UI", true, "Helvetica Neue", 700),
            ("segoe ui light", false, "Helvetica Neue", 300),
            ("Segoe UI Semibold", false, "Helvetica Neue", 500),
            ("Consolas, Cascadia Mono, Segoe UI", true, "Menlo", 700),
            ("Palatino Linotype", false, "Palatino", 400),
            ("Bahnschrift", false, "DIN Alternate", 700),
            // here as well: themselves
            ("Arial", false, "Arial", 400),
            ("Arial", true, "Arial", 700),
            ("Impact", false, "Impact", 400),
            ("Comic Sans MS", true, "Comic Sans MS", 700),
            ("No Such Font, Georgia", false, "Georgia", 400),
            ("No Such Font", true, "Helvetica Neue", 700),
            ("", false, "Helvetica Neue", 400),
        ] {
            assert_eq!(name_weight(&t, name, bold), (want.to_string(), weight), "{name} bold {bold}");
        }
        assert_eq!(t.resolved_family("Segoe UI", false).as_deref(), Some("Helvetica Neue"));
        // every stand-in is a family macOS ships
        for (name, families, _) in STAND_INS {
            assert!(families.iter().any(|f| t.families().iter().any(|g| g == f)), "{name}: none of {families:?} here");
        }
        for f in FALLBACKS {
            assert!(t.families().iter().any(|g| g == f) || *f == "Mukta Mahee", "{f}");
        }
    }

    #[test]
    fn the_picker_lists_families_that_draw() {
        let mut t = tr();
        let names = t.families().to_vec();
        assert!(names.len() > 100, "{}", names.len());
        for want in ["Helvetica Neue", "Arial", "Avenir Next", "Futura", "Menlo", "TikTok Sans", "Inter"] {
            assert!(names.iter().any(|n| n == want), "{want}");
        }
        assert!(!names.iter().any(|n| n.starts_with('.') || n == "Apple Color Emoji"));
        // each opens, and has the outline of something
        for n in &names {
            let f = t.mac_font(n, false, false).unwrap_or_else(|| panic!("{n} does not open"));
            assert!((1..f.glyph_count().min(4000) as u16).any(|g| f.outline(ab_glyph::GlyphId(g)).is_some()), "{n} draws nothing");
        }
    }

    fn style(text: &str, font: &str) -> TextStyle {
        TextStyle { text: text.into(), font: font.into(), size: Animated::new(60.0), ..Default::default() }
    }
    fn ink(f: &crate::media::Frame) -> u64 {
        f.rgba.chunks_exact(4).map(|p| p[3] as u64).sum()
    }

    #[test]
    fn the_system_font_gets_a_real_bold() {
        let mut t = tr();
        let mut s = style("Handgloves", "System Font");
        assert!(t.families().iter().any(|f| f == "System Font"));
        let thin = ink(&t.render(&s, 1.0, 0.0));
        s.bold = true;
        let bold = ink(&t.render(&s, 1.0, 0.0));
        assert!(bold as f64 > thin as f64 * 1.25, "{thin} -> {bold}");
    }

    /// A character the font lacks is drawn by another, takes that one's width, and no more boxes show.
    #[test]
    fn other_scripts_and_emoji_draw_in_any_font() {
        let mut t = tr();
        let boxes = t.render(&style("\u{10FFFE}\u{10FFFE}", "Helvetica Neue"), 1.0, 0.0); // nothing has it
        for s in ["日本", "한글", "مر", "שלו", "ส", "नम", "😂🔥", "⌘✕"] {
            let (n, f) = (s.chars().count(), t.render(&style(s, "Helvetica Neue"), 1.0, 0.0));
            assert!(ink(&f) > 0 && f.rgba != boxes.rgba, "{s}");
            for c in s.chars() {
                assert!(t.font_with(c, false).is_some_and(|f| f.outline(f.glyph_id(c)).is_some()), "{c}");
            }
            assert!(f.width as f32 > 10.0 * n as f32, "{s}: {}", f.width);
        }
        // Han is an em wide each, whatever the base font's box is
        let (a, b) = (t.render(&style("本", "Impact"), 1.0, 0.0), t.render(&style("本本本", "Impact"), 1.0, 0.0));
        assert!((b.width as f32 - a.width as f32 - 120.0).abs() < 4.0, "{} {}", a.width, b.width);
        // a joiner or variation selector leaves nothing behind
        assert_eq!(t.render(&style("❤\u{FE0F}", "Arial"), 1.0, 0.0).width, t.render(&style("❤", "Arial"), 1.0, 0.0).width);
        // karaoke edges count the same widths
        let (edges, w) = t.char_edges(&style("A本B", "Impact")).unwrap();
        assert!((edges[2] - edges[1] - 60.0).abs() < 1.0 && edges[3] < w, "{edges:?} {w}");
        // inside a resized word too
        let mut big = style("日本", "Arial");
        let plain = t.render(&big, 1.0, 0.0);
        big.spans.push(TextSpan { start: 0, end: 2, size: Some(120.0), ..Default::default() });
        assert!(t.render(&big, 1.0, 0.0).height > plain.height + 20);
    }

    /// Not a check: `SE_TEXT_SHEET=<out.ppm> cargo test text_sheet -- --ignored` draws titles in the
    /// fonts of Windows projects and in every script.
    #[test]
    #[ignore]
    fn text_sheet() {
        let mut t = tr();
        let rows = [
            ("Segoe UI: Hamburgefonstiv 0123", "Segoe UI", false), ("Segoe UI bold: Hamburgefonstiv", "Segoe UI", true),
            ("Segoe UI Light: Hamburgefonstiv", "Segoe UI Light", false), ("Segoe UI Semibold: Hamburg", "Segoe UI Semibold", false),
            ("Segoe UI Black: Hamburg", "Segoe UI Black", false), ("Consolas: Hamburgefonstiv 0123", "Consolas", false),
            ("Bahnschrift: Hamburgefonstiv", "Bahnschrift", false), ("System Font bold: Hamburg", "System Font", true),
            ("Impact, Comic: Hamburgefonstiv", "Impact", false), ("日本語 汉字 한국어 مرحبا שלום สวัสดี नमस्ते", DEFAULT_FAMILY, false),
            ("😂🔥👍❤️🎉🚀 ⌘⇧✕✓→★", DEFAULT_FAMILY, false), ("日本語 한국어 bold", DEFAULT_FAMILY, true),
        ];
        let (w, h) = (1000usize, 80 * rows.len());
        let mut px = vec![24u8; w * h * 3];
        for (i, (text, font, bold)) in rows.iter().enumerate() {
            let mut s = style(text, font);
            (s.bold, s.size) = (*bold, Animated::new(48.0));
            let f = t.render(&s, 1.0, 0.0);
            for y in 0..(f.height as usize).min(80) {
                for x in 0..(f.width as usize).min(w - 10) {
                    let a = f.rgba[(y * f.width as usize + x) * 4 + 3] as u32;
                    let o = ((i * 80 + y) * w + x + 10) * 3;
                    px[o..o + 3].fill((24 + (231 * a) / 255) as u8);
                }
            }
        }
        let out = std::env::var("SE_TEXT_SHEET").expect("SE_TEXT_SHEET=<out.ppm>");
        std::fs::write(out, [format!("P6\n{w} {h}\n255\n").into_bytes(), px].concat()).unwrap();
    }
}

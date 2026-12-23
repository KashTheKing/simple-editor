//! The UI's fonts on macOS: the system font (SF) for text, Menlo for code, our own icon font, and a chain of
//! system fonts behind them so names in any script draw. `theme.rs` calls this from its macOS twins.
//!
//! Every file is mapped, not read: a mapping costs microseconds and only the pages of the glyphs in use are
//! ever loaded, so a 55 MB Korean font in the chain is free until someone types Korean.

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontTweak};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// Icons of Fluent UI System Icons (MIT) at the Segoe codepoints the app draws, and one-colour emoji
/// (macOS has only colour bitmaps, which egui cannot draw). Built by `scripts/mac-icons.py`.
pub const ICONS: &[u8] = include_bytes!("../../assets/fonts/SimpleEditorIcons.ttf");

/// SF is a little wider and taller than Segoe UI at the same size, Menlo a lot wider than Consolas. The
/// layouts were measured with those: these scales give the same average width and x-height (and exactly
/// Consolas' 0.55 em per character).
const TEXT_SCALE: f32 = 0.95;
const MONO_SCALE: f32 = 0.913;

const DIR: &str = "/System/Library/Fonts/";

/// (key, file under `DIR`, face index).
type Face = (&'static str, &'static str, u32);

const TEXT: [Face; 3] = [("SF", "SFNS.ttf", 0), ("Helvetica Neue", "HelveticaNeue.ttc", 0), ("Arial", "Supplemental/Arial.ttf", 0)];
const MONO: [Face; 3] = [("Menlo", "Menlo.ttc", 0), ("SF Mono", "SFNSMono.ttf", 0), ("Courier New", "Supplemental/Courier New.ttf", 0)];

/// Chinese, Japanese, Korean: they share characters drawn differently, so the reader's language goes first.
const SC: Face = ("Hiragino Sans GB", "Hiragino Sans GB.ttc", 0);
const TC: Face = ("Heiti TC", "STHeiti Light.ttc", 0);
const JA: Face = ("Hiragino Sans", "ヒラギノ角ゴシック W3.ttc", 0);
const KO: Face = ("Apple SD Gothic Neo", "AppleSDGothicNeo.ttc", 0);

/// Behind the text font, in this order. Apple Symbols has the arrows and shapes SF lacks, Menlo ✕ ✖.
const SYMBOLS: [Face; 2] = [("Apple Symbols", "Apple Symbols.ttf", 0), ("Menlo Symbols", "Menlo.ttc", 0)];
/// Thai: Thonburi draws a dotted circle under each vowel sign, for shaping (egui has none) to replace.
const SCRIPTS: [Face; 20] = [
    ("SF Arabic", "SFArabic.ttf", 0),
    ("SF Hebrew", "SFHebrew.ttf", 0),
    ("Sukhumvit Set", "Supplemental/SukhumvitSet.ttc", 2),
    ("Kohinoor Devanagari", "Kohinoor.ttc", 0),
    ("Kohinoor Bangla", "KohinoorBangla.ttc", 0),
    ("Kohinoor Gujarati", "KohinoorGujarati.ttc", 3),
    ("Kohinoor Telugu", "KohinoorTelugu.ttc", 0),
    ("Mukta Mahee", "MuktaMahee.ttc", 0),
    ("Noto Sans Kannada", "NotoSansKannada.ttc", 3),
    ("Noto Sans Oriya", "NotoSansOriya.ttc", 0),
    ("Noto Sans Myanmar", "NotoSansMyanmar.ttc", 6),
    ("Noto Sans Armenian", "NotoSansArmenian.ttc", 6),
    ("SF Georgian", "SFGeorgian.ttf", 0),
    ("Tamil Sangam MN", "Supplemental/Tamil Sangam MN.ttc", 0),
    ("Malayalam Sangam MN", "Supplemental/Malayalam Sangam MN.ttc", 0),
    ("Sinhala Sangam MN", "Supplemental/Sinhala Sangam MN.ttc", 0),
    ("Khmer Sangam MN", "Supplemental/Khmer Sangam MN.ttf", 0),
    ("Lao Sangam MN", "Supplemental/Lao Sangam MN.ttf", 0),
    ("Kailasa", "Supplemental/Kailasa.ttc", 0),
    ("Arial Unicode MS", "Supplemental/Arial Unicode.ttf", 0),
];

/// The whole file, mapped for the life of the process (once per path). `None` when it is not there.
fn map(path: &str) -> Option<&'static [u8]> {
    static MAPS: Maps = LazyLock::new(Default::default);
    mapped(&MAPS, path, true)
}

/// `map` without `bake_text_size`: the font as its designers left it, for titles (large text).
pub fn map_original(path: &str) -> Option<&'static [u8]> {
    static MAPS: Maps = LazyLock::new(Default::default);
    mapped(&MAPS, path, false)
}

type Maps = LazyLock<Mutex<HashMap<String, Option<&'static [u8]>>>>;

fn mapped(maps: &Maps, path: &str, bake: bool) -> Option<&'static [u8]> {
    let mut maps = maps.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = maps.get(path) {
        return *m;
    }
    let m = map_file(path, bake);
    maps.insert(path.to_owned(), m);
    m
}

fn map_file(path: &str, bake: bool) -> Option<&'static [u8]> {
    use std::os::fd::AsRawFd;
    let f = std::fs::File::open(path).ok()?;
    let len = usize::try_from(f.metadata().ok()?.len()).ok().filter(|&n| n > 0)?;
    // SAFETY: a private mapping of an open file, never unmapped. MAP_PRIVATE makes our writes ours alone (the
    // pages written are copied, the file is untouched). The slice is unique until this function returns it.
    // System fonts sit on the sealed system volume, so nothing truncates the file under the mapping.
    let bytes = unsafe {
        let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE, f.as_raw_fd(), 0);
        if p == libc::MAP_FAILED {
            return None;
        }
        std::slice::from_raw_parts_mut(p.cast::<u8>(), len)
    };
    if bake {
        bake_text_size(bytes);
    }
    Some(bytes)
}

/// SF is a variable font whose resting shape is made for 28 pt headlines: tight, light and hard to read at
/// 13 pt, where macOS itself asks for optical size 17 (the smallest). egui can't set a variation, so the
/// smallest optical size is made the resting shape: of the changes ("deltas") a variable font holds, the one
/// that belongs to "opsz at its minimum, all other axes at rest" is told to depend on no axis, so it always
/// applies. That is two bytes for the outlines (gvar) and six for the widths (HVAR), in our private copy of
/// two pages. A font laid out in any other way is left as it is. Returns whether it was changed.
fn bake_text_size(d: &mut [u8]) -> bool {
    fn u16at(d: &[u8], o: usize) -> Option<usize> {
        Some(u16::from_be_bytes(d.get(o..o.checked_add(2)?)?.try_into().ok()?) as usize)
    }
    fn u32at(d: &[u8], o: usize) -> Option<usize> {
        Some(u32::from_be_bytes(d.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
    }
    const REST: usize = 0;
    const MIN: usize = 0xC000; // -1.0 as F2Dot14
    let find = || -> Option<(usize, usize, usize)> {
        if d.get(..4)? != [0, 1, 0, 0] {
            return None; // one TrueType face, not a collection or CFF
        }
        let table = |tag: &[u8]| (0..u16at(d, 4)?).map(|i| 12 + i * 16).find(|&r| d.get(r..r + 4) == Some(tag)).and_then(|r| u32at(d, r + 8));
        // which axis is the optical size, and does it rest above its minimum
        let fvar = table(b"fvar")?;
        let (axes, count, size) = (fvar + u16at(d, fvar + 4)?, u16at(d, fvar + 8)?, u16at(d, fvar + 10)?);
        let opsz = (0..count).find(|i| d.get(axes + i * size..axes + i * size + 4) == Some(b"opsz"))?;
        if u32at(d, axes + opsz * size + 4)? >= u32at(d, axes + opsz * size + 8)? {
            return None;
        }
        let only_opsz = |peak: &dyn Fn(usize) -> Option<usize>| (0..count).all(|a| peak(a) == Some(if a == opsz { MIN } else { REST }));
        let gvar = table(b"gvar")?;
        let tuples = gvar + u32at(d, gvar + 8)?;
        let tuple = (0..u16at(d, gvar + 6)?).map(|i| tuples + i * count * 2).find(|&t| only_opsz(&|a| u16at(d, t + a * 2)))?;
        let hvar = table(b"HVAR")?;
        let store = hvar + u32at(d, hvar + 4)?;
        let regions = store + u32at(d, store + 2)?;
        let region = (0..u16at(d, regions + 2)?).map(|i| regions + 4 + i * count * 6).find(|&r| only_opsz(&|a| u16at(d, r + a * 6 + 2)))?;
        Some((tuple, region, opsz))
    };
    let Some((tuple, region, opsz)) = find() else { return false };
    d[tuple + opsz * 2..][..2].fill(0);
    d[region + opsz * 6..][..6].fill(0);
    true
}

/// How far (in em) a fallback font must move down for its baseline to meet the text font's: egui centres the
/// line boxes of the fonts of one row on each other, so a font with a taller ascent would sit lower.
fn drop_to_baseline(bytes: &[u8], index: u32) -> f32 {
    use ab_glyph::Font;
    fn middle(bytes: &[u8], index: u32) -> Option<f32> {
        let f = ab_glyph::FontRef::try_from_slice_and_index(bytes, index).ok()?;
        // the baseline's place in the line box, from its middle; egui counts the line gap as part of the box
        Some((f.ascent_unscaled() + f.descent_unscaled() - f.line_gap_unscaled()) / 2.0 / f.units_per_em()?)
    }
    static TEXT_MIDDLE: LazyLock<f32> = LazyLock::new(|| {
        let t = TEXT.iter().find_map(|t| Some((map(&format!("{DIR}{}", t.1))?, t.2)));
        t.and_then(|(b, i)| middle(b, i)).unwrap_or(0.38) * TEXT_SCALE
    });
    middle(bytes, index).map_or(0.0, |m| *TEXT_MIDDLE - m)
}

/// Add `face` to the end of `family`, if it is installed: the family's own font at `scale`, or a fallback.
fn push(f: &mut FontDefinitions, family: &FontFamily, face: &Face, scale: Option<f32>) -> bool {
    if !f.font_data.contains_key(face.0) {
        let Some(bytes) = map(&format!("{DIR}{}", face.1)) else { return false };
        // egui panics on a font it can't read: never hand it one (a damaged or changed system file)
        if ab_glyph::FontRef::try_from_slice_and_index(bytes, face.2).is_err() {
            return false;
        }
        let tweak = match scale {
            Some(scale) => FontTweak { scale, ..Default::default() },
            None => FontTweak { y_offset_factor: drop_to_baseline(bytes, face.2), ..Default::default() },
        };
        f.font_data.insert(face.0.into(), Arc::new(FontData { index: face.2, ..FontData::from_static(bytes).tweak(tweak) }));
    }
    f.families.entry(family.clone()).or_default().push(face.0.into());
    true
}

/// The CJK fonts, the one for the user's first language in front.
fn cjk(language: &str) -> [Face; 4] {
    match language {
        l if l.starts_with("ja") => [JA, SC, TC, KO],
        l if l.starts_with("ko") => [KO, SC, TC, JA],
        l if l.starts_with("zh-Hant") || l.starts_with("zh-TW") || l.starts_with("zh-HK") => [TC, SC, JA, KO],
        _ => [SC, TC, JA, KO],
    }
}

fn language() -> String {
    objc2::rc::autoreleasepool(|_| {
        objc2_foundation::NSLocale::preferredLanguages().firstObject().map(|s| s.to_string()).unwrap_or_default()
    })
}

/// The text, monospace and icon families.
pub fn definitions() -> FontDefinitions {
    let mut f = FontDefinitions::empty();
    f.font_data.insert("Icons".into(), Arc::new(FontData::from_static(ICONS)));
    // the same font behind text, for its emoji: on the text's baseline, not in a box of its own
    let line = FontTweak { y_offset_factor: drop_to_baseline(ICONS, 0), ..Default::default() };
    f.font_data.insert("Emoji".into(), Arc::new(FontData::from_static(ICONS).tweak(line)));
    let (text, mono, icons) = (FontFamily::Proportional, FontFamily::Monospace, crate::theme::icons());
    let sans = TEXT.iter().find(|t| push(&mut f, &text, t, Some(TEXT_SCALE))).map(|t| t.0);
    // egui panics on an empty family: with no SF, Helvetica or Arial the icon font still stands in it
    let behind = |f: &mut FontDefinitions, family: &FontFamily| {
        f.families.entry(family.clone()).or_default().push("Emoji".into());
        for face in SYMBOLS.iter().chain(&cjk(&language())).chain(&SCRIPTS) {
            push(f, family, face, None);
        }
    };
    MONO.iter().find(|m| push(&mut f, &mono, m, Some(MONO_SCALE)));
    f.families.entry(mono.clone()).or_default().extend(sans.map(String::from));
    behind(&mut f, &text);
    behind(&mut f, &mono);
    f.families.insert(icons, std::iter::once("Icons".into()).chain(sans.map(String::from)).collect());
    f
}

/// Give `ctx` the fonts, once. egui's own "are they the same?" check compares the bytes, which would read
/// every mapped file end to end.
pub fn install(ctx: &egui::Context) {
    let id = egui::Id::new("mac_fonts_installed");
    if ctx.data(|d| d.get_temp::<bool>(id)).is_none() {
        ctx.data_mut(|d| d.insert_temp(id, true));
        ctx.set_fonts(definitions());
        crate::perf::startup_mark("fonts mapped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;

    fn ctx() -> egui::Context {
        let ctx = egui::Context::default();
        install(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        ctx
    }

    /// Has `c` a picture (not just an entry: colour emoji fonts have empty outlines) in the first font of
    /// `family` that knows it, which is the one egui draws with?
    fn draws(f: &FontDefinitions, family: &FontFamily, c: char) -> Option<String> {
        use ab_glyph::Font;
        f.families[family].iter().find_map(|k| {
            let d = &f.font_data[k];
            let font = ab_glyph::FontRef::try_from_slice_and_index(&d.font, d.index).unwrap();
            let id = font.glyph_id(c);
            (id.0 != 0).then(|| font.outline(id).map(|_| k.clone())).flatten()
        })
    }

    #[test]
    fn text_in_every_script_and_the_symbols_draw() {
        let f = definitions();
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            for s in [
                "Aa0 éüñ ßøÅ ƒ Жя Ωλ Tiếng Việt", "日本語 漢字 汉字 猫 フォルダ ひらがな 한국어", "مرحبا שלום สวัสดี नमस्ते",
                "বাংলা தமிழ் తెలుగు ಕನ್ನಡ മലയാളം ગુજરાતી ਪੰਜਾਬੀ ଓଡ଼ିଆ සිංහල ខ្មែរ ລາວ မြန်မာ ქართული Հայերեն བོད",
                "⌃⌥⇧⌘⌫⌦⏎⇥⎋↩↵←↑→↓↗↺", "✓✕✖✗×•·…–—“”°½¼±≈≤−∿★☆♥☰⚑⚠⚡⋯◆▣▤▲▴▶▸▼▾◀●⟲⟳⧉⠿ⓘ⏻",
                "⏭⏮⏸⏵🎞👁📁🗁🔥👍👎🎉🙏🚀🤔❤⭐✨✅❌💯😂😀📌💬🎁",
            ] {
                for c in s.chars().filter(|c| !c.is_whitespace()) {
                    assert!(draws(&f, &family, c).is_some(), "U+{:04X} {c} in {family:?}", c as u32);
                }
            }
        }
    }

    /// Every non-ASCII character in the app's own strings (the source without its comments and tests).
    #[test]
    fn every_character_the_app_prints_draws() {
        // emoji only typed into generated web pages (`thread::EMOJI`), which a browser draws
        const PAGES_ONLY: &str = "💀🤡🤷👻👌🧢";
        let f = definitions();
        let mut dirs = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut bad = std::collections::BTreeMap::new();
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("tests.rs") {
                    for (n, l) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
                        for c in l.split("//").next().unwrap_or("").chars().filter(|&c| c > '~') {
                            let blank = c.is_whitespace() || matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{200B}'..='\u{200F}' | '\u{1F3FB}'..='\u{1F3FF}');
                            if !blank && !PAGES_ONLY.contains(c) && draws(&f, &FontFamily::Proportional, c).is_none() {
                                bad.entry(c).or_insert_with(|| format!("{}:{}", p.display(), n + 1));
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "no font draws: {bad:?}");
    }

    #[test]
    fn the_reader_s_language_picks_the_han_font() {
        for (l, k) in [("en-US", "Hiragino Sans GB"), ("ja-JP", "Hiragino Sans"), ("zh-Hant-TW", "Heiti TC"), ("zh-Hans-CN", "Hiragino Sans GB"), ("ko-KR", "Apple SD Gothic Neo"), ("", "Hiragino Sans GB")] {
            assert_eq!(cjk(l)[0].0, k, "{l}");
        }
    }

    /// The icon font has Segoe's metrics: em-square cells, so a 14 px icon is a 14 x 14 box.
    #[test]
    fn icons_are_em_squares() {
        use ab_glyph::Font;
        let font = ab_glyph::FontRef::try_from_slice(ICONS).unwrap();
        let em = font.units_per_em().unwrap();
        assert_eq!((font.ascent_unscaled(), font.descent_unscaled(), font.line_gap_unscaled()), (em, 0.0, 0.0));
        let mut n = 0;
        for (id, c) in font.codepoint_ids() {
            if !matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{10FFFC}') {
                continue; // emoji: text, with text's own spacing
            }
            assert_eq!(font.h_advance_unscaled(id), em, "U+{:04X}", c as u32);
            let b = font.outline(id).unwrap_or_else(|| panic!("U+{:04X} is empty", c as u32)).bounds;
            let (x0, x1, y0, y1) = (b.min.x.min(b.max.x), b.min.x.max(b.max.x), b.min.y.min(b.max.y), b.min.y.max(b.max.y));
            assert!(x0 >= -0.01 * em && y0 >= -0.01 * em && x1 <= 1.01 * em && y1 <= 1.01 * em, "U+{:04X} leaves its box: {b:?}", c as u32);
            // centred; the silent speaker stays where the one with waves has it
            let lean = if c == '\u{E992}' { 0.2 } else { 0.12 };
            assert!(((x0 + x1) / 2.0 / em - 0.5).abs() < lean && ((y0 + y1) / 2.0 / em - 0.5).abs() < 0.12, "U+{:04X} is off centre: {b:?}", c as u32);
            n += 1;
        }
        assert!(n >= 133, "{n} icons");
    }

    /// SF at rest is drawn for headlines; the baked one must be exactly SF at optical size 17.
    #[test]
    fn system_font_is_the_text_size_one() {
        use ab_glyph::{Font, VariableFont};
        let raw = std::fs::read(format!("{DIR}SFNS.ttf")).unwrap();
        let mut want = ab_glyph::FontRef::try_from_slice(&raw).unwrap();
        let headline = want.h_advance_unscaled(want.glyph_id('i'));
        assert!(want.set_variation(b"opsz", 17.0));
        let mut copy = raw.clone();
        assert!(bake_text_size(&mut copy), "SFNS.ttf is not laid out as expected");
        let got = ab_glyph::FontRef::try_from_slice(&copy).unwrap();
        assert!(got.h_advance_unscaled(got.glyph_id('i')) > headline);
        for c in "ABCXYZabcdefghijklmnopqrstuvwxyz0123456789.,:;!?()éЖΩ".chars() {
            let id = got.glyph_id(c);
            assert!((got.h_advance_unscaled(id) - want.h_advance_unscaled(id)).abs() < 1.5, "{c}");
            let (a, b) = (got.outline(id).unwrap().bounds, want.outline(id).unwrap().bounds);
            for (p, q) in [(a.min.x, b.min.x), (a.max.x, b.max.x), (a.min.y, b.min.y), (a.max.y, b.max.y)] {
                assert!((p - q).abs() < 1.5, "{c}: {a:?} vs {b:?}");
            }
        }
        // damaged or other files: refused, never a panic
        for cut in [0, 3, 12, 300, 2000, raw.len() / 2] {
            bake_text_size(&mut raw[..cut].to_vec());
        }
        assert!(!bake_text_size(&mut std::fs::read(format!("{DIR}Supplemental/Arial.ttf")).unwrap()));
    }

    /// Every font of a row draws on one baseline: 'H' and its fallbacks' flat-footed letters.
    #[test]
    fn fallback_fonts_share_the_baseline() {
        let ctx = ctx();
        let foot = |s: &str| {
            let g = ctx.fonts_mut(|f| f.layout_no_wrap(s.into(), FontId::proportional(100.0), egui::Color32::WHITE));
            let glyphs = &g.rows[0].glyphs;
            glyphs.iter().map(|g| g.pos.y + g.uv_rect.offset.y + g.uv_rect.size.y).collect::<Vec<_>>()
        };
        // H, then: Han with a foot, Hangul, Hebrew, Devanagari, a heart from the icon font
        for (c, slack) in [('日', 12.0), ('正', 12.0), ('한', 14.0), ('ה', 3.0), ('म', 3.0), ('❤', 12.0), ('⋯', 40.0)] {
            let y = foot(&format!("H{c}"));
            assert!((y[1] - y[0]).abs() < slack, "{c}: {} beside H's {}", y[1], y[0]);
        }
    }

    #[test]
    fn code_is_monospaced_and_as_wide_as_consolas() {
        let ctx = ctx();
        let w = |s: &str, id: FontId| ctx.fonts_mut(|f| f.layout_no_wrap(s.into(), id, egui::Color32::WHITE).size().x);
        let m = FontId::monospace(100.0);
        assert_eq!(w("iiiiiiiiii", m.clone()), w("WWWWWWWWWW", m.clone()));
        assert!((w("0123456789", m) - 550.0).abs() < 3.0);
        // SF beside Segoe UI (measured on Windows): the same sentence within a few percent
        let t = w("The quick brown fox jumps over the lazy dog", FontId::proportional(100.0));
        assert!((1950.0..2150.0).contains(&t), "{t}");
    }
}

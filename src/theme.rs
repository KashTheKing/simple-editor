//! Match the user's Windows theme: light/dark from the registry, brand accent #335FFF.
//! Bare, flat, Windows-Forms-ish visuals; DaVinci-like layout comes from the panels, not styling.

use eframe::egui::{self, Color32, CornerRadius, Theme, Visuals};
use serde::{Deserialize, Serialize};


/// The app's brand accent (#335FFF). Settings > Appearance can still override it.
// ponytail: was the Windows DWM accent; a "follow Windows accent" toggle can come back if anyone asks
pub fn system_accent() -> Color32 {
    Color32::from_rgb(0x33, 0x5f, 0xff)
}

/// Colours for custom-painted widgets (timeline, preview, waveforms).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub accent: Color32,
    pub bg: Color32,
    pub panel: Color32,
    pub header: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub clip_video: Color32,
    pub clip_audio: Color32,
    pub clip_image: Color32,
    pub clip_text: Color32,
    pub clip_sequence: Color32,
    pub clip_shape: Color32,
    pub clip_adjust: Color32,
    pub waveform: Color32,
    pub playhead: Color32,
    pub in_out: Color32,
    pub keyframe: Color32,
    pub selection: Color32,
    /// Corner radius for custom-painted widget-like surfaces (buttons, chips, cards).
    pub rounding: f32,
    /// Corner radius for timeline clips (0 in the sharp look - fully rectangular).
    pub clip_rounding: f32,
}

impl Palette {
    pub fn new(dark: bool, accent: Color32) -> Self {
        // Aero is the bright sky-and-glass look whatever the system theme says
        let dark = dark && !aero();
        let mut p = Self::flat(dark, accent);
        if aero() {
            let c = |r, g, b| Color32::from_rgb(r, g, b);
            if dark {
                (p.bg, p.panel, p.header, p.border) = (c(14, 22, 34), c(24, 36, 54), c(36, 56, 84), c(78, 116, 164));
                (p.text, p.text_dim) = (c(232, 242, 255), c(158, 182, 210));
            } else {
                (p.bg, p.panel, p.header, p.border) = (c(246, 251, 255), c(232, 242, 252), c(208, 226, 246), c(132, 166, 204));
                (p.text, p.text_dim) = (c(16, 32, 52), c(76, 98, 124));
            }
            p.rounding = 6.0;
            p.clip_rounding = 4.0;
        }
        p
    }
    fn flat(dark: bool, accent: Color32) -> Self {
        let g = |v: u8| Color32::from_gray(v);
        if dark {
            Self {
                accent,
                bg: g(28),
                panel: g(38),
                header: g(46),
                border: g(62),
                text: g(225),
                text_dim: g(150),
                clip_video: Color32::from_rgb(62, 98, 142),
                clip_audio: Color32::from_rgb(56, 120, 84),
                clip_image: Color32::from_rgb(110, 84, 140),
                clip_text: Color32::from_rgb(150, 112, 58),
                clip_sequence: Color32::from_rgb(60, 130, 140),
                clip_shape: Color32::from_rgb(120, 100, 60),
                clip_adjust: Color32::from_rgb(96, 96, 110),
                waveform: Color32::from_rgb(150, 215, 170),
                playhead: Color32::from_rgb(235, 70, 70),
                in_out: accent,
                keyframe: Color32::from_rgb(255, 200, 60),
                selection: accent,
                rounding: 2.0,
                clip_rounding: 0.0,
            }
        } else {
            Self {
                accent,
                bg: g(250),
                panel: g(240),
                header: g(228),
                border: g(200),
                text: g(20),
                text_dim: g(100),
                clip_video: Color32::from_rgb(150, 180, 220),
                clip_audio: Color32::from_rgb(150, 205, 170),
                clip_image: Color32::from_rgb(190, 170, 215),
                clip_text: Color32::from_rgb(225, 195, 140),
                clip_sequence: Color32::from_rgb(150, 205, 215),
                clip_shape: Color32::from_rgb(225, 210, 160),
                clip_adjust: Color32::from_rgb(190, 190, 205),
                waveform: Color32::from_rgb(30, 110, 60),
                playhead: Color32::from_rgb(220, 40, 40),
                in_out: accent,
                keyframe: Color32::from_rgb(200, 140, 0),
                selection: accent,
                rounding: 2.0,
                clip_rounding: 0.0,
            }
        }
    }
    pub fn clip_color(&self, kind: crate::model::ClipKind) -> Color32 {
        use crate::model::ClipKind::*;
        match kind {
            Video => self.clip_video,
            Audio => self.clip_audio,
            Image => self.clip_image,
            Text => self.clip_text,
            Sequence => self.clip_sequence,
            Shape => self.clip_shape,
            Adjustment => self.clip_adjust,
            Browser => self.clip_shape, // ws:browser-layer: drawn art, like a shape
        }
    }
}

/// Settings-window override for `Palette`'s hand-tuned colours ("Appearance" tab). `mode` picks the
/// base ("system" = today's Windows-derived behaviour, untouched; "light"/"dark" force the base;
/// "custom" keeps following Windows but every field below can still override it); each colour is
/// `None` until the user turns it on, so an untouched `PaletteOverride` changes nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PaletteOverride {
    pub mode: String,
    /// Name of the built-in preset this override started from ("" = none / hand-made).
    pub preset: String,
    pub background: Option<[u8; 3]>,
    pub panel: Option<[u8; 3]>,
    pub header: Option<[u8; 3]>,
    pub border: Option<[u8; 3]>,
    pub text: Option<[u8; 3]>,
    pub text_dim: Option<[u8; 3]>,
    pub accent: Option<[u8; 3]>,
    pub selection: Option<[u8; 3]>,
    pub keyframe: Option<[u8; 3]>,
    pub waveform: Option<[u8; 3]>,
    pub clip_video: Option<[u8; 3]>,
    pub clip_audio: Option<[u8; 3]>,
    pub clip_image: Option<[u8; 3]>,
    pub clip_text: Option<[u8; 3]>,
    pub clip_sequence: Option<[u8; 3]>,
    pub clip_shape: Option<[u8; 3]>,
    pub clip_adjust: Option<[u8; 3]>,
    pub playhead: Option<[u8; 3]>,
    /// Corner radius (px) for widgets/windows/custom surfaces; `None` = the Look setting decides.
    pub rounding: Option<u8>,
    /// Corner radius (px) for timeline clips.
    pub clip_rounding: Option<u8>,
}

/// `palette(ctx)` layered with a user override. "system" mode (the default, everything `None`) is
/// exactly `palette(ctx)` - the round-trip the Settings window's "Reset to system" button restores.
pub fn palette_with(ctx: &egui::Context, ov: &PaletteOverride) -> Palette {
    let dark = match ov.mode.as_str() {
        "light" => false,
        "dark" => true,
        // "custom" / "system": follow Windows for the base; any colour overrides still apply
        _ => ctx.style().visuals.dark_mode,
    };
    if aero() {
        // Aero owns the chrome colours (its sky-and-glass set); clip, accent and marker colours still apply
        let dark = ctx.style().visuals.dark_mode;
        let mut p = Palette::new(dark, ov.accent.map(rgb).unwrap_or_else(|| Color32::from_rgb(0x2a, 0x8c, 0xf0)));
        let keep = (p.bg, p.panel, p.header, p.border, p.text, p.text_dim, p.rounding, p.clip_rounding);
        apply_overrides(&mut p, ov);
        (p.bg, p.panel, p.header, p.border, p.text, p.text_dim, p.rounding, p.clip_rounding) = keep;
        return p;
    }
    let mut p = Palette::new(dark, ov.accent.map(rgb).unwrap_or_else(system_accent));
    apply_overrides(&mut p, ov);
    p
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Layer the `Some` colour fields of `ov` onto `p` (accent/mode are handled by the caller).
fn apply_overrides(p: &mut Palette, ov: &PaletteOverride) {
    if let Some(c) = ov.background {
        p.bg = rgb(c);
    }
    if let Some(c) = ov.panel {
        p.panel = rgb(c);
    }
    if let Some(c) = ov.header {
        p.header = rgb(c);
    }
    if let Some(c) = ov.border {
        p.border = rgb(c);
    }
    if let Some(c) = ov.text {
        p.text = rgb(c);
    }
    if let Some(c) = ov.text_dim {
        p.text_dim = rgb(c);
    }
    if let Some(c) = ov.selection {
        p.selection = rgb(c);
    }
    if let Some(c) = ov.keyframe {
        p.keyframe = rgb(c);
    }
    if let Some(c) = ov.waveform {
        p.waveform = rgb(c);
    }
    if let Some(c) = ov.clip_video {
        p.clip_video = rgb(c);
    }
    if let Some(c) = ov.clip_audio {
        p.clip_audio = rgb(c);
    }
    if let Some(c) = ov.clip_image {
        p.clip_image = rgb(c);
    }
    if let Some(c) = ov.clip_text {
        p.clip_text = rgb(c);
    }
    if let Some(c) = ov.clip_sequence {
        p.clip_sequence = rgb(c);
    }
    if let Some(c) = ov.clip_shape {
        p.clip_shape = rgb(c);
    }
    if let Some(c) = ov.clip_adjust {
        p.clip_adjust = rgb(c);
    }
    if let Some(c) = ov.playhead {
        p.playhead = rgb(c);
    }
    if let Some(r) = ov.rounding {
        p.rounding = r as f32;
    }
    if let Some(r) = ov.clip_rounding {
        p.clip_rounding = r as f32;
    }
}

/// Darken an opaque colour by multiplying its RGB.
fn darken(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb(
        (c.r() as f32 * f) as u8,
        (c.g() as f32 * f) as u8,
        (c.b() as f32 * f) as u8,
    )
}

/// `lighten` for painters outside this module.
pub fn lighten_pub(c: Color32, f: f32) -> Color32 {
    lighten(c, f)
}

/// Lighten an opaque colour by lerping its RGB toward white.
fn lighten(c: Color32, f: f32) -> Color32 {
    let l = |v: u8| (v as f32 + (255.0 - v as f32) * f) as u8;
    Color32::from_rgb(l(c.r()), l(c.g()), l(c.b()))
}

/// `c`, lighter on a dark `panel` or darker on a light one until it stands off it.
fn off_panel(c: Color32, panel: Color32) -> Color32 {
    let from_panel = |c: Color32| contrast([c.r(), c.g(), c.b()], [panel.r(), panel.g(), panel.b()]);
    let dark = from_panel(Color32::WHITE) > from_panel(Color32::BLACK);
    let step = |k: u8| if dark { lighten(c, k as f32 * 0.05) } else { darken(c, 1.0 - k as f32 * 0.05) };
    (0..=20).map(step).find(|c| from_panel(*c) >= OFF_PANEL).unwrap_or(c)
}

/// Text needs 4.5; a shape reads from half that.
const OFF_PANEL: f32 = 2.2;

/// The accent as a text box paints its selected text: far enough from the selection behind it to be read (the accent
/// itself, on its own tint, is not).
pub fn selected_text(v: &Visuals) -> Color32 {
    let (sel, under) = (v.selection.bg_fill, v.extreme_bg_color);
    let mix = |s: u8, u: u8| (s as u16 + u as u16 * (255 - sel.a()) as u16 / 255).min(255) as u8;
    let bg = [mix(sel.r(), under.r()), mix(sel.g(), under.g()), mix(sel.b(), under.b())];
    let from_bg = |c: Color32| contrast([c.r(), c.g(), c.b()], bg);
    let lighter = from_bg(Color32::WHITE) > from_bg(Color32::BLACK);
    let accent = v.selection.stroke.color;
    let step = |k: u8| if lighter { lighten(accent, k as f32 * 0.05) } else { darken(accent, 1.0 - k as f32 * 0.05) };
    (0..=20).map(step).find(|c| from_bg(*c) >= 4.5).unwrap_or(if lighter { Color32::WHITE } else { Color32::BLACK })
}

fn visuals(dark: bool, ov: &PaletteOverride, cozy: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let accent = ov.accent.map(rgb).unwrap_or_else(system_accent);
    let r = CornerRadius::same(ov.rounding.unwrap_or(if cozy { 8 } else { 2 }));
    v.window_corner_radius = r;
    v.menu_corner_radius = r;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    // Presets/custom colours: retint egui-native chrome (menus, combos, windows) to match the
    // custom-painted panes. Untouched overrides leave egui's stock dark/light visuals alone.
    let has_colors = ov.background.is_some() || ov.panel.is_some() || ov.header.is_some() || ov.border.is_some() || ov.text.is_some();
    if has_colors {
        let mut p = Palette::new(dark, accent);
        apply_overrides(&mut p, ov);
        v.panel_fill = p.panel;
        v.window_fill = p.panel;
        v.extreme_bg_color = p.bg;
        v.faint_bg_color = p.header;
        v.override_text_color = Some(p.text);
        v.window_stroke.color = p.border;
        v.widgets.noninteractive.bg_fill = p.panel;
        v.widgets.noninteractive.weak_bg_fill = p.panel;
        v.widgets.noninteractive.bg_stroke.color = p.border;
        v.widgets.inactive.bg_fill = p.header;
        v.widgets.inactive.weak_bg_fill = p.header;
        v.widgets.hovered.bg_fill = lighten(p.header, 0.08);
        v.widgets.hovered.weak_bg_fill = lighten(p.header, 0.08);
        v.widgets.open.bg_fill = p.header;
        v.widgets.open.weak_bg_fill = p.header;
    }
    // what an unticked box and a slider's rail are painted in: off the panel, so "off" shows in a still
    // picture. The buttons keep `weak_bg_fill`.
    v.widgets.inactive.bg_fill = off_panel(v.widgets.inactive.bg_fill, v.panel_fill);
    v.widgets.hovered.bg_fill = off_panel(v.widgets.hovered.bg_fill, v.panel_fill);
    v.selection.bg_fill = if dark { accent.linear_multiply(0.6) } else { accent.linear_multiply(0.35) };
    v.selection.stroke.color = accent;
    v.hyperlink_color = accent;
    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
    v.widgets.hovered.bg_stroke.color = accent;
    v.slider_trailing_fill = true;
    if cozy {
        // Soft borders: at rest a stroke just darker than the button's own fill; lighter on hover.
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive] {
            w.bg_stroke = egui::Stroke::new(1.0, darken(w.weak_bg_fill, 0.75));
        }
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, lighten(v.widgets.hovered.weak_bg_fill, 0.35));
        v.widgets.open.bg_stroke = egui::Stroke::new(1.0, darken(v.widgets.open.weak_bg_fill, 0.75));
    }
    v
}

/// Ordered filename candidates for each family - first one present in `%WINDIR%\Fonts` wins. Segoe UI /
/// Consolas ship on every supported Windows 10/11 SKU; Tahoma/Arial and Courier New/Lucida Console are
/// there as a defensive fallback, not because either is expected to be needed.
#[cfg(windows)]
const SANS_CANDIDATES: [&str; 3] = ["segoeui.ttf", "tahoma.ttf", "arial.ttf"];
#[cfg(windows)]
const MONO_CANDIDATES: [&str; 3] = ["consola.ttf", "cour.ttf", "lucon.ttf"];
/// Windows' own icon font: Segoe Fluent Icons (Windows 11), else Segoe MDL2 Assets (Windows 10). Every
/// codepoint `Glyph::icon` maps to exists in both (see `tools::tests::every_icon_exists_in_both_fonts`).
#[cfg(windows)]
const ICON_CANDIDATES: [&str; 2] = ["SegoeIcons.ttf", "segmdl2.ttf"];

/// The font family `Glyph::icon` characters are painted in: the icon font, then Segoe UI - egui panics
/// laying out text in a family with no fonts, so an install without either icon font still gets one.
pub fn icons() -> egui::FontFamily {
    static ICONS: std::sync::LazyLock<egui::FontFamily> =
        std::sync::LazyLock::new(|| egui::FontFamily::Name("icons".into()));
    ICONS.clone()
}

/// Bytes of the first candidate filename found in `dir`, or `None` if none of them exist there.
#[cfg(windows)]
fn find_font(dir: &std::path::Path, candidates: &[&str]) -> Option<Vec<u8>> {
    candidates.iter().find_map(|name| std::fs::read(dir.join(name)).ok())
}

/// Last-resort fallback when NONE of a family's named candidates exist (never expected on a real
/// Windows 10/11 install) - whatever `fontdb` finds on the system, so the family is never left with
/// zero fonts (egui panics the moment it needs to lay out text in an empty `FontFamily`).
#[cfg(windows)]
fn fontdb_fallback() -> Option<Vec<u8>> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let id = db.faces().next()?.id;
    let mut out = None;
    db.with_face_data(id, |data, _| out = Some(data.to_vec()));
    out
}

/// Register the first font found for `family` (by `key`) into `defs`, trying `find_font` then
/// `fontdb_fallback`. A family that finds nothing at all (should not happen) is simply left as egui's
/// `FontDefinitions::empty()` set it - empty - since there is nothing real to hand it.
#[cfg(windows)]
fn add_family(defs: &mut egui::FontDefinitions, dir: &std::path::Path, family: egui::FontFamily, key: &str, candidates: &[&str]) {
    if let Some(bytes) = find_font(dir, candidates).or_else(fontdb_fallback) {
        defs.font_data.insert(key.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        defs.families.entry(family).or_default().insert(0, key.into());
    }
}

/// Segoe UI + Consolas read straight from disk instead of the ~1.4 MB of Hack/NotoEmoji/Ubuntu-Light/
/// emoji-icon TTFs eframe's `default_fonts` feature used to embed (now dropped from Cargo.toml).
/// `FontDefinitions::empty()`, not `::default()` - the two only differ when that Cargo feature happens
/// to be enabled, and starting from `empty()` stays correct even if a future dependency re-enables it.
#[cfg(windows)]
fn fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::empty();
    let dir =
        std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    add_family(&mut f, &dir, egui::FontFamily::Proportional, "Segoe UI", &SANS_CANDIDATES);
    add_family(&mut f, &dir, egui::FontFamily::Monospace, "Consolas", &MONO_CANDIDATES);
    // Segoe UI Symbol behind Segoe UI, so text symbols (∿ ✕ ◀ ▶ ◆) render instead of tofu
    if let Some(bytes) = find_font(&dir, &["seguisym.ttf"]) {
        f.font_data.insert("Segoe UI Symbol".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        f.families.entry(egui::FontFamily::Proportional).or_default().push("Segoe UI Symbol".into());
    }
    let chain = f.families.entry(icons()).or_default();
    if let Some(bytes) = find_font(&dir, &ICON_CANDIDATES) {
        f.font_data.insert("Segoe Icons".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        chain.push("Segoe Icons".into());
    }
    if f.font_data.contains_key("Segoe UI") {
        chain.push("Segoe UI".into());
    }
    f
}

/// Segoe UI Symbol as the last fallback of the text font, added to a running context: the player
/// loads it the first time a menu opens (submenu arrows), not before its first frame.
#[cfg(windows)]
pub fn add_symbols(ctx: &egui::Context) {
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    if let Some(bytes) = find_font(&dir, &["seguisym.ttf"]) {
        let fam = egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest };
        ctx.add_font(egui::epaint::text::FontInsert::new("Segoe UI Symbol", egui::FontData::from_owned(bytes), vec![fam]));
    }
}

/// The player's fonts: Segoe UI and the icon font only - no Consolas / Segoe UI Symbol to read before
/// the first frame (the editor swaps in the full set when it is built).
#[cfg(windows)]
pub fn player_fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::empty();
    let dir =
        std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    add_family(&mut f, &dir, egui::FontFamily::Proportional, "Segoe UI", &SANS_CANDIDATES);
    if let Some(sans) = f.families.get(&egui::FontFamily::Proportional).cloned() {
        f.families.insert(egui::FontFamily::Monospace, sans);
    }
    let chain = f.families.entry(icons()).or_default();
    if let Some(bytes) = find_font(&dir, &ICON_CANDIDATES) {
        f.font_data.insert("Segoe Icons".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        chain.push("Segoe Icons".into());
    }
    if f.font_data.contains_key("Segoe UI") {
        chain.push("Segoe UI".into());
    }
    f
}

/// macOS: SF, Menlo and the Mac build's icon font, with every fallback behind them from the start
/// (`mac::fonts` maps the files, so there is nothing to put off to the first menu).
#[cfg(all(test, target_os = "macos"))]
use crate::mac::fonts::definitions as fonts;

/// Real fonts for a headless test `egui::Context`. Dropping eframe's `default_fonts` feature
/// (size-diet) means `egui::FontDefinitions::default()` is now empty crate-wide, so a bare
/// `egui::Context::default()` that never calls `set_fonts` has NO glyphs at all - harmless for tests
/// that only check state, but a handful of existing headless UI tests measure real text/button metrics
/// (tooltips, `Glyph::Letter`, wrapped labels) and need real ones. `#[cfg(test)]`: adds nothing to the
/// release binary, the whole point of dropping the embedded fonts in the first place.
#[cfg(test)]
pub(crate) fn test_fonts() -> egui::FontDefinitions {
    fonts()
}

/// Apply the theme preference ("system" | "dark" | "light"), palette override, and look
/// ("cozy" = rounded + soft borders, anything else = sharp) to the egui context.
pub fn apply(ctx: &egui::Context, pref: &str, ov: &PaletteOverride, look: &str) {
    // set_fonts is a no-op when unchanged; egui's own Ctrl+=/Ctrl+-/Ctrl+0 UI zoom would hijack the
    // timeline zoom hotkeys (and persist across runs)
    #[cfg(windows)]
    ctx.set_fonts(fonts());
    #[cfg(target_os = "macos")]
    crate::mac::fonts::install(ctx);
    apply_visuals(ctx, pref, ov, look);
}

/// ws:forum-ui: Settings ▸ Appearance ▸ Clear borders - thicker, brighter lines between panels and
/// around windows, for dark themes where panels blend together. Off leaves the theme's own strokes.
pub fn clear_borders(ctx: &egui::Context, on: bool) {
    if !on {
        return;
    }
    ctx.all_styles_mut(|s| {
        let line = s.visuals.widgets.noninteractive.fg_stroke.color.gamma_multiply(0.55);
        s.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.5, line);
        s.visuals.window_stroke = egui::Stroke::new(1.5, line);
    });
}

/// `apply` without the font set: the player keeps its lighter `player_fonts`.
pub fn apply_visuals(ctx: &egui::Context, pref: &str, ov: &PaletteOverride, look: &str) {
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    let cozy = look != "sharp";
    let is_aero = look == "aero";
    set_aero(is_aero);
    ctx.add_plugin(Gel);
    if is_aero {
        // always the bright look: Aero is sky, glass and gel, never a navy dark mode
        ctx.set_visuals_of(Theme::Dark, aero_visuals(false, ov));
        ctx.set_visuals_of(Theme::Light, aero_visuals(false, ov));
    } else {
        ctx.set_visuals_of(Theme::Dark, visuals(true, ov, cozy));
        ctx.set_visuals_of(Theme::Light, visuals(false, ov, cozy));
    }
    let theme = match pref {
        "dark" => egui::ThemePreference::Dark,
        "light" => egui::ThemePreference::Light,
        _ => egui::ThemePreference::System,
    };
    // a preset's colours are for its own base: "Follow the system" on a light Mac must not put egui's black
    // headings on the default preset's dark panels
    #[cfg(target_os = "macos")]
    let theme = match (theme, ov.mode.as_str()) {
        (egui::ThemePreference::System, "dark") => egui::ThemePreference::Dark,
        (egui::ThemePreference::System, "light") => egui::ThemePreference::Light,
        (t, _) => t,
    };
    ctx.set_theme(theme);
    // (of both themes: egui switches between them when the system does)
    ctx.all_styles_mut(|s| {
        // from egui's own sizes each time, so a look chosen after another one keeps nothing of it
        let fresh = egui::Style::default();
        (s.spacing, s.text_styles) = (fresh.spacing, fresh.text_styles);
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = if is_aero { egui::vec2(11.0, 5.0) } else { egui::vec2(6.0, 2.0) };
        if is_aero {
            // roomier: bigger targets, bigger text, more air between rows
            s.spacing.interact_size.y = 26.0;
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.icon_width = CHECK;
            s.spacing.icon_width_inner = 10.0;
            s.spacing.slider_rail_height = 6.0;
            s.spacing.combo_height = 320.0;
            for (style, size) in [
                (egui::TextStyle::Body, 14.5),
                (egui::TextStyle::Button, 14.5),
                (egui::TextStyle::Small, 11.5),
                (egui::TextStyle::Heading, 20.0),
            ] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
        }
    });
}

/// Palette for the theme currently in effect.
pub fn palette(ctx: &egui::Context) -> Palette {
    Palette::new(ctx.style().visuals.dark_mode, system_accent())
}

/// WCAG contrast ratio between two sRGB colours (1..21).
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let l = |c: [u8; 3]| {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    };
    let (x, y) = (l(a), l(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Built-in theme preset names, in menu order.
pub const PRESETS: &[&str] = &[
    "Charcoal Dark",
    "Dark High Contrast",
    "Light High Contrast",
    "Cyberpunk Neon",
    "GitHub Dark",
    "GitHub Light",
    "GitHub Dimmed",
    "GitHub High Contrast",
    "One Dark Pro",
    "Dracula",
    "Catppuccin Latte",
    "Catppuccin Frappé",
    "Catppuccin Macchiato",
    "Catppuccin Mocha",
    "Tokyo Night",
    "Tokyo Night Storm",
    "Tokyo Night Moon",
    "Tokyo Night Light",
    "Night Owl",
    "Shades of Purple",
    "SynthWave '84",
    "Nord",
    "Ayu Dark",
    "Ayu Mirage",
    "Ayu Light",
    "Premiere Pro Dark",
    "Premiere Pro Light",
    "DaVinci Resolve Dark",
    "DaVinci Resolve Light",
    "CapCut Dark",
    "CapCut Light",
];

/// A built-in theme as a ready-made override. `None` for unknown names.
/// "Charcoal Dark" is the stock look (an empty override apart from forcing dark).
pub fn preset(name: &str) -> Option<PaletteOverride> {
    // (dark, bg, panel, header, border, text, text_dim, accent)
    #[allow(clippy::type_complexity)]
    let core: Option<(bool, [u8; 3], [u8; 3], [u8; 3], [u8; 3], [u8; 3], [u8; 3], [u8; 3])> = match name {
        "Dark High Contrast" => {
            Some((true, [0, 0, 0], [10, 10, 10], [32, 32, 32], [140, 140, 140], [255, 255, 255], [205, 205, 205], [255, 210, 0]))
        }
        "Light High Contrast" => {
            Some((false, [255, 255, 255], [245, 245, 245], [232, 232, 232], [110, 110, 110], [0, 0, 0], [55, 55, 55], [0, 90, 180]))
        }
        "Cyberpunk Neon" => {
            Some((true, [10, 10, 18], [18, 18, 30], [28, 28, 46], [70, 55, 105], [230, 240, 255], [135, 145, 175], [0, 255, 240]))
        }
        "GitHub Dark" => {
            Some((true, [13, 17, 23], [22, 27, 34], [33, 38, 45], [48, 54, 61], [230, 237, 243], [139, 148, 158], [31, 111, 235]))
        }
        "GitHub Light" => {
            Some((false, [255, 255, 255], [246, 248, 250], [234, 238, 242], [208, 215, 222], [31, 35, 40], [101, 109, 118], [9, 105, 218]))
        }
        "GitHub Dimmed" => {
            Some((true, [34, 39, 46], [45, 51, 59], [55, 62, 71], [68, 76, 86], [173, 186, 199], [118, 131, 144], [83, 155, 245]))
        }
        "GitHub High Contrast" => {
            Some((true, [1, 4, 9], [13, 17, 23], [33, 38, 45], [110, 118, 129], [240, 246, 252], [190, 198, 208], [64, 158, 255]))
        }
        "One Dark Pro" => {
            Some((true, [33, 37, 43], [40, 44, 52], [50, 56, 66], [63, 70, 82], [171, 178, 191], [122, 130, 143], [97, 175, 239]))
        }
        "Dracula" => {
            Some((true, [33, 34, 44], [40, 42, 54], [68, 71, 90], [98, 114, 164], [248, 248, 242], [155, 160, 180], [189, 147, 249]))
        }
        "Catppuccin Latte" => {
            Some((false, [239, 241, 245], [230, 233, 239], [220, 224, 232], [172, 176, 190], [76, 79, 105], [108, 111, 133], [136, 57, 239]))
        }
        "Catppuccin Frappé" => {
            Some((true, [41, 44, 60], [48, 52, 70], [65, 69, 89], [98, 104, 128], [198, 208, 245], [148, 156, 187], [202, 158, 230]))
        }
        "Catppuccin Macchiato" => {
            Some((true, [30, 32, 48], [36, 39, 58], [54, 58, 79], [91, 96, 120], [202, 211, 245], [147, 154, 183], [198, 160, 246]))
        }
        "Catppuccin Mocha" => {
            Some((true, [24, 24, 37], [30, 30, 46], [49, 50, 68], [88, 91, 112], [205, 214, 244], [147, 153, 178], [203, 166, 247]))
        }
        "Tokyo Night" => {
            Some((true, [22, 22, 30], [26, 27, 38], [41, 46, 66], [59, 66, 97], [169, 177, 214], [120, 124, 153], [122, 162, 247]))
        }
        "Tokyo Night Storm" => {
            Some((true, [31, 35, 53], [36, 40, 59], [48, 52, 70], [65, 72, 104], [169, 177, 214], [120, 124, 153], [122, 162, 247]))
        }
        "Tokyo Night Moon" => {
            Some((true, [30, 32, 48], [34, 36, 54], [47, 52, 70], [68, 74, 100], [200, 211, 245], [130, 139, 184], [130, 170, 255]))
        }
        "Tokyo Night Light" => {
            Some((false, [225, 226, 231], [213, 214, 220], [200, 202, 210], [150, 152, 165], [52, 59, 88], [100, 106, 130], [46, 89, 180]))
        }
        "Night Owl" => {
            Some((true, [1, 22, 39], [5, 30, 52], [13, 42, 66], [60, 90, 120], [214, 222, 235], [99, 119, 153], [130, 170, 255]))
        }
        "Shades of Purple" => {
            Some((true, [35, 33, 66], [45, 43, 85], [58, 55, 105], [95, 90, 160], [255, 255, 255], [165, 160, 210], [250, 214, 73]))
        }
        "SynthWave '84" => {
            Some((true, [30, 27, 44], [38, 35, 53], [52, 45, 74], [110, 80, 140], [240, 238, 250], [150, 140, 180], [255, 126, 219]))
        }
        "Nord" => {
            Some((true, [40, 44, 55], [46, 52, 64], [59, 66, 82], [76, 86, 106], [216, 222, 233], [150, 160, 175], [136, 192, 208]))
        }
        "Ayu Dark" => {
            Some((true, [11, 14, 20], [18, 22, 29], [28, 33, 43], [55, 62, 75], [191, 189, 182], [120, 125, 135], [230, 180, 80]))
        }
        "Ayu Mirage" => {
            Some((true, [26, 30, 40], [31, 36, 48], [42, 48, 62], [70, 78, 95], [204, 202, 195], [135, 140, 150], [255, 204, 102]))
        }
        "Ayu Light" => {
            Some((false, [252, 252, 252], [243, 244, 245], [232, 234, 237], [190, 195, 200], [92, 97, 101], [140, 145, 150], [255, 154, 0]))
        }
        "Premiere Pro Dark" => {
            Some((true, [29, 29, 29], [35, 35, 35], [47, 47, 47], [64, 64, 64], [212, 212, 212], [145, 145, 145], [38, 128, 235]))
        }
        "Premiere Pro Light" => {
            Some((false, [232, 232, 232], [214, 214, 214], [200, 200, 200], [165, 165, 165], [26, 26, 26], [80, 80, 80], [20, 115, 230]))
        }
        "DaVinci Resolve Dark" => {
            Some((true, [28, 28, 30], [40, 40, 46], [50, 50, 56], [66, 66, 74], [200, 200, 200], [142, 142, 150], [232, 120, 46]))
        }
        "DaVinci Resolve Light" => {
            Some((false, [236, 236, 239], [224, 224, 228], [210, 210, 216], [172, 172, 180], [28, 28, 32], [85, 85, 92], [190, 85, 12]))
        }
        "CapCut Dark" => {
            Some((true, [17, 17, 19], [24, 24, 27], [35, 35, 40], [50, 50, 56], [235, 235, 238], [150, 150, 158], [0, 210, 228]))
        }
        "CapCut Light" => {
            Some((false, [246, 246, 248], [255, 255, 255], [238, 238, 242], [212, 212, 218], [20, 20, 24], [92, 92, 100], [0, 140, 160]))
        }
        "Charcoal Dark" => None,
        _ => return None,
    };
    let mut ov = match core {
        Some((dark, bg, panel, header, border, text, text_dim, accent)) => PaletteOverride {
            mode: if dark { "dark" } else { "light" }.into(),
            background: Some(bg),
            panel: Some(panel),
            header: Some(header),
            border: Some(border),
            text: Some(text),
            text_dim: Some(text_dim),
            accent: Some(accent),
            ..Default::default()
        },
        None => PaletteOverride { mode: "dark".into(), ..Default::default() },
    };
    // Signature extras for the flashier themes.
    match name {
        "Cyberpunk Neon" => {
            ov.selection = Some([255, 0, 170]);
            ov.keyframe = Some([255, 0, 170]);
        }
        "Dracula" => {
            ov.selection = Some([255, 121, 198]);
            ov.keyframe = Some([241, 250, 140]);
            ov.waveform = Some([80, 250, 123]);
        }
        "Night Owl" => ov.waveform = Some([127, 219, 202]),
        "Shades of Purple" => ov.selection = Some([255, 98, 220]),
        "SynthWave '84" => {
            ov.selection = Some([114, 241, 184]);
            ov.keyframe = Some([254, 222, 90]);
        }
        "Premiere Pro Dark" | "Premiere Pro Light" => {
            let dark = name.ends_with("Dark");
            ov.selection = Some([153, 153, 255]);
            ov.playhead = Some(if dark { [45, 140, 235] } else { [20, 115, 230] });
            let c = |d: [u8; 3], l: [u8; 3]| Some(if dark { d } else { l });
            ov.clip_video = c([88, 100, 190], [150, 160, 225]);
            ov.clip_audio = c([52, 140, 104], [140, 205, 175]);
            ov.clip_image = c([150, 88, 170], [205, 160, 220]);
            ov.clip_text = c([176, 100, 150], [225, 170, 205]);
            ov.rounding = Some(2);
            ov.clip_rounding = Some(2);
        }
        "DaVinci Resolve Dark" | "DaVinci Resolve Light" => {
            let dark = name.ends_with("Dark");
            ov.selection = Some(if dark { [64, 200, 190] } else { [0, 128, 128] });
            ov.playhead = Some([232, 60, 50]);
            ov.keyframe = Some([255, 170, 40]);
            let c = |d: [u8; 3], l: [u8; 3]| Some(if dark { d } else { l });
            ov.clip_video = c([58, 108, 150], [150, 185, 215]);
            ov.clip_audio = c([48, 120, 98], [140, 205, 185]);
            ov.clip_image = c([110, 90, 150], [190, 175, 220]);
            ov.clip_text = c([160, 112, 56], [225, 195, 140]);
            ov.waveform = c([118, 200, 120], [30, 110, 60]);
            ov.rounding = Some(2);
            ov.clip_rounding = Some(0);
        }
        "CapCut Dark" | "CapCut Light" => {
            let dark = name.ends_with("Dark");
            ov.selection = Some(if dark { [0, 210, 228] } else { [0, 140, 160] });
            ov.playhead = Some(if dark { [255, 255, 255] } else { [30, 30, 34] });
            let c = |d: [u8; 3], l: [u8; 3]| Some(if dark { d } else { l });
            ov.clip_video = c([40, 76, 88], [150, 212, 200]);
            ov.clip_audio = c([34, 84, 120], [165, 185, 240]);
            ov.clip_image = c([84, 70, 140], [190, 178, 230]);
            ov.clip_text = c([150, 108, 40], [235, 205, 140]);
            ov.waveform = c([90, 210, 225], [0, 120, 140]);
            ov.rounding = Some(8);
            ov.clip_rounding = Some(5);
        }
        _ => {}
    }
    ov.preset = name.into();
    Some(ov)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_round_trips_and_falls_through() {
        let ctx = egui::Context::default();
        // unset (the default): falls through to today's system-derived palette exactly.
        let derived = palette_with(&ctx, &PaletteOverride::default());
        let sys = palette(&ctx);
        assert_eq!(derived.bg, sys.bg);
        assert_eq!(derived.accent, sys.accent);

        // custom: only the fields turned on differ; the rest still tracks the (overridden) base.
        let mut ov = PaletteOverride { mode: "custom".into(), ..Default::default() };
        ov.background = Some([10, 20, 30]);
        ov.accent = Some([200, 30, 40]);
        let p = palette_with(&ctx, &ov);
        assert_eq!(p.bg, Color32::from_rgb(10, 20, 30));
        assert_eq!(p.accent, Color32::from_rgb(200, 30, 40));
        assert_eq!(p.panel, Palette::new(ctx.style().visuals.dark_mode, Color32::from_rgb(200, 30, 40)).panel);

        // what Settings::save()/load() actually persists.
        let json = serde_json::to_string(&ov).unwrap();
        let back: PaletteOverride = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ov);
    }

    #[test]
    fn every_preset_resolves_and_round_trips() {
        for name in PRESETS {
            let ov = preset(name).unwrap_or_else(|| panic!("missing preset {name}"));
            assert!(ov.mode == "dark" || ov.mode == "light", "{name}");
            assert_eq!(ov.preset, *name);
            let back: PaletteOverride = serde_json::from_str(&serde_json::to_string(&ov).unwrap()).unwrap();
            assert_eq!(back, ov);
        }
        assert!(preset("Nonexistent").is_none());
        // Charcoal Dark = stock: no colour overrides.
        assert_eq!(preset("Charcoal Dark").unwrap().background, None);
    }

    #[test]
    fn new_themes_have_both_variants_and_readable_text() {
        let c = |a: Color32, b: Color32| contrast([a.r(), a.g(), a.b()], [b.r(), b.g(), b.b()]);
        for fam in ["Premiere Pro", "DaVinci Resolve", "CapCut"] {
            let d = preset(&format!("{fam} Dark")).expect(fam);
            let l = preset(&format!("{fam} Light")).expect(fam);
            assert_eq!((d.mode.as_str(), l.mode.as_str()), ("dark", "light"), "{fam}");
            for ov in [d, l] {
                let p = palette_with(&egui::Context::default(), &ov);
                for bg in [p.bg, p.panel, p.header] {
                    assert!(c(p.text, bg) >= 4.5, "{} text on bg", ov.preset);
                }
                assert!(c(p.text_dim, p.panel) >= 4.5, "{} dim text", ov.preset);
                // clip labels are drawn white or black, whichever reads better
                assert!(c(Color32::WHITE, p.clip_video).max(c(Color32::BLACK, p.clip_video)) >= 4.5, "{}", ov.preset);
            }
        }
    }

    /// "Off" is on screen: an unticked box and a slider's rail stand off the panel in every theme, and the
    /// buttons beside them stay as they were.
    #[test]
    fn an_unticked_box_shows_on_the_panel_of_every_theme() {
        let c = |a: Color32, b: Color32| contrast([a.r(), a.g(), a.b()], [b.r(), b.g(), b.b()]);
        let base = |mode: &str| PaletteOverride { mode: mode.into(), ..Default::default() };
        let presets = PRESETS.iter().map(|n| preset(n).unwrap());
        for ov in [base("dark"), base("light")].into_iter().chain(presets) {
            for cozy in [true, false] {
                let v = visuals(ov.mode != "light", &ov, cozy);
                for w in [&v.widgets.inactive, &v.widgets.hovered] {
                    assert!(c(w.bg_fill, v.panel_fill) >= 2.0, "{} {}: {:?} on {:?}", ov.preset, ov.mode, w.bg_fill, v.panel_fill);
                    assert!(c(w.bg_fill, w.fg_stroke.color) >= 2.0, "{} {}: the tick on it", ov.preset, ov.mode);
                }
                if let Some(h) = ov.header {
                    assert_eq!(v.widgets.inactive.weak_bg_fill, rgb(h), "{}: buttons", ov.preset);
                }
            }
        }
    }

    #[test]
    fn selected_text_reads_in_every_theme() {
        let base = |mode: &str| PaletteOverride { mode: mode.into(), ..Default::default() };
        for ov in [base("dark"), base("light")].into_iter().chain(PRESETS.iter().map(|n| preset(n).unwrap())) {
            let v = visuals(ov.mode != "light", &ov, true);
            let (t, sel, u) = (selected_text(&v), v.selection.bg_fill, v.extreme_bg_color);
            let mix = |s: u8, u: u8| (s as u16 + u as u16 * (255 - sel.a()) as u16 / 255).min(255) as u8;
            let bg = [mix(sel.r(), u.r()), mix(sel.g(), u.g()), mix(sel.b(), u.b())];
            assert!(contrast([t.r(), t.g(), t.b()], bg) >= 4.4, "{} {}: {t:?} on {bg:?}", ov.preset, ov.mode);
        }
    }

    /// A light Mac: "system" follows it, unless the colours are a preset made for one of the two.
    #[cfg(target_os = "macos")]
    #[test]
    fn system_theme_is_followed_unless_a_preset_sets_its_own() {
        use egui::Theme::{Dark, Light};
        for (system, pref, mode, want) in [
            (Light, "system", "", Light), (Dark, "system", "", Dark), (Light, "system", "system", Light), (Light, "system", "custom", Light),
            (Light, "system", "dark", Dark), (Dark, "system", "light", Light), (Light, "dark", "", Dark), (Dark, "light", "dark", Light),
        ] {
            let ctx = egui::Context::default();
            apply(&ctx, pref, &PaletteOverride { mode: mode.into(), ..Default::default() }, "cozy");
            let _ = ctx.run(egui::RawInput { system_theme: Some(system), ..Default::default() }, |_| {});
            assert_eq!(ctx.theme(), want, "{system:?} {pref} {mode}");
        }
    }

    /// The ordered-candidate lookup for both families must find a usable font even when the primary
    /// (Segoe UI / Consolas) file is missing - exercised against a temp dir standing in for
    /// `%WINDIR%\Fonts` with only a fallback name present.
    #[test]
    #[cfg(windows)]
    fn fonts_never_empty_family() {
        let dir = std::env::temp_dir().join(format!("se-fonts-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // primary names (segoeui.ttf / consola.ttf) are absent; only a fallback is present
        std::fs::write(dir.join("arial.ttf"), b"stand-in bytes").unwrap();
        std::fs::write(dir.join("lucon.ttf"), b"stand-in bytes").unwrap();
        assert!(find_font(&dir, &SANS_CANDIDATES).is_some(), "arial.ttf fallback must be found");
        assert!(find_font(&dir, &MONO_CANDIDATES).is_some(), "lucon.ttf fallback must be found");
        // an empty directory finds nothing named - the caller falls through to fontdb_fallback, which
        // this test does not exercise (it depends on the real machine's installed fonts)
        assert!(find_font(&dir, &["definitely-does-not-exist.ttf"]).is_none());
        let mut defs = egui::FontDefinitions::empty();
        add_family(&mut defs, &dir, egui::FontFamily::Proportional, "Segoe UI", &SANS_CANDIDATES);
        add_family(&mut defs, &dir, egui::FontFamily::Monospace, "Consolas", &MONO_CANDIDATES);
        assert!(!defs.families[&egui::FontFamily::Proportional].is_empty(), "Proportional must not be empty");
        assert!(!defs.families[&egui::FontFamily::Monospace].is_empty(), "Monospace must not be empty");
        let _ = std::fs::remove_dir_all(&dir);
        // the icon family always ends in Segoe UI, whether or not an icon font is installed
        assert_eq!(fonts().families[&icons()].last().map(String::as_str), Some("Segoe UI"));
    }

    /// Aero's words are readable: plain, strong and dim text on its panes, on a button at rest, under the pointer,
    /// pressed and selected; text picked in a box too. Strong text once was white on white.
    #[test]
    fn aero_text_reads_on_every_surface() {
        let ctx = egui::Context::default();
        apply_visuals(&ctx, "dark", &preset("GitHub Dark").unwrap(), "aero");
        let v = ctx.style().visuals.clone();
        assert!(!v.dark_mode, "bright, whatever the theme");
        let p = palette_with(&ctx, &preset("GitHub Dark").unwrap());
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        let glass = [Color32::WHITE, Color32::from_rgb(220, 236, 250), p.bg, p.panel, p.header];
        for (name, ink) in [("plain", v.text_color()), ("strong", v.strong_text_color()), ("pane", p.text)] {
            for bg in glass.into_iter().chain([AERO_REST, AERO_HOVER, AERO_SELECT, AERO_BAR]) {
                assert!(contrast(rgb(ink), rgb(bg)) >= 4.5, "{name} on {bg:?}");
            }
        }
        assert!(contrast(rgb(p.text_dim), rgb(p.header)) >= 4.5, "dim");
        for (name, ink) in [("warning", v.warn_fg_color), ("error", v.error_fg_color), ("link", v.hyperlink_color)] {
            assert!(contrast(rgb(ink), rgb(p.header)) >= 4.5, "{name}");
        }
        assert!(contrast(rgb(v.selection.stroke.color), rgb(AERO_SELECT)) >= 4.5, "the picked one of a row of names");
        assert!(contrast(rgb(v.widgets.active.text_color()), rgb(v.widgets.active.weak_bg_fill)) >= 4.5, "pressed");
        apply_visuals(&ctx, "dark", &PaletteOverride::default(), "cozy");
        assert!(!aero());
    }

    /// In Aero a checkbox is a square (a circle is a radio button), and a small button leaves its words some room.
    #[test]
    fn a_checkbox_is_square_and_a_small_button_has_room() {
        let ctx = egui::Context::default();
        ctx.set_fonts(test_fonts());
        apply_visuals(&ctx, "dark", &PaletteOverride::default(), "aero");
        let mut small = egui::Rect::NOTHING;
        let mut on = true;
        let mut out = Default::default();
        for _ in 0..2 {
            out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = ui.checkbox(&mut on, "Bold");
                    small = ui.small_button("Copy").rect;
                });
            });
        }
        let mut rects = Vec::new();
        fn walk(s: &egui::Shape, out: &mut Vec<egui::epaint::RectShape>) {
            match s {
                egui::Shape::Rect(r) => out.push(r.clone()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut rects));
        let square = rects.iter().find(|r| (r.rect.width() - r.rect.height()).abs() < 0.1 && r.rect.width() < 20.0).expect("the box");
        assert_eq!(square.corner_radius, CornerRadius::same(4));
        assert!(rects.iter().any(|r| r.rect.center().distance(small.center()) < 1.0 && r.rect.height() >= small.height() + 2.9), "{small:?} {rects:?}");
        set_aero(false);
    }

    /// Looks can be tried one after the other: none keeps a size of the one before.
    #[test]
    fn a_look_leaves_nothing_behind() {
        let style = |looks: &[&str]| {
            let ctx = egui::Context::default();
            looks.iter().for_each(|l| apply_visuals(&ctx, "dark", &PaletteOverride::default(), l));
            let s = ctx.style();
            (s.spacing.clone(), s.text_styles.clone())
        };
        assert!(style(&["cozy", "aero", "cozy"]) == style(&["cozy"]));
        assert!(style(&["aero", "sharp", "aero"]) == style(&["aero"]));
        assert!(style(&["aero"]) != style(&["cozy"]));
        set_aero(false);
    }
}

// ---- ws:simplicity: the Aero look (Settings ▸ Appearance ▸ Look ▸ Aero) ----
// Glossy, sky-and-glass styling in the spirit of mid-2000s phone and desktop UIs: every button and
// card is a vertical gradient with a glassy shine on its top half and a clear outline, panes sit in
// outlined, softly shaded frames. Flat looks ("cozy", "sharp") never pay for any of it.

#[cfg(not(test))]
static AERO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// tests run side by side on their own threads, each with its own context: one test's look must not
// leak into another's layout
#[cfg(test)]
thread_local! {
    static AERO_T: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True while the Aero look is in effect (set by `apply_visuals`).
pub fn aero() -> bool {
    #[cfg(not(test))]
    return AERO.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    return AERO_T.with(|c| c.get());
}

fn set_aero(on: bool) {
    #[cfg(not(test))]
    AERO.store(on, std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    AERO_T.with(|c| c.set(on));
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// The outline of a rounded rect as a convex polygon (corner arcs of `r`, 4 segments each).
fn rounded_poly(rect: egui::Rect, r: f32) -> Vec<egui::Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let mut pts = Vec::with_capacity(20);
    let corners = [
        (rect.right() - r, rect.bottom() - r, 0.0f32),
        (rect.left() + r, rect.bottom() - r, 90.0),
        (rect.left() + r, rect.top() + r, 180.0),
        (rect.right() - r, rect.top() + r, 270.0),
    ];
    for (cx, cy, a0) in corners {
        for i in 0..=4 {
            let a = (a0 + i as f32 * 22.5).to_radians();
            pts.push(egui::pos2(cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    pts
}

/// A rounded rect filled with a vertical gradient from `top` to `bottom` (a fan mesh: no textures).
pub fn vgradient(p: &egui::Painter, rect: egui::Rect, r: f32, top: Color32, bottom: Color32) {
    if let Some(s) = vgradient_shape(rect, r, top, bottom) {
        p.add(s);
    }
}

/// `vgradient` as a shape, for painters that fill a reserved slot (`Painter::set`).
pub fn vgradient_shape(rect: egui::Rect, r: f32, top: Color32, bottom: Color32) -> Option<egui::Shape> {
    if !rect.is_positive() {
        return None;
    }
    let pts = rounded_poly(rect, r);
    let at = |y: f32| mix(top, bottom, ((y - rect.top()) / rect.height()).clamp(0.0, 1.0));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), at(rect.center().y));
    for q in &pts {
        mesh.colored_vertex(*q, at(q.y));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    Some(egui::Shape::mesh(mesh))
}

/// The Aero "gel" surface: a gradient body in `base`, a glass shine over its top half and a clear
/// outline. `pressed` sinks it (darker top, no shine), the way a real button looks held down.
pub fn gloss(p: &egui::Painter, rect: egui::Rect, r: f32, base: Color32, pressed: bool) {
    p.add(egui::Shape::Vec(gloss_shapes(rect, r, base, pressed)));
}

/// `gloss` as shapes, for painters that fill a reserved slot (`Painter::set`).
pub fn gloss_shapes(rect: egui::Rect, r: f32, base: Color32, pressed: bool) -> Vec<egui::Shape> {
    let mut out = Vec::with_capacity(3);
    let (top, bottom) = if pressed { (darken(base, 0.8), lighten(base, 0.15)) } else { (lighten(base, 0.3), darken(base, 0.88)) };
    out.extend(vgradient_shape(rect, r, top, bottom));
    if !pressed {
        let shine = egui::Rect::from_min_max(rect.min + egui::vec2(1.0, 1.0), egui::pos2(rect.right() - 1.0, rect.center().y));
        let a = (base.a() as f32 / 255.0 * 150.0) as u8;
        out.extend(vgradient_shape(shine, (r - 1.0).max(0.0), Color32::from_white_alpha(a), Color32::from_white_alpha(a / 5)));
    }
    let edge = darken(base, 0.55);
    out.push(egui::Shape::rect_stroke(rect, r, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside));
    out
}

/// A pane or section frame: a soft top-to-bottom wash and a clear rounded outline. No-op unless Aero.
pub fn aero_frame(p: &egui::Painter, rect: egui::Rect, _dark: bool) {
    if !aero() {
        return;
    }
    // frosted glass: near-white at the top fading to a light sky tint, a bright inner rim and a clear edge
    let rect = rect.shrink(2.0);
    vgradient(p, rect, 9.0, Color32::from_rgba_unmultiplied(255, 255, 255, 228), Color32::from_rgba_unmultiplied(228, 240, 253, 214));
    p.rect_stroke(rect.shrink(1.0), 8.0, egui::Stroke::new(1.0, Color32::from_white_alpha(200)), egui::StrokeKind::Inside);
    p.rect_stroke(rect, 9.0, egui::Stroke::new(1.0, Color32::from_rgb(112, 152, 200)), egui::StrokeKind::Inside);
}

/// The glass of a pane whose content reaches its edges: no rounding to paint over. `aero_edge` outlines it after.
pub fn aero_sheet(p: &egui::Painter, rect: egui::Rect) {
    vgradient(p, rect, 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 228), Color32::from_rgba_unmultiplied(228, 240, 253, 214));
}
pub fn aero_edge(p: &egui::Painter, rect: egui::Rect) {
    p.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, Color32::from_rgb(112, 152, 200)), egui::StrokeKind::Inside);
}

fn aero_visuals(dark: bool, ov: &PaletteOverride) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let accent = ov.accent.map(rgb).unwrap_or_else(|| Color32::from_rgb(0x2a, 0x8c, 0xf0));
    let p = Palette::new(dark, accent);
    let r = CornerRadius::same(ov.rounding.unwrap_or(7));
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    // translucent panels so the sky wallpaper glows through; windows and menus stay near-solid glass
    v.panel_fill = if dark { p.panel } else { Color32::from_rgba_unmultiplied(236, 245, 254, 150) };
    v.window_fill = if dark { p.panel } else { Color32::from_rgba_unmultiplied(246, 250, 255, 250) };
    v.extreme_bg_color = if dark { p.bg } else { Color32::WHITE };
    v.faint_bg_color = p.header;
    v.window_stroke = egui::Stroke::new(1.0, p.border);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 22, spread: 0, color: Color32::from_black_alpha(if dark { 140 } else { 60 }) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(if dark { 120 } else { 50 }) };
    let (rest, hover, edge) = if dark {
        (Color32::from_rgb(44, 70, 104), Color32::from_rgb(58, 96, 140), Color32::from_rgb(92, 136, 190))
    } else {
        // exact, otherwise unused values: `aero_post_paint` finds the buttons by these fills
        (AERO_REST, AERO_HOVER, Color32::from_rgb(112, 152, 198))
    };
    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.noninteractive.weak_bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, p.border);
    for w in [&mut v.widgets.inactive, &mut v.widgets.open] {
        w.bg_fill = rest;
        w.weak_bg_fill = rest;
        w.bg_stroke = egui::Stroke::new(1.0, edge);
    }
    v.widgets.hovered.bg_fill = hover;
    v.widgets.hovered.weak_bg_fill = hover;
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, accent);
    v.widgets.hovered.expansion = 1.0;
    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
    v.widgets.active.bg_stroke = egui::Stroke::new(1.5, darken(accent, 0.6));
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.selection.bg_fill = if dark { accent.linear_multiply(0.65) } else { AERO_SELECT };
    v.selection.stroke = egui::Stroke::new(1.5, if dark { accent } else { darken(accent, 0.5) });
    if !dark {
        let ink = Color32::from_rgb(18, 38, 66);
        // pressed, and egui's strong text everywhere: never white, on an accent it reads on
        let strong = Color32::from_rgb(8, 24, 48);
        let rgb3 = |c: Color32| [c.r(), c.g(), c.b()];
        let pressed = (0..20).map(|k| lighten(accent, k as f32 * 0.05)).find(|c| contrast(rgb3(*c), rgb3(strong)) >= 4.5).unwrap_or(accent);
        v.widgets.active.fg_stroke.color = strong;
        v.widgets.active.bg_fill = pressed;
        v.widgets.active.weak_bg_fill = pressed;
        v.widgets.noninteractive.fg_stroke.color = ink;
        v.widgets.inactive.fg_stroke.color = ink;
        v.widgets.hovered.fg_stroke.color = Color32::from_rgb(8, 30, 60);
        v.widgets.open.fg_stroke.color = ink;
    }
    // (as text on glass the bright ones are too pale)
    v.hyperlink_color = if dark { accent } else { accent_ink(accent) };
    if !dark {
        v.warn_fg_color = Color32::from_rgb(168, 66, 0);
        v.error_fg_color = Color32::from_rgb(190, 18, 18);
    }
    v.slider_trailing_fill = true;
    v
}

/// The accent as text: as it is, or in Aero as dark as it takes to read on a bright pane.
pub fn accent_ink(accent: Color32) -> Color32 {
    if !aero() {
        return accent;
    }
    let reads = |c: &Color32| contrast([c.r(), c.g(), c.b()], [208, 226, 246]) >= 4.5;
    (0..20).map(|k| darken(accent, 1.0 - k as f32 * 0.05)).find(reads).unwrap_or(Color32::from_rgb(18, 38, 66))
}

/// A checkbox's side in Aero.
const CHECK: f32 = 16.0;
/// Button fill at rest in Aero (unique: `aero_post_paint` swaps any rect of exactly this fill for gel).
pub const AERO_REST: Color32 = Color32::from_rgb(223, 237, 252);
/// Button fill under the pointer in Aero.
pub const AERO_HOVER: Color32 = Color32::from_rgb(197, 225, 253);
/// Selected-item fill in Aero (selectable labels, toggles).
pub const AERO_SELECT: Color32 = Color32::from_rgb(141, 197, 249);
/// Fill of the bars in Aero (menu bar, status bar, tab bars): swapped for the glossy bar gradient.
pub const AERO_BAR: Color32 = Color32::from_rgb(205, 223, 245);

/// The Frutiger Aero desktop behind everything: a sky gradient into aqua-green, a sun glow, a light
/// swoosh and soft bubbles. Painted first on the background layer, so every panel sits on top of it.
/// A handful of meshes: no textures, nothing animated, no repaint of its own.
pub fn aero_wallpaper(ctx: &egui::Context) {
    if !aero() {
        return;
    }
    let r = ctx.content_rect();
    if !r.is_positive() {
        return;
    }
    let p = ctx.layer_painter(egui::LayerId::background());
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    let mid = r.top() + r.height() * 0.58;
    let top = egui::Rect::from_min_max(r.min, egui::pos2(r.right(), mid));
    let bottom = egui::Rect::from_min_max(egui::pos2(r.left(), mid), r.max);
    vgradient(&p, top, 0.0, c(74, 160, 236), c(204, 236, 255));
    vgradient(&p, bottom, 0.0, c(204, 236, 255), c(108, 202, 160));
    // the sun: a soft glow up and to the right (one fan of three rings, so no edge shows)
    let sun = egui::pos2(r.left() + r.width() * 0.78, r.top() + r.height() * 0.16);
    let mut glow = egui::Mesh::default();
    glow.colored_vertex(sun, Color32::from_white_alpha(130));
    const RAYS: u32 = 48;
    for (rad, a) in [(0.12, 92), (0.26, 36), (0.46, 0)] {
        for i in 0..RAYS {
            let v = egui::Vec2::angled(i as f32 / RAYS as f32 * std::f32::consts::TAU) * r.height() * rad;
            glow.colored_vertex(sun + v, Color32::from_white_alpha(a));
        }
    }
    for i in 0..RAYS {
        let j = (i + 1) % RAYS;
        glow.add_triangle(0, 1 + i, 1 + j);
        for ring in [1, 1 + RAYS] {
            glow.add_triangle(ring + i, ring + j, ring + RAYS + i);
            glow.add_triangle(ring + j, ring + RAYS + i, ring + RAYS + j);
        }
    }
    p.add(egui::Shape::mesh(glow));
    // the swoosh: two glassy ribbons along a gentle wave
    for (k, (amp, y0, thick, a)) in [(0.06f32, 0.70f32, 0.07f32, 70u8), (0.05, 0.78, 0.045, 50)].into_iter().enumerate() {
        let n = 48;
        let mut mesh = egui::Mesh::default();
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let x = r.left() + t * r.width();
            let phase = t * std::f32::consts::TAU * 0.9 + k as f32 * 1.3;
            let y = r.top() + r.height() * (y0 + amp * phase.sin());
            let h = r.height() * thick * (0.55 + 0.45 * (t * std::f32::consts::PI).sin());
            mesh.colored_vertex(egui::pos2(x, y), Color32::from_white_alpha(a));
            mesh.colored_vertex(egui::pos2(x, y + h), Color32::from_white_alpha(0));
            if i > 0 {
                let b = (i as u32) * 2;
                mesh.add_triangle(b - 2, b - 1, b);
                mesh.add_triangle(b - 1, b, b + 1);
            }
        }
        p.add(egui::Shape::mesh(mesh));
    }
    // bubbles: a fixed scatter (golden-ratio steps), each a faint disc, a rim and a highlight
    for i in 0..16 {
        let fx = (i as f32 * 0.618_034 + 0.11).fract();
        let fy = (i as f32 * 0.381_966 + 0.27).fract();
        let rad = 10.0 + ((i * 37) % 46) as f32;
        let at = egui::pos2(r.left() + fx * r.width(), r.top() + fy * r.height());
        p.circle_filled(at, rad, Color32::from_white_alpha(18));
        p.circle_stroke(at, rad, egui::Stroke::new(1.2, Color32::from_white_alpha(70)));
        p.circle_filled(at + egui::vec2(-rad * 0.35, -rad * 0.4), rad * 0.22, Color32::from_white_alpha(90));
    }
}

/// The glossy bar: a white-topped sky gradient, a bright top edge and a crisp bottom line - the
/// glass navigation bar of the first iPhone, in Aero's light blue.
fn bar_shapes(rect: egui::Rect) -> Vec<egui::Shape> {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    let mut out = Vec::with_capacity(5);
    let mid = egui::pos2(rect.right(), rect.center().y);
    out.extend(vgradient_shape(egui::Rect::from_min_max(rect.min, mid), 0.0, c(252, 254, 255), c(222, 236, 252)));
    out.extend(vgradient_shape(egui::Rect::from_min_max(egui::pos2(rect.left(), rect.center().y), rect.max), 0.0, c(204, 224, 248), c(184, 210, 242)));
    out.push(egui::Shape::hline(rect.x_range(), rect.top() + 0.5, egui::Stroke::new(1.0, Color32::WHITE)));
    out.push(egui::Shape::hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0, c(120, 158, 204))));
    out
}

fn gloss_rect(rs: &egui::epaint::RectShape) -> Vec<egui::Shape> {
    let r = rs.corner_radius.nw.max(rs.corner_radius.ne) as f32;
    let mut out = gloss_shapes(rs.rect, r, rs.fill, false);
    if rs.stroke.width > 0.0 && rs.stroke.color.a() > 0 {
        // keep the widget's own outline (hover / focus ring) over the gel
        out.push(egui::Shape::Rect(egui::epaint::RectShape { fill: Color32::TRANSPARENT, ..rs.clone() }));
    }
    out
}

fn gel(shape: &mut egui::Shape, buttons: &[Color32]) {
    match shape {
        egui::Shape::Rect(rs) if rs.brush.is_none() && rs.blur_width == 0.0 => {
            let button = buttons.contains(&rs.fill);
            if button && (rs.rect.width() - rs.rect.height()).abs() < 0.1 && rs.rect.height() <= CHECK + 2.5 {
                // a checkbox: the look's rounding would make a circle of it, which is a radio button
                rs.corner_radius = CornerRadius::same(4);
            } else if button && (13.0..=20.0).contains(&rs.rect.height()) && rs.rect.width() > 20.0 {
                // `small_button`: as high as its text, whose tails would lie on the outline
                rs.rect = rs.rect.expand2(egui::vec2(0.0, 1.5));
            }
            let (w, h) = (rs.rect.width(), rs.rect.height());
            if rs.fill == AERO_BAR {
                *shape = egui::Shape::Vec(bar_shapes(rs.rect));
            } else if button && (8.0..=64.0).contains(&h) && w >= 8.0 {
                *shape = egui::Shape::Vec(gloss_rect(rs));
            }
        }
        egui::Shape::Circle(cs) if buttons.contains(&cs.fill) && cs.radius >= 4.0 => {
            // a slider knob / radio: a gel bead with a highlight
            let (c, r) = (cs.center, cs.radius);
            let edge = egui::Stroke::new(1.0, darken(cs.fill, 0.55));
            *shape = egui::Shape::Vec(vec![
                egui::Shape::circle_filled(c, r, darken(cs.fill, 0.9)),
                egui::Shape::circle_filled(c - egui::vec2(0.0, r * 0.25), r * 0.75, lighten(cs.fill, 0.35)),
                egui::Shape::circle_filled(c - egui::vec2(0.0, r * 0.45), r * 0.4, Color32::from_white_alpha(150)),
                egui::Shape::circle_stroke(c, r, edge),
            ]);
        }
        egui::Shape::Vec(v) => v.iter_mut().for_each(|s| gel(s, buttons)),
        _ => {}
    }
}

/// Runs `aero_post_paint` at the end of every pass, of every window (a popped-out pane's too).
struct Gel;

impl egui::Plugin for Gel {
    fn debug_name(&self) -> &'static str {
        "aero_gel"
    }
    fn on_end_pass(&mut self, ctx: &egui::Context) {
        aero_post_paint(ctx);
    }
}

/// The fill of a strip a pane draws behind its own controls: the panel's, and in Aero nothing, for the pane is
/// one sheet of glass there.
pub fn strip(panel: Color32) -> Color32 {
    if aero() {
        Color32::TRANSPARENT
    } else {
        panel
    }
}

/// Aero's finishing pass, run once at the end of every frame: every plain button-coloured rect painted
/// this frame (buttons, combo boxes, checkboxes, tabs, selected items, slider knobs - egui's own widgets
/// and ours alike) becomes a gel surface, and every bar-coloured rect a glossy bar. A walk over this
/// frame's shapes with a colour compare each: no allocation for the shapes it leaves alone.
fn aero_post_paint(ctx: &egui::Context) {
    if !aero() {
        return;
    }
    let w = ctx.style().visuals.widgets.clone();
    let mut buttons = vec![AERO_REST, AERO_HOVER, AERO_SELECT, w.inactive.weak_bg_fill, w.hovered.weak_bg_fill, w.active.weak_bg_fill, w.active.bg_fill];
    buttons.dedup();
    let mut layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    if !layers.contains(&egui::LayerId::background()) {
        layers.insert(0, egui::LayerId::background());
    }
    ctx.graphics_mut(|g| {
        for l in layers {
            if let Some(list) = g.get_mut(l) {
                let n = list.all_entries().len();
                for i in 0..n {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |cs| gel(&mut cs.shape, &buttons));
                }
            }
        }
    });
}

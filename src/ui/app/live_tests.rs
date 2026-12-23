//! The editor's own frame (`App::update`) run without a window, in the Aero look: what only shows once the parts
//! work together - who gets a key first, what a page leaves behind, what is painted where.

use super::tests::test_app;
use super::*;
use eframe::egui::{vec2, Event, Key, Modifiers, Rect};

pub(super) struct Live {
    pub app: App,
    pub ctx: egui::Context,
    frame: eframe::Frame,
    t: f64,
    pub size: egui::Vec2,
    pub focused: bool,
    out: egui::FullOutput,
}

const NONE: Modifiers = Modifiers::NONE;

impl Live {
    pub fn new(name: &str) -> Self {
        let mut app = test_app(name);
        app.home.open = false;
        app.onboarding = None;
        app.settings.ui_look = "aero".into();
        app.settings.last_seen_version = env!("CARGO_PKG_VERSION").into();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, "light", &Default::default(), "aero");
        app.palette = crate::theme::palette_with(&ctx, &Default::default());
        let mut l = Live { app, ctx, frame: eframe::Frame::_new_kittest(), t: 0.0, size: vec2(1440.0, 900.0), focused: true, out: Default::default() };
        l.rest(4);
        l
    }
    pub fn frame(&mut self, m: Modifiers, events: Vec<Event>) {
        self.t += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.t),
            modifiers: m,
            events,
            focused: self.focused,
            ..Default::default()
        };
        let (app, f) = (&mut self.app, &mut self.frame);
        self.out = self.ctx.run(input, |ctx| eframe::App::update(app, ctx, f));
    }
    pub fn rest(&mut self, n: usize) {
        (0..n).for_each(|_| self.frame(NONE, vec![]));
    }
    pub fn key(&mut self, key: Key, m: Modifiers) {
        for pressed in [true, false] {
            self.frame(m, vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m }]);
        }
    }
    pub fn point(&mut self, p: egui::Pos2) {
        self.frame(NONE, vec![Event::PointerMoved(p)]);
    }
    pub fn click(&mut self, p: egui::Pos2) {
        self.point(p);
        for pressed in [true, false] {
            self.frame(NONE, vec![Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: NONE }]);
        }
        self.rest(2);
    }
    /// Alt held on its own until the Navigator is up.
    fn hold_alt(&mut self) {
        (0..12).for_each(|_| self.frame(Modifiers::ALT, vec![]));
        assert!(self.app.radial.open_at.is_some(), "the Navigator opens");
    }
    /// Every text of the last frame and where it is (cut to what shows of it).
    pub fn texts(&self) -> Vec<(String, Rect)> {
        fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.job.text.clone(), t.visual_bounding_rect().intersect(clip))),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut v = Vec::new();
        self.out.shapes.iter().for_each(|c| walk(&c.shape, c.clip_rect, &mut v));
        v.retain(|(_, r)| r.is_positive());
        v
    }
    pub fn text(&self, s: &str) -> Option<Rect> {
        self.texts().into_iter().find(|t| t.0 == s).map(|t| t.1)
    }
}

/// Alt+Tab with the Navigator held open: the system lets go of Alt for us, and the tile under the pointer
/// (Delete, say) must not run.
#[test]
fn losing_the_window_never_runs_a_navigator_tile() {
    let mut l = Live::new("nav-focus");
    let id = l.app.project.add_text_clip(0.0, 5.0);
    l.app.selection = vec![id];
    l.hold_alt();
    let at = l.text("Delete").expect("a Delete tile").center();
    for p in [at - vec2(9.0, 0.0), at] {
        l.frame(Modifiers::ALT, vec![Event::PointerMoved(p)]);
    }
    l.frame(Modifiers::ALT, vec![]);
    assert_eq!(l.app.radial.hovered, Some(Action::Delete));
    l.focused = false;
    l.frame(NONE, vec![Event::WindowFocused(false)]);
    l.rest(2);
    assert_eq!(l.app.project.all_clips().count(), 1, "the clip is still there");
    assert!(l.app.radial.open_at.is_none());
}

/// Esc puts the Navigator away and does nothing else: full screen, the tool and a selected gap stay.
#[test]
fn esc_in_the_navigator_is_only_its_own() {
    let mut l = Live::new("nav-esc");
    l.app.project.add_text_clip(0.0, 5.0);
    l.app.project.add_text_clip(9.0, 5.0);
    l.app.tools.tool = Tool::Cut;
    l.app.fullscreen = true;
    l.rest(1);
    for held in [NONE, Modifiers::ALT] {
        l.hold_alt();
        l.frame(held, vec![]);
        l.key(Key::Escape, held);
        assert!(l.app.radial.open_at.is_none());
        assert!(l.app.fullscreen, "still full screen");
        assert_eq!(l.app.tools.tool, Tool::Cut);
        l.rest(2);
    }
    l.app.fullscreen = false;
    l.rest(2);
    let ti = l.app.project.tracks.iter().position(|t| t.clips.len() == 2).expect("both on one track");
    l.app.timeline.gap_sel = Some((ti, 5.0, 9.0));
    l.rest(1);
    l.hold_alt();
    l.key(Key::Escape, Modifiers::ALT);
    assert_eq!(l.app.tools.tool, Tool::Cut);
    assert!(l.app.timeline.gap_sel.is_some());
}

/// Hold Alt, read the key on a tile, press it: slow or quick, it is the same shortcut.
#[test]
fn a_key_read_from_the_navigator_works() {
    let mut l = Live::new("nav-keys");
    assert_eq!(l.app.settings.page, "Edit");
    l.hold_alt();
    l.key(Key::Num5, Modifiers::ALT);
    assert_eq!(l.app.settings.page, "Color");
    assert!(l.app.radial.open_at.is_none());
    (0..12).for_each(|_| l.frame(Modifiers::ALT, vec![]));
    assert!(l.app.radial.open_at.is_none(), "the same hold does not open it again");
}

/// While Settings waits for a new shortcut, Alt is the beginning of one.
#[test]
fn the_navigator_waits_while_a_shortcut_is_recorded() {
    let mut l = Live::new("nav-rebind");
    l.app.settings_ui.open = true;
    l.app.settings_ui.rebinding = Some(Action::Split);
    (0..14).for_each(|_| l.frame(Modifiers::ALT, vec![]));
    assert!(l.app.radial.open_at.is_none());
}

/// A zoom set by hand is still there after a visit to another timeline tab, and a tab that fits itself still does.
#[test]
fn a_timeline_tab_keeps_its_zoom() {
    let mut l = Live::new("tab-zoom");
    l.app.project.add_text_clip(0.0, 60.0);
    let seq = l.app.project.new_sequence("A", 1920, 1080, 30.0);
    l.app.project.open_sequence(seq);
    l.app.project.add_text_clip(0.0, 20.0);
    l.app.project.close_sequence();
    l.rest(3);
    l.app.timeline.zoom_by(5.0, None);
    l.rest(1);
    let zoom = l.app.timeline.zoom;
    timeline_tabs::switch(&mut l.app, Some(seq));
    l.rest(3);
    assert!(l.app.timeline.auto_fit);
    timeline_tabs::switch(&mut l.app, None);
    l.rest(3);
    assert_eq!(l.app.timeline.zoom, zoom);
    assert!(!l.app.timeline.auto_fit);
    timeline_tabs::switch(&mut l.app, Some(seq));
    l.rest(3);
    assert!(l.app.timeline.auto_fit, "that one was never zoomed");
}

/// Alt+wheel is the track's height to the end: what egui still has of the turn after Alt is let go does not zoom.
#[test]
fn the_rest_of_an_alt_wheel_never_zooms() {
    let mut l = Live::new("alt-wheel");
    l.app.project.add_text_clip(0.0, 60.0);
    l.rest(3);
    l.point(l.app.timeline.lanes_rect.left_top() + vec2(200.0, 20.0));
    let zoom = l.app.timeline.zoom;
    let turn = |m| Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: m };
    for _ in 0..3 {
        l.t -= 0.034;
        l.frame(Modifiers::ALT, vec![turn(Modifiers::ALT)]);
    }
    for _ in 0..20 {
        l.t -= 0.034;
        l.rest(1);
    }
    assert_eq!((l.app.timeline.zoom, l.app.timeline.auto_fit), (zoom, true));
    // and the next plain turn is a zoom again
    l.frame(NONE, vec![turn(NONE)]);
    l.rest(3);
    assert!(l.app.timeline.zoom > zoom);
}

/// The page bar's More menu shows the keys the pages really have, hidden ones counted.
#[test]
fn the_more_pages_menu_shows_the_real_keys() {
    let mut l = Live::new("more-keys");
    l.app.settings.hidden_pages = vec!["Media".into()];
    crate::ui::set_always_show(true);
    l.size = vec2(900.0, 700.0);
    l.rest(3);
    let more = l.texts().into_iter().find(|t| t.0.starts_with("More") && t.1.top() < 40.0).expect("a More button at 900 pt").1;
    l.click(more.center());
    let texts = l.texts();
    let folded: Vec<_> = l.app.settings.pages.iter().enumerate().skip(3).filter_map(|(i, p)| Some((i, texts.iter().find(|t| t.0 == *p && t.1.top() > 30.0)?.1))).collect();
    assert!(!folded.is_empty(), "{texts:?}");
    for (i, row) in folded {
        let key = l.app.hotkeys.text(layout_ctl::PAGE_ACTIONS[i]);
        assert!(key.is_empty() || texts.iter().any(|t| t.0 == key && (t.1.center().y - row.center().y).abs() < 4.0), "{key} beside {}: {texts:?}", l.app.settings.pages[i]);
    }
    crate::ui::set_always_show(false);
}

/// Add Marker on Clip is on the clip or nowhere: never a marker on the ruler instead.
#[test]
fn add_marker_on_clip_never_marks_the_ruler() {
    let mut l = Live::new("clip-marker");
    let id = l.app.project.add_text_clip(10.0, 5.0);
    l.app.selection = vec![id];
    l.app.playhead = 0.0;
    l.app.act(Action::AddClipMarker);
    assert_eq!((l.app.project.markers.len(), l.app.project.clip(id).unwrap().markers.len()), (0, 0));
    assert!(l.app.undo.is_empty());
    l.app.playhead = 12.0;
    l.app.act(Action::AddClipMarker);
    assert_eq!((l.app.project.markers.len(), l.app.project.clip(id).unwrap().markers.len()), (0, 1));
}

/// The Audio page shows the sounds, and gives the Library and the Gallery back as they were.
#[test]
fn the_audio_page_leaves_no_filter_behind() {
    use crate::ui::gallery::GalleryTab;
    let mut l = Live::new("audio-page");
    let (kind, tab) = (l.app.library.kind_filter, l.app.gallery.tab);
    let go = |l: &mut Live, p: &str| {
        assert!(layout_ctl::switch_page(&mut l.app, p));
        l.rest(2);
    };
    go(&mut l, "Audio");
    assert_eq!((l.app.library.kind_filter, l.app.gallery.tab), (2, GalleryTab::Sounds));
    go(&mut l, "Edit");
    assert_eq!((l.app.library.kind_filter, l.app.gallery.tab), (kind, tab));
    // by way of Animate, which has a tab of its own too
    go(&mut l, "Audio");
    go(&mut l, "Animate");
    go(&mut l, "Edit");
    assert_eq!((l.app.library.kind_filter, l.app.gallery.tab), (kind, tab));
    // what the user picks there is the user's
    go(&mut l, "Audio");
    (l.app.library.kind_filter, l.app.gallery.tab) = (3, GalleryTab::Looks);
    go(&mut l, "Color");
    assert_eq!((l.app.library.kind_filter, l.app.gallery.tab), (3, GalleryTab::Looks));
}

/// The assistant bubble folds away and comes back, offers a title no silences to cut, keeps out of the way of the
/// Assistant pane, and never loses what was typed.
#[test]
fn the_assistant_bubble_can_be_put_away() {
    let mut l = Live::new("bubble");
    let id = l.app.project.add_text_clip(0.0, 5.0);
    l.app.selection = vec![id];
    l.rest(3);
    assert!(l.text("Make it punchier").is_some() && l.text("Cut the silences").is_none());
    let ask = l.text("Ask").expect("the bubble");
    l.click(ask.center() + vec2(50.0, 0.0));
    assert!(l.app.settings.assistant_bubble_small && l.text("Make it punchier").is_none());
    let pill = l.text("Ask").expect("the small button");
    l.click(pill.center());
    assert!(!l.app.settings.assistant_bubble_small && l.text("Make it punchier").is_some());
    let page = l.app.layout.clone();
    l.app.surface(Pane::Assistant);
    l.rest(3);
    assert!(l.text("Make it punchier").is_none(), "the pane is there to ask in");
    l.app.layout = page;
    l.rest(3);
    // a request it cannot take stays in the box
    let text = egui::Id::new("assistant_bubble_text");
    l.ctx.data_mut(|d| d.insert_temp(text, "Trim the start".to_string()));
    assistant_ctl::BUSY.set(true);
    l.rest(1);
    let ask = l.text("Ask").unwrap();
    l.click(ask.center());
    assert_eq!(l.ctx.data(|d| d.get_temp::<String>(text)).as_deref(), Some("Trim the start"));
    assert!(l.app.toasts.iter().any(|t| t.msg.contains("still working")));
    assistant_ctl::BUSY.set(false);
}

/// Right after a page opens, a panel is brought up or the window gets smaller, the tab in front is whole: never
/// half under its bar's little arrow.
#[test]
fn the_front_tab_is_never_cut_off() {
    let mut l = Live::new("front-tab");
    let whole = |l: &Live, name: &str, w: f32| {
        let texts: Vec<_> = l.texts().into_iter().filter(|t| t.0 == name && t.1.height() > 8.0).collect();
        assert!(texts.iter().any(|t| t.1.width() >= w), "{name} at {}: {texts:?}", l.size.x);
    };
    let width = |l: &Live, name: &str| {
        let font = egui::TextStyle::Button.resolve(&l.ctx.style());
        l.ctx.fonts_mut(|f| f.layout_no_wrap(name.into(), font, egui::Color32::WHITE).size().x) - 3.0
    };
    for size in [vec2(1512.0, 945.0), vec2(1280.0, 800.0)] {
        l.size = size;
        layout_ctl::switch_page(&mut l.app, "Audio");
        l.app.surface(Pane::Presets);
        l.rest(5);
        whole(&l, "Gallery", width(&l, "Gallery"));
        layout_ctl::switch_page(&mut l.app, "Edit");
        l.app.surface(Pane::Performance);
        l.rest(5);
        whole(&l, "Performance", width(&l, "Performance"));
    }
}

/// Voiceover with no input picked says so where it is looked at, and the button leads to the list.
#[test]
fn a_voiceover_without_an_input_says_what_to_do() {
    let mut l = Live::new("vo-input");
    l.app.audio_inputs = Some(vec![("Desk Mic".into(), false), ("Headset".into(), false)]);
    layout_ctl::switch_page(&mut l.app, "Audio");
    l.app.surface(Pane::Voiceover);
    l.rest(5);
    assert!(l.text("Choose…").is_some());
    let says = l.text("Pick an input below").expect("in words, no hovering");
    let head = l.text("Options").unwrap();
    l.click(head.center());
    l.rest(12);
    assert!(l.text("Choose…").is_none(), "folded by hand");
    l.click(says.center() - vec2(0.0, 40.0));
    l.rest(12);
    assert!(l.text("Choose…").is_some(), "the button opens it");
    assert!(l.app.voice_rec.is_none());
}

/// The filter of Window ▸ More panels is typed for one opening: the next one lists every panel again.
#[test]
fn the_more_panels_filter_is_not_kept() {
    let mut l = Live::new("more-panels");
    let open = |l: &mut Live| {
        let menu = l.texts().into_iter().find(|t| t.0 == "Window" && t.1.top() < 40.0).unwrap().1;
        l.click(menu.center());
        let more = l.text("More panels").expect("the row").center();
        l.point(more);
        l.rest(10);
        l.click(more);
        l.rest(3);
    };
    open(&mut l);
    assert!(l.text("Moodboard").is_some());
    l.frame(NONE, vec![Event::Text("mark".into())]);
    l.rest(2);
    let row = l.text("Markers").expect("it matches");
    assert!(l.text("Moodboard").is_none());
    l.click(row.center());
    l.rest(4);
    if l.text("More panels").is_some() {
        l.key(Key::Escape, NONE);
        l.click(l.app.timeline.lanes_rect.center());
    }
    assert!(l.app.layout.is_visible(Pane::Markers) && l.text("More panels").is_none());
    open(&mut l);
    assert!(l.text("Moodboard").is_some());
}

/// At 1280 x 800 the narrow panes keep their controls whole: a title's Import font and Italic, Voiceover's Stereo.
#[test]
fn nothing_is_cut_off_in_the_narrow_panes() {
    let mut l = Live::new("narrow");
    l.size = vec2(1280.0, 800.0);
    let id = l.app.project.add_text_clip(0.0, 5.0);
    l.app.selection = vec![id];
    let whole = |l: &Live, name: &str| {
        let font = egui::TextStyle::Button.resolve(&l.ctx.style());
        let w = l.ctx.fonts_mut(|f| f.layout_no_wrap(name.into(), font, egui::Color32::WHITE).size().x);
        let texts: Vec<_> = l.texts().into_iter().filter(|t| t.0 == name).map(|t| t.1).collect();
        assert!(texts.iter().any(|r| r.width() > w - 3.0), "{name}: {texts:?} of {w}");
    };
    l.rest(5);
    whole(&l, "Import font…");
    whole(&l, "Italic");
    layout_ctl::switch_page(&mut l.app, "Audio");
    l.app.surface(Pane::Voiceover);
    l.rest(5);
    whole(&l, "Stereo");
}

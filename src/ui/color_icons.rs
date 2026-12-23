//! ---- ws:simplicity (changes 179, 213) ----
//! Full-colour icons that look like the real thing: a manila folder, a strip of film, a photo, a music
//! note, a page. Painted from a handful of shapes (no image files, no textures), so they scale to any
//! size and cost nothing while playing. Used where a kind of file is shown (the Library) and wherever a
//! "Folder" glyph stands for a folder.

use crate::theme::vgradient;
use crate::ui::tools::Glyph;
use eframe::egui::{self, pos2, vec2, Color32, Rect, Stroke, StrokeKind};

/// The kinds that have a colour icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Video,
    Audio,
    Image,
    Other,
}

impl Kind {
    /// The colour icon standing for a monochrome glyph, if there is one.
    pub fn for_glyph(g: Glyph) -> Option<Kind> {
        Some(match g {
            Glyph::Folder => Kind::Folder,
            Glyph::FilmStrip => Kind::Video,
            Glyph::SpeakerOn => Kind::Audio,
            Glyph::Camera => Kind::Image,
            Glyph::Layers => Kind::Other,
            _ => return None,
        })
    }
}

/// Paint `kind` as large as fits in `rect`, centred, keeping its own proportions.
pub fn paint(p: &egui::Painter, rect: Rect, kind: Kind) {
    let s = rect.width().min(rect.height() * 1.25);
    let r = Rect::from_center_size(rect.center(), vec2(s, s * 0.8));
    let line = |c: Color32| Stroke::new((s / 24.0).clamp(0.75, 1.5), c);
    match kind {
        Kind::Folder => {
            // manila: a back with a tab, a front flap a shade lighter, a dark edge
            let back = Color32::from_rgb(226, 178, 72);
            let front_top = Color32::from_rgb(252, 222, 128);
            let front_bot = Color32::from_rgb(236, 190, 84);
            let edge = Color32::from_rgb(170, 120, 30);
            let tab = Rect::from_min_size(r.min, vec2(r.width() * 0.42, r.height() * 0.2));
            p.rect_filled(tab, s * 0.06, back);
            let body = Rect::from_min_max(pos2(r.left(), r.top() + r.height() * 0.12), r.max);
            p.rect_filled(body, s * 0.07, back);
            p.rect_stroke(body, s * 0.07, line(edge), StrokeKind::Inside);
            let front = Rect::from_min_max(pos2(r.left(), r.top() + r.height() * 0.3), r.max);
            vgradient(p, front, s * 0.07, front_top, front_bot);
            p.rect_stroke(front, s * 0.07, line(edge), StrokeKind::Inside);
        }
        Kind::Video => {
            // a strip of film: dark body, sprocket holes, a blue frame in the middle
            let body = Color32::from_rgb(40, 44, 56);
            p.rect_filled(r, s * 0.06, body);
            let hole = Color32::from_rgb(230, 232, 240);
            let n = 5;
            let hw = r.width() / (n as f32 * 2.0);
            for row in [r.top() + r.height() * 0.06, r.bottom() - r.height() * 0.06 - hw * 0.8] {
                for i in 0..n {
                    let x = r.left() + hw * 0.5 + i as f32 * hw * 2.0;
                    p.rect_filled(Rect::from_min_size(pos2(x, row), vec2(hw, hw * 0.8)), 1.0, hole);
                }
            }
            let frame = Rect::from_min_max(pos2(r.left() + r.width() * 0.12, r.top() + r.height() * 0.26), pos2(r.right() - r.width() * 0.12, r.bottom() - r.height() * 0.26));
            vgradient(p, frame, 2.0, Color32::from_rgb(120, 190, 255), Color32::from_rgb(30, 100, 210));
        }
        Kind::Audio => {
            // a green rounded tile with a white music note
            vgradient(p, r, s * 0.14, Color32::from_rgb(110, 220, 120), Color32::from_rgb(30, 150, 60));
            p.rect_stroke(r, s * 0.14, line(Color32::from_rgb(20, 110, 40)), StrokeKind::Inside);
            let w = Color32::WHITE;
            let c = r.center();
            let head = pos2(c.x - s * 0.1, c.y + s * 0.16);
            p.circle_filled(head, s * 0.1, w);
            let stem_x = head.x + s * 0.09;
            p.line_segment([pos2(stem_x, head.y), pos2(stem_x, c.y - s * 0.24)], Stroke::new(s * 0.05, w));
            p.line_segment([pos2(stem_x, c.y - s * 0.24), pos2(stem_x + s * 0.16, c.y - s * 0.14)], Stroke::new(s * 0.06, w));
        }
        Kind::Image => {
            // a photo: white border, sky, sun and a green hill
            p.rect_filled(r, s * 0.05, Color32::WHITE);
            p.rect_stroke(r, s * 0.05, line(Color32::from_rgb(150, 160, 175)), StrokeKind::Inside);
            let pic = r.shrink(s * 0.07);
            vgradient(p, pic, 1.0, Color32::from_rgb(110, 180, 255), Color32::from_rgb(200, 230, 255));
            p.circle_filled(pos2(pic.right() - pic.width() * 0.25, pic.top() + pic.height() * 0.3), s * 0.08, Color32::from_rgb(255, 210, 60));
            let hill = vec![
                pos2(pic.left(), pic.bottom()),
                pos2(pic.left() + pic.width() * 0.35, pic.top() + pic.height() * 0.45),
                pos2(pic.left() + pic.width() * 0.6, pic.top() + pic.height() * 0.7),
                pos2(pic.right(), pic.top() + pic.height() * 0.5),
                pos2(pic.right(), pic.bottom()),
            ];
            p.add(egui::Shape::convex_polygon(hill, Color32::from_rgb(70, 170, 80), Stroke::NONE));
        }
        Kind::Other => {
            // a page with a folded corner
            let page = Rect::from_center_size(r.center(), vec2(s * 0.62, s * 0.8));
            p.rect_filled(page, s * 0.04, Color32::from_rgb(250, 250, 252));
            p.rect_stroke(page, s * 0.04, line(Color32::from_rgb(140, 150, 165)), StrokeKind::Inside);
            let f = s * 0.16;
            let tr = page.right_top();
            p.add(egui::Shape::convex_polygon(
                vec![tr - vec2(f, 0.0), tr + vec2(0.0, f), tr - vec2(f, -f)],
                Color32::from_rgb(210, 215, 225),
                Stroke::NONE,
            ));
            for i in 0..3 {
                let y = page.top() + page.height() * (0.45 + i as f32 * 0.15);
                p.line_segment([pos2(page.left() + s * 0.1, y), pos2(page.right() - s * 0.1, y)], line(Color32::from_rgb(170, 178, 190)));
            }
        }
    }
}

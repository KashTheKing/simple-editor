//! ---- ws:simplicity (changes 51, 52, 56, 57) ----
//! One quiet row along the bottom of the editor: what is selected, the active tool, snapping, and
//! whether it is playing - the answers to "what's selected, what will this do" in plain words. Each part
//! that can do something is a button (the tool part goes back to Selection, snap toggles snapping).
//! Drawn from state the app already has: no timers, no repaint of its own.

use crate::hotkeys::Action;
use crate::model::Project;
use crate::ui::tools::Tool;
use eframe::egui;

/// Height of the row, in points.
pub const HEIGHT: f32 = 26.0;

/// What the row shows (gathered by the app each frame).
pub struct Info<'a> {
    pub project: &'a Project,
    pub selection: &'a [crate::model::Id],
    pub transitions: usize,
    pub gap: Option<(usize, f64, f64)>,
    pub tool: Tool,
    pub snap: bool,
    pub playing: bool,
    /// Holding Alt opens the Navigator (Settings ▸ General), so the row says so.
    pub navigator: bool,
}

/// "2 clips · 0:41 · V1, A1", "Gap · 0:03 on V1", "In→Out · 0:12" or "Nothing selected".
pub fn summary(i: &Info) -> String {
    let p = i.project;
    if !i.selection.is_empty() {
        let mut span: Option<(f64, f64)> = None;
        let mut tracks: Vec<usize> = Vec::new();
        for (ti, c) in p.all_clips().filter(|(_, c)| i.selection.contains(&c.id)) {
            span = Some(span.map_or((c.start, c.end()), |(a, b)| (a.min(c.start), b.max(c.end()))));
            if !tracks.contains(&ti) {
                tracks.push(ti);
            }
        }
        tracks.sort_unstable();
        let n = i.selection.len();
        let what = if n == 1 { "1 clip".to_string() } else { format!("{n} clips") };
        let names: Vec<&str> = tracks.iter().filter_map(|&t| p.tracks.get(t).map(|t| t.name.as_str())).take(4).collect();
        let len = span.map(|(a, b)| crate::ui::length_text(b - a)).unwrap_or_default();
        return [what, len, names.join(", ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    }
    if i.transitions > 0 {
        return if i.transitions == 1 { "1 transition".into() } else { format!("{} transitions", i.transitions) };
    }
    if let Some((t, a, b)) = i.gap {
        let name = p.tracks.get(t).map_or("", |t| t.name.as_str());
        return format!("Gap · {} on {name} · Delete closes it", crate::ui::length_text(b - a));
    }
    if let (Some(a), Some(b)) = (p.in_point, p.out_point) {
        if b > a {
            return format!("Nothing selected · In→Out {}", crate::ui::length_text(b - a));
        }
    }
    "Nothing selected".into()
}

/// The active tool in plain words.
pub fn tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Select => "Select",
        Tool::Cut => "Razor",
        Tool::Ripple => "Ripple Edit",
        Tool::Rolling => "Rolling Edit",
        Tool::Slip => "Slip",
        Tool::Slide => "Slide",
        Tool::Hand => "Hand",
        Tool::Zoom => "Zoom",
        Tool::Text => "Text",
        Tool::Draw => "Draw",
        Tool::Pen => "Pen",
        Tool::Marker => "Marker",
        Tool::Stretch => "Rate Stretch",
        Tool::Spacer => "Spacer",
        _ => "Tool",
    }
}

/// Draw the row. Returns the Actions its buttons ask for, and whether the tool part was clicked
/// (back to Selection).
pub fn show(ui: &mut egui::Ui, i: &Info) -> (Vec<Action>, bool) {
    let mut acts = Vec::new();
    let mut to_select = false;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(egui::RichText::new(summary(i)).small());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let play = if i.playing { "▶ Playing" } else { "Paused" };
            ui.label(egui::RichText::new(play).small().weak());
            ui.separator();
            if i.navigator {
                ui.label(egui::RichText::new(crate::hotkeys::words("Hold Alt: Navigator")).small().weak())
                    .on_hover_text(crate::hotkeys::words("Hold Alt on its own to see every page, panel and everyday job at once, with a search box"));
                ui.separator();
            }
            let snap = if i.snap { "Snap on" } else { "Snap off" };
            if ui.small_button(snap).on_hover_text("Clips stick to edges, markers and the playhead. Click to switch.").clicked() {
                acts.push(Action::ToggleSnap);
            }
            let tip = if i.tool == Tool::Select { "The tool your mouse uses on the timeline" } else { "Click to go back to Select" };
            if ui.small_button(tool_name(i.tool)).on_hover_text(tip).clicked() && i.tool != Tool::Select {
                to_select = true;
            }
        });
    });
    (acts, to_select)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_in_plain_words() {
        let p = Project::default();
        let mut i = Info { project: &p, selection: &[], transitions: 0, gap: None, tool: Tool::Select, snap: true, playing: false, navigator: true };
        assert_eq!(summary(&i), "Nothing selected");
        i.transitions = 2;
        assert_eq!(summary(&i), "2 transitions");
        assert_eq!(tool_name(Tool::Cut), "Razor");
    }

    /// The row asks for no repaint of its own: an idle editor stays idle with it on screen.
    #[test]
    fn assert_no_idle_repaint_status_bar() {
        let ctx = egui::Context::default();
        let p = Project::default();
        let i = Info { project: &p, selection: &[], transitions: 0, gap: None, tool: Tool::Select, snap: true, playing: false, navigator: true };
        for _ in 0..3 {
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    show(ui, &i);
                });
            });
            let _ = out;
        }
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show(ui, &i);
            });
        });
        let delay = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX);
        assert!(delay > std::time::Duration::from_secs(1), "the status bar asked for a repaint: {delay:?}");
    }
}

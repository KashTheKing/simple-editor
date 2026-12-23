//! ---- ws:panels-multiscreen ----
//! The Voiceover pane (was the Voiceover window of `capture_ui`): input device and channels, a live level
//! meter, Record / Stop, "Punch in at the playhead" (playback rolls from the playhead while recording, so
//! the take lands under what you hear), Retake, and the takes already on the timeline (every clip of a
//! `voice-*.wav` recording): click a take's time to seek to it, the cross deletes its clips.
//!
//! App-free like the other pane bodies: it returns what was asked for and `ui::app::voiceover_pane` does it.

use crate::engine::capture::VoiceoverOptions;
use crate::model::{Id, Project};
use crate::settings::Settings;
use crate::theme::Palette;
use crate::ui::capture_ui::{self, CaptureUi};
use eframe::egui;
use std::path::Path;

/// One take on the timeline: a voiceover recording's clip.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub clip: Id,
    pub file: String,
    pub at: f64,
    pub duration: f64,
}

/// What the pane asked for this frame.
#[derive(Default)]
pub struct VoResponse {
    /// Start a take with these options (Record or Retake).
    pub start: Option<VoiceoverOptions>,
    pub stop: bool,
    /// Throw the last take away first (Retake).
    pub retake: bool,
    pub seek: Option<f64>,
    /// Delete this take's clip.
    pub delete: Option<Id>,
}

/// A voiceover recording's file name: what `capture_ui::voice_options` writes (`voice-<time>.wav`).
pub fn is_take_file(path: &str) -> bool {
    let name = crate::paths::of(path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.starts_with("voice-") && name.ends_with(".wav")
}

/// The takes on the timeline, in time order: every audio clip of a voiceover recording.
pub fn takes(project: &Project) -> Vec<Take> {
    let mut out: Vec<Take> = project
        .all_clips()
        .filter_map(|(_, c)| {
            let a = project.asset(c.asset)?;
            (is_take_file(&a.path) && !a.has_video()).then(|| Take {
                clip: c.id,
                file: a.name(),
                at: c.start,
                duration: c.duration,
            })
        })
        .collect();
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    out
}

/// Peak level 0..1 of the last ~50 ms written to a recording 16-bit PCM WAV (ffmpeg writes it as it
/// records). Reads ~10 KB off the end of the file; `None` while it is too short or unreadable.
pub fn wav_tail_peak(path: &Path) -> Option<f32> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 9600; // 50 ms of 48 kHz stereo s16
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len < 44 + 64 {
        return None;
    }
    let from = (len - TAIL.min(len - 44)) & !1; // sample-aligned: the header is an even number of bytes
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity(TAIL as usize);
    f.take(TAIL).read_to_end(&mut buf).ok()?;
    let peak = buf.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max()?;
    Some(peak as f32 / 32768.0)
}

/// The pane. `devices` = the dshow inputs (`App::audio_inputs`, probed once), `recording` = a take is
/// running.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    st: &mut CaptureUi,
    settings: &mut Settings,
    devices: &[(String, bool)],
    recording: bool,
    playhead: f64,
    takes: &[Take],
    palette: &Palette,
) -> VoResponse {
    let mut r = VoResponse::default();
    // ---- ws:simplicity (changes 122, 195, 199): one big Record button; the input options fold away;
    // after a take a short "Keep / Again" card replaces the old always-there Retake button ----
    let now = ui.input(|i| i.time);
    let was_id = ui.id().with("vo_was_recording");
    let card_id = ui.id().with("vo_take_card");
    let was = ui.data(|d| d.get_temp::<bool>(was_id)).unwrap_or(false);
    if was && !recording {
        ui.data_mut(|d| d.insert_temp(card_id, now));
    }
    ui.data_mut(|d| d.insert_temp(was_id, recording));
    let can = !settings.voice_device.is_empty();
    let mut open_options = false;
    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(56.0, 56.0), egui::Sense::click());
        let p = ui.painter();
        let red = egui::Color32::from_rgb(220, 50, 50);
        let base = match can || recording {
            true => red,
            false if crate::theme::aero() => crate::theme::lighten_pub(red, 0.55),
            false => red.gamma_multiply(0.4),
        };
        if crate::theme::aero() {
            crate::theme::gloss(p, rect, 28.0, base, resp.is_pointer_button_down_on());
        } else {
            p.circle_filled(rect.center(), 28.0, base);
        }
        if recording {
            p.rect_filled(egui::Rect::from_center_size(rect.center(), egui::vec2(18.0, 18.0)), 3.0, egui::Color32::WHITE);
        } else {
            p.circle_filled(rect.center(), 10.0, egui::Color32::WHITE);
        }
        let tip = match (recording, can) {
            (true, _) => "Stop recording",
            (false, true) => "Record a voiceover from the playhead",
            (false, false) => "Pick an input below first",
        };
        if resp.on_hover_text(tip).clicked() {
            if !recording && !can {
                // the only input there is needs no picking; of several, the list is where to go
                match devices {
                    [(only, _)] => settings.voice_device = only.clone(),
                    _ => open_options = true,
                }
            }
            if recording {
                r.stop = true;
            } else if !settings.voice_device.is_empty() {
                r.start = Some(capture_ui::voice_options(settings));
                settings.save();
                ui.data_mut(|d| d.remove::<f64>(card_id));
            }
        }
        ui.add_space(4.0);
        if recording {
            ui.colored_label(ui.visuals().error_fg_color, format!("Recording  {}", capture_ui::clock(st.elapsed)));
        } else if !can {
            ui.colored_label(ui.visuals().warn_fg_color, "Pick an input below");
        } else {
            ui.weak(format!("Starts at {}", crate::ui::duration_text(playhead)));
        }
    });
    capture_ui::meter(ui, if recording { st.level } else { 0.0 }, palette);
    // the take card: 4 seconds, then gone (doing nothing keeps the take)
    if let Some(at) = ui.data(|d| d.get_temp::<f64>(card_id)).filter(|_| !recording && st.last_take.is_some()) {
        let left = 4.0 - (now - at);
        if left > 0.0 {
            // (`takes` goes by place on the timeline: the newest is found by its file, which arrives a moment later)
            let file = st.last_take.as_ref().and_then(|(_, p)| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let new = takes.iter().enumerate().find(|(_, t)| Some(&t.file) == file.as_ref());
            let title = new.map_or("New take".to_string(), |(i, _)| format!("Take {}", i + 1));
            let len = crate::ui::duration_text(new.map_or(st.elapsed, |(_, t)| t.duration));
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{title} · {len}")).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(can, egui::Button::new("Again")).on_hover_text("Record this take over").clicked() {
                            r.retake = true;
                            r.start = Some(capture_ui::voice_options(settings));
                            ui.data_mut(|d| d.remove::<f64>(card_id));
                        }
                        if ui.button("Keep").clicked() {
                            ui.data_mut(|d| d.remove::<f64>(card_id));
                        }
                    });
                });
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
        } else {
            ui.data_mut(|d| d.remove::<f64>(card_id));
        }
    }
    ui.add_enabled_ui(!recording, |ui| {
        egui::CollapsingHeader::new("Options").id_salt("vo_opts_fold").default_open(!can).open(open_options.then_some(true)).show(ui, |ui| {
            egui::Grid::new("vo_opts").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Input");
                let opts: Vec<(&str, &str)> = devices.iter().map(|(n, _)| (n.as_str(), n.as_str())).collect();
                // (as wide as the pane allows: a wider one would push everything below past the edge too)
                let w = ui.available_width().min(190.0);
                ui.vertical(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    crate::ui::combo_hint(ui, "vo_dev", &mut settings.voice_device, &opts, Some(w), "Choose…");
                });
                ui.end_row();
                ui.label("Channels");
                // (a narrow pane puts Stereo under Mono: past the edge it would widen everything below too)
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut settings.voice_channels, 1, "Mono");
                        ui.selectable_value(&mut settings.voice_channels, 2, "Stereo");
                    });
                });
                ui.end_row();
            });
            ui.checkbox(&mut st.from_playhead, "Play along while recording")
                .on_hover_text("Playback rolls from the playhead while you record, and the take lands where you started");
        });
    });
    ui.separator();
    if takes.is_empty() {
        ui.weak("No takes yet");
        return r;
    }
    // aligned rows: [time][name, truncates][length][×]
    egui::ScrollArea::vertical().id_salt("vo_takes").auto_shrink([false, true]).show(ui, |ui| {
        for t in takes {
            ui.horizontal(|ui| {
                if ui.add_sized([64.0, 18.0], egui::Button::new(crate::ui::duration_text(t.at))).clicked() {
                    r.seek = Some(t.at);
                }
                let right = 64.0 + 26.0;
                let w = (ui.available_width() - right).max(40.0);
                ui.add_sized([w, 18.0], egui::Label::new(&t.file).truncate());
                ui.add_sized([64.0, 18.0], egui::Label::new(crate::ui::duration_text(t.duration)));
                if ui.small_button("×").on_hover_text("Delete this take").clicked() {
                    r.delete = Some(t.clip);
                }
            });
        }
    });
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_files_are_the_recorder_names() {
        assert!(is_take_file(r"C:\Videos\voice-20261117-101500.wav"));
        assert!(is_take_file("VOICE-1.WAV"));
        assert!(!is_take_file(r"C:\Videos\screen-1.mp4"));
        assert!(!is_take_file("myvoice-1.wav"));
    }

    #[test]
    fn wav_tail_peak_reads_the_last_samples() {
        let p = std::env::temp_dir().join(format!("se-vo-peak-{}.wav", std::process::id()));
        let mut bytes = vec![0u8; 44];
        for i in 0..4800i32 {
            let v: i16 = if i == 4000 { 16384 } else { 0 };
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&p, &bytes).unwrap();
        let peak = wav_tail_peak(&p).unwrap();
        assert!((peak - 0.5).abs() < 1e-3, "{peak}");
        std::fs::write(&p, [0u8; 50]).unwrap();
        assert_eq!(wav_tail_peak(&p), None, "too short");
        let _ = std::fs::remove_file(&p);
    }

    fn run(st: &mut CaptureUi, rec: bool, takes: &[Take]) -> (VoResponse, bool) {
        let ctx = egui::Context::default();
        let palette = Palette::new(false, egui::Color32::BLUE);
        let mut s = Settings::default();
        s.voice_device = "Mic".into();
        let devices = vec![("Mic".to_string(), false)];
        let mut r = VoResponse::default();
        let mut repaint = false;
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    r = show(ui, st, &mut s, &devices, rec, 1.5, takes, &palette);
                });
            });
            repaint = ctx.has_requested_repaint();
        }
        (r, repaint)
    }

    /// Idle, recording and with takes: the pane lays out, asks for nothing and never asks to repaint
    /// (the app's own 100 ms tick drives the meter only while a take runs).
    #[test]
    fn assert_no_idle_repaint_voiceover_pane() {
        let takes = vec![Take { clip: 1, file: "voice-1.wav".into(), at: 2.0, duration: 3.0 }];
        for rec in [false, true] {
            let mut st = CaptureUi { level: 0.4, elapsed: 2.0, ..Default::default() };
            let (r, repaint) = run(&mut st, rec, &takes);
            assert!(r.start.is_none() && !r.stop && !r.retake && r.seek.is_none() && r.delete.is_none());
            assert!(!repaint, "idle Voiceover pane requested a repaint (recording: {rec})");
        }
    }

    /// A long input name in a narrow pane ends at the pane's edge, and so does everything under it (the Speech
    /// section gets the width this leaves it).
    #[test]
    fn a_long_input_name_never_widens_the_pane() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let palette = Palette::new(false, egui::Color32::BLUE);
        let mut s = Settings::default();
        s.voice_device = "MacBook Pro Microphone (Built-in, with a long name)".into();
        let devices = vec![(s.voice_device.clone(), false)];
        for w in [160.0f32, 200.0, 250.0] {
            for _ in 0..3 {
                let mut used = 0.0;
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 500.0))), ..Default::default() };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                        show(ui, &mut CaptureUi::default(), &mut s, &devices, false, 1.5, &[], &palette);
                        used = ui.min_rect().right();
                    });
                });
                assert!(used <= w + 0.5, "{used} of {w} pt");
            }
        }
    }

    /// The card after a take is about that take, wherever on the timeline it lies, also before its file is imported.
    #[test]
    fn the_card_names_the_newest_take() {
        let take = |file: &str, at, duration| Take { clip: 1, file: file.into(), at, duration };
        let old = vec![take("voice-1.wav", 60.0, 14.0)];
        let both = vec![take("voice-2.wav", 5.0, 3.0), take("voice-1.wav", 60.0, 14.0)];
        let mut st = CaptureUi { elapsed: 3.0, last_take: Some((5.0, "voice-2.wav".into())), ..Default::default() };
        let (ctx, pal, mut s) = (egui::Context::default(), Palette::new(false, egui::Color32::BLUE), Settings::default());
        let mut said = Vec::new();
        for (i, (rec, takes)) in [(true, &old), (true, &old), (false, &old), (false, &both)].into_iter().enumerate() {
            let input = egui::RawInput { time: Some(i as f64 * 0.1), ..Default::default() };
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| drop(show(ui, &mut st, &mut s, &[], rec, 5.0, takes, &pal)));
            });
            said.extend(out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.job.text.contains(" · ") => Some(t.galley.job.text.clone()),
                _ => None,
            }));
        }
        said.dedup();
        assert_eq!(said, ["New take · 0:03.0", "Take 1 · 0:03.0"]);
    }
}

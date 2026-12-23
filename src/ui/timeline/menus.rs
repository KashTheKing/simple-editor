//! Timeline right-click menus. Every row goes through `ui::menu` (ws:timeline-surface), so labels,
//! icons and shortcut text match the menu bar: a row that IS an Action queues it (`acts`); a row that
//! needs something only the click knows (a clip id, a time, a track) keeps its `Act`, drawn with
//! `menu::item` / `menu::row` so it still looks and reads like the rest.
use super::*;
use crate::hotkeys::Action;
use crate::ui::menu;

/// Action rows, `None` = separator (the menu bar's own `acts`).
pub(super) fn acts(ui: &mut egui::Ui, items: &[Option<Action>]) {
    for &it in items {
        match it {
            Some(a) => {
                menu::action_item(ui, a);
            }
            None => {
                ui.separator();
            }
        }
    }
}

/// Show Video Tracks / Show Audio Tracks (per page; the app refuses hiding the last visible kind).
pub(super) fn track_kind_checks(ui: &mut egui::Ui, (v, a): (bool, bool)) {
    menu::check_action(ui, v, Action::ToggleShowVideoTracks);
    menu::check_action(ui, a, Action::ToggleShowAudioTracks);
}

/// Paste ▸ - shared by every timeline menu. The app decides whether the clipboard actually holds
/// anything: a menu that hid itself when empty would just look broken.
pub(super) fn paste_menu(ui: &mut egui::Ui) {
    menu::sub(ui, Some(Glyph::Paste), "Paste", |ui| {
        acts(ui, &[Action::PasteClips, Action::PasteInsert, Action::PasteAtTop, Action::PasteInPlace].map(Some))
    });
}

/// A row with a colour dot in its icon gutter (clip labels, track colours).
pub(super) fn swatch_row(ui: &mut egui::Ui, name: &str, [r, g, b]: [u8; 3]) -> egui::Response {
    let resp = menu::row(ui, None, name, "");
    let c = pos2(resp.rect.left() + ui.spacing().button_padding.x + 9.0, resp.rect.center().y);
    ui.painter().circle_filled(c, 5.0, Color32::from_rgb(r, g, b));
    resp
}

/// Colour submenu: the project's own labels (name + colour), not the built-in defaults.
pub(super) fn label_menu(ui: &mut egui::Ui, labels: &[Label], act: &mut Option<Act>, edit_labels: &mut bool) {
    if menu::row(ui, None, "None", "").clicked() {
        *act = Some(Act::Label(0));
    }
    for (i, l) in labels.iter().enumerate() {
        if swatch_row(ui, &l.name, l.color).clicked() {
            *act = Some(Act::Label(i as u8 + 1));
        }
    }
    ui.separator();
    if menu::row(ui, None, "Apply Label to Asset", "").clicked() {
        *act = Some(Act::LabelToAsset);
    }
    if menu::row(ui, Some(Glyph::Pencil), "Edit Labels…", "").clicked() {
        *edit_labels = true;
    }
}

/// The transition band's menu (body and edges): remove, then bulk "Change Type" / "Change Easing"
/// over every id in `sel` - a menu pick is the new value, there's nothing to diff against.
pub(super) fn transition_menu(ui: &mut egui::Ui, tr: &crate::model::Transition, sel: &[Id], act: &mut Option<Act>) {
    let many = sel.len() > 1 && sel.contains(&tr.id);
    let label = if many { format!("Remove {} Transitions", sel.len()) } else { "Remove Transition".into() };
    if menu::row(ui, Some(Glyph::Cross), &label, &menu::shortcut(Action::Delete)).clicked() {
        *act = Some(if many { Act::RemoveTransitions(sel.to_vec()) } else { Act::RemoveTransition(tr.id) });
    }
    ui.separator();
    if menu::row(ui, None, "Save to Gallery…", "").clicked() {
        *act = Some(Act::SaveTransition(tr.id));
    }
    menu::sub(ui, Some(Glyph::Transition), "Change Type", |ui| {
        for k in TransitionKind::ALL {
            if menu::check(ui, k == tr.kind, k.name(), "").clicked() {
                *act = Some(Act::SetTransitionsKind(sel.to_vec(), k));
            }
        }
    });
    menu::sub(ui, Some(Glyph::CurveIcon), "Change Easing", |ui| {
        for e in Ease::ALL {
            if menu::check(ui, e == tr.ease, e.name(), "").clicked() {
                *act = Some(Act::SetTransitionsEase(sel.to_vec(), e));
            }
        }
    });
    if !many {
        menu::sub(ui, None, "Move To", |ui| {
            for pos in TransPos::ALL {
                let here = TransPos::of(tr) == pos;
                if menu::check(ui, here, pos.name(), "").clicked() && !here {
                    *act = Some(Act::MoveTransition(tr.id, pos));
                }
            }
        });
    }
}

/// Where a transition sits relative to the clip it belongs to (`Transition.right`) - the "Move To"
/// submenu. Moving keeps kind, length, colour, direction and easing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum TransPos {
    /// Edge In: the clip blends in from nothing.
    Start,
    /// Edge Out: the clip blends out to nothing.
    End,
    /// On the cut with the previous clip.
    Previous,
    /// On the cut with the next clip.
    Next,
}

impl TransPos {
    const ALL: [TransPos; 4] = [TransPos::Start, TransPos::End, TransPos::Previous, TransPos::Next];
    fn name(self) -> &'static str {
        match self {
            TransPos::Start => "Start of Clip (fade in)",
            TransPos::End => "End of Clip (fade out)",
            TransPos::Previous => "Cut with Previous Clip",
            TransPos::Next => "Cut with Next Clip",
        }
    }
    fn of(tr: &crate::model::Transition) -> TransPos {
        match tr.edge {
            crate::model::TransitionEdge::In => TransPos::Start,
            crate::model::TransitionEdge::Out => TransPos::End,
            crate::model::TransitionEdge::Cut => TransPos::Previous,
        }
    }
}

/// Re-anchor transition `tid` at `pos` relative to its clip, keeping its settings. False (and nothing
/// changed) when that position has no cut to sit on. The Transitions pane had this as a Position combo
/// before it became catalogue-only.
pub(super) fn move_transition(p: &mut Project, tid: Id, pos: TransPos) -> bool {
    let Some(old) = p.tracks.iter().flat_map(|t| &t.transitions).find(|t| t.id == tid).cloned() else {
        return false;
    };
    let clip = old.right;
    let target = match pos {
        TransPos::Next => crate::ui::transitions_ui::right_neighbor(p, clip),
        TransPos::Previous => {
            p.track_of(clip).zip(p.clip(clip)).and_then(|(ti, c)| p.tracks[ti].left_of(c).map(|_| clip))
        }
        _ => Some(clip),
    };
    let Some(target) = target else { return false };
    p.remove_transition(tid);
    let nid = match pos {
        TransPos::Start => p.add_edge_transition(target, old.kind, old.duration, false),
        TransPos::End => p.add_edge_transition(target, old.kind, old.duration, true),
        TransPos::Previous | TransPos::Next => p.add_transition(target, old.kind, old.duration),
    };
    if let Some(t) = nid.and_then(|nid| p.transition_mut(nid)) {
        (t.color, t.direction, t.ease) = (old.color, old.direction, old.ease);
    }
    nid.is_some()
}

/// A keyframe diamond: Easing ▸ (the named eases, then the curve presets), Delete.
pub(super) fn key_menu(ui: &mut egui::Ui, clip: Id, t: f64, act: &mut Option<Act>) {
    menu::sub(ui, Some(Glyph::CurveIcon), "Easing", |ui| {
        for e in Ease::ALL {
            if menu::row(ui, None, e.name(), "").clicked() {
                *act = Some(Act::SetEase(clip, t, e));
            }
        }
        ui.separator();
        for (name, e) in Ease::PRESETS {
            if menu::row(ui, None, name, "").clicked() {
                *act = Some(Act::SetEase(clip, t, e));
            }
        }
    });
    if menu::row(ui, Some(Glyph::Cross), "Delete Keyframe", "").clicked() {
        *act = Some(Act::DelKeys(clip, t));
    }
}

/// Effect kinds present on 2+ of the given clips (deduped per clip, so a clip carrying two Blurs only
/// counts once) - what the timeline's multi-clip right-click "Effects" quick-menu offers to toggle.
pub(super) fn shared_effect_kinds(p: &Project, ids: &[Id]) -> Vec<EffectKind> {
    if ids.len() < 2 {
        return Vec::new();
    }
    let mut counts: Vec<(EffectKind, u32)> = Vec::new();
    for &id in ids {
        let Some(cl) = p.clip(id) else { continue };
        let mut seen: Vec<EffectKind> = Vec::new();
        for e in &cl.effects {
            if seen.contains(&e.kind) {
                continue;
            }
            seen.push(e.kind);
            match counts.iter_mut().find(|(k, _)| *k == e.kind) {
                Some((_, n)) => *n += 1,
                None => counts.push((e.kind, 1)),
            }
        }
    }
    counts.into_iter().filter(|&(_, n)| n >= 2).map(|(k, _)| k).collect()
}

/// What the clip menu needs to know about the right-clicked clip.
pub(super) struct ClipMenu<'a> {
    pub id: Id,
    pub container: bool,
    /// On an audio track (by track, not kind: a nested sequence's audio twin is a Sequence clip).
    pub audio: bool,
    /// Video / image / sequence: something with a frame size.
    pub native_size: bool,
    /// The playhead is on the clip (or another selected one): where a marker on it would go.
    pub under_playhead: bool,
    pub sequence: bool,
    /// The one Library-selected asset, if exactly one: what "Replace with Library Selection" swaps in.
    pub library_selected: Option<Id>,
    /// Some(currently open) when the clip has curves the inline mini graph could plot.
    pub graph_open: Option<bool>,
    pub labels: &'a [Label],
    pub buses: &'a [crate::model::Bus],
    pub shared_effects: &'a [EffectKind],
    // ---- ws:html-layer ----
    /// The clip's asset is an HTML layer / scene.
    pub html: bool,
    /// A shape clip: offers "Convert to HTML Layer".
    pub shape: bool,
    // ---- ws:ai-enhancer ----
    /// The clip's largest zoom (scale × the larger axis factor, keys included): past
    /// `enhance::OFFER_ZOOM` the AI Upscale entry says so (the zoom is where an upscale shows).
    pub zoom: f64,
    /// The Animator is on screen: "Show Animations" reads "Hide Animations" and hides it.
    pub animator_shown: bool,
    // ---- ws:mixed-footage ----
    /// A clip whose rate is a whole multiple of the project's: the speed that shows each of its frames once.
    pub every_frame: Option<f64>,
    /// The clip's sound keeps its pitch at other speeds (Audio ▸ Keep Pitch shows the check).
    pub keep_pitch: bool,
}

/// The clip body / edge right-click menu. Actions run on the selection (a right-click on an unselected
/// clip selects it first - see the caller); `act` carries the clicked clip where the verb needs it.
/// Toggling the mini graph is UI state, not an edit, so it reports through `toggle_graph`.
pub(super) fn clip_menu(
    ui: &mut egui::Ui,
    m: &ClipMenu,
    act: &mut Option<Act>,
    toggle_graph: &mut bool,
    edit_labels: &mut bool,
) {
    use Action::*;
    // ---- ws:ai-enhancer ----
    let upscalable = m.native_size && !m.sequence && !m.html;
    let zoomed = m.zoom > crate::engine::enhance::OFFER_ZOOM;
    let upscale_rows = |ui: &mut egui::Ui| {
        acts(ui, &[Some(AiUpscale2Game), Some(AiUpscale2Real), Some(AiUpscale4Game), Some(AiUpscale4Real)])
    };
    menu::scroll(ui, |ui| {
        acts(ui, &[Some(CutClips), Some(CopyClips), Some(PasteClips)]);
        menu::sub(ui, None, "Attributes", |ui| acts(ui, &[Some(CopyAttributes), Some(PasteAttributes)]));
        acts(ui, &[Some(Delete), Some(RippleDelete), None]);
        acts(ui, &[Some(Split), Some(JoinThroughEdit), Some(DuplicateClips)]);
        acts(ui, &[Some(MoveEarlier), Some(MoveLater), Some(ToggleEnabled)]);
        // ws:gap-group-sync: linking, grouping and audio sync are one family
        menu::sub(ui, None, "Group", |ui| {
            acts(ui, &[Some(LinkToggle), None, Some(GroupClips), Some(UngroupClips), None, Some(SyncByAudio)])
        });
        ui.separator();
        menu::sub(ui, Some(Glyph::Speed), "Speed", |ui| {
            acts(ui, &[Some(Retime), Some(FreezeFrame)]);
            // ws:mixed-footage: 50p in a 25p project plays each frame once at exactly 50 %
            if let Some(s) = m.every_frame {
                let tip = format!("Each of the clip's frames once, one per project frame: {:.0} % speed, no blending", s * 100.0);
                if menu::row(ui, None, "Slow motion (every frame)", "").on_hover_text(tip).clicked() {
                    crate::ui::inspector_footage::request(crate::ui::inspector_footage::FootageReq::Speed(m.id, s));
                }
            }
        });
        // video/image/sequence only - Project::fit_clip_to_screen skips the rest of a mixed selection.
        // One Video submenu for the picture: fit, upscale, background removal, split-screen layouts, blur.
        // Transform: fit / stretch / flip / rotate, for anything with a picture (shapes included)
        if m.native_size || m.shape {
            if let Some(op) = menu::sub(ui, None, "Transform", menu::transform_rows).flatten() {
                *act = Some(Act::Transform(op));
            }
        }
        if m.native_size {
            menu::sub(ui, None, "Video", |ui| {
                if upscalable && !zoomed {
                    menu::sub(ui, None, "AI Upscale", upscale_rows);
                }
                // ---- ws:addon-bg-removal ---- (video / picture files, like AI Upscale)
                if upscalable {
                    menu::sub(ui, None, "Remove Background", |ui| {
                        menu::action_item_as(ui, RemoveBackgroundFast, "Fast");
                        menu::action_item_as(ui, RemoveBackgroundBest, "Best");
                        menu::action_item_as(ui, RemoveBackgroundOff, "Off");
                    });
                }
                // ---- ws:forum-ui ----: split screens, one pick each
                menu::sub(ui, None, "Layout", |ui| {
                    for l in crate::model::ops::findability::Layout::ALL {
                        if menu::row(ui, None, l.name(), "").on_hover_text(l.hint()).clicked() {
                            *act = Some(Act::Layout(l));
                        }
                    }
                });
                let tip = "Over In to Out when marked, else over the selected clips";
                if menu::row(ui, None, "Blur (censor)", "").on_hover_text(tip).clicked() {
                    *act = Some(Act::Censor(crate::model::ops::findability::Censor::Blur));
                }
            });
        }
        if !m.shared_effects.is_empty() {
            menu::sub(ui, None, "Effects", |ui| {
                for k in m.shared_effects.iter().copied() {
                    if menu::row(ui, None, &format!("Toggle {}", k.name()), "").clicked() {
                        *act = Some(Act::ToggleEffect(k));
                    }
                }
            });
        }
        menu::sub(ui, None, "Add", |ui| {
            menu::action_item_if(ui, AddClipMarker, m.under_playhead, "Move the playhead over the clip first");
            acts(ui, &[Some(AddTransition), Some(AddTransitionEnd)]);
            // a mask means nothing on audio
            if !m.audio {
                acts(ui, &[Some(AddMask)]);
                // ws:addon-sam2: the SAM 2 object mask (video / pictures)
                if upscalable {
                    acts(ui, &[Some(ObjectMask)]);
                }
            }
        });
        if m.audio || m.native_size {
            menu::sub(ui, Some(Glyph::Waveform), "Audio", |ui| {
                if m.audio {
                    menu::sub(ui, None, "Bus", |ui| {
                        if menu::row(ui, None, "(track)", "").clicked() {
                            *act = Some(Act::Bus(0));
                        }
                        for b in m.buses {
                            if menu::row(ui, None, &b.name, "").clicked() {
                                *act = Some(Act::Bus(b.id));
                            }
                        }
                    });
                }
                // ---- ws:addon-demucs ---- vocals / instrumental first, one click (the action offers to install
                // the Stem Separation add-on when it is missing)
                let tip = "On: a speed change keeps the music's pitch. Off: the pitch follows the speed";
                if menu::check(ui, m.keep_pitch, "Keep Pitch", "").on_hover_text(tip).clicked() {
                    menu::queue(ToggleKeepPitch);
                }
                ui.separator();
                menu::action_item_as(ui, KeepOnlyVocals, "Vocals Only");
                menu::action_item_as(ui, RemoveVocals, "Instrumental Only");
                acts(ui, &[Some(SeparateStemsToTracks), None]);
                acts(ui, &[Some(Normalize), Some(MatchLoudness), Some(AutoDuck), None]);
                // ws:forum-ui: censoring the sound
                let tip = "Over In to Out when marked, else over the selected clips";
                if menu::row(ui, None, "Mute (censor)", "").on_hover_text(tip).clicked() {
                    *act = Some(Act::Censor(crate::model::ops::findability::Censor::Mute));
                }
                acts(ui, &[Some(DetectBeats), Some(SplitAtBeats), None, Some(AutoCut)]);
            });
        }
        // ws:preview-audio-only: top level on a song, where it is found (was under Audio ▸)
        if m.audio {
            // the styles, as in the player's Audio Visualizer menu: a pick adds one in that style
            menu::sub(ui, Some(Glyph::Waveform), "Add Audio Visualizer", |ui| {
                for s in crate::engine::visualizer::styles() {
                    if menu::row(ui, None, &s.name, "").clicked() {
                        crate::engine::visualizer::pick_next(s.name);
                        menu::queue(AddAudioVisualizer);
                    }
                }
            });
        }
        // ws:animator: opens the Animator on the selection, or hides it when it is already shown
        menu::action_item_as(
            ui,
            ShowAnimations,
            if m.animator_shown { "Hide Animations" } else { ShowAnimations.label() },
        );
        menu::sub(ui, Some(Glyph::Sequence), "Nest", |ui| {
            acts(ui, &[Some(NestSequence), Some(StackOverlays)]);
            if menu::item(ui, UnnestClip, m.sequence) {
                *act = Some(Act::Unnest(m.id));
            }
            if m.container {
                menu::sub(ui, Some(Glyph::Container), "Container", |ui| {
                    if menu::item(ui, ReplaceContainerMedia, true) {
                        *act = Some(Act::ReplaceContainerMedia(m.id));
                    }
                    if !m.audio && menu::row(ui, None, "Replace Pair…", "").clicked() {
                        *act = Some(Act::ReplaceContainerPair(m.id));
                    }
                    acts(ui, &[None, Some(UnmakeContainer)]);
                });
            } else {
                acts(ui, &[Some(MakeContainer)]);
            }
        });
        // speech → text for this clip (video/audio only), whisper in the background
        if m.audio || m.native_size {
            menu::sub(ui, Some(Glyph::Transcript), "Transcript", |ui| {
                acts(ui, &[Some(TranscribeClip), Some(ViewTranscript), Some(ExportTranscript)])
            });
        }
        // ---- ws:ai-enhancer ---- the optional Real-ESRGAN add-on (an action offers to install it first).
        // Under Transform; a clip zoomed past OFFER_ZOOM gets it at the top level, where the zoom shows.
        if upscalable && zoomed {
            menu::sub(ui, None, &format!("AI Upscale — zoomed {:.1}×", m.zoom), upscale_rows);
        }
        menu::sub(ui, Some(Glyph::Swatch), "Label", |ui| label_menu(ui, m.labels, act, edit_labels));
        // second way into the inline keyframe graph (the zoomed-in corner icon is the first)
        if let Some(open) = m.graph_open {
            if menu::check(ui, open, "Inline Keyframe Graph", "").clicked() {
                *toggle_graph = true;
            }
        }
        acts(ui, &[None, Some(MatchFrame), Some(RevealInLibrary)]);
        menu::sub(ui, None, "Source", |ui| {
            if !m.sequence && !m.html && !m.shape {
                acts(ui, &[Some(SaveClipAsFile)]); // ws:parity-editing
            }
            if menu::item(ui, ReplaceWithLibrarySelection, m.library_selected.is_some()) {
                *act = Some(Act::ReplaceClip(m.id));
            }
        });
        acts(ui, &[None, Some(SaveToGallery), Some(SaveTemplate)]);
        // ---- ws:html-layer ----
        if m.html {
            acts(ui, &[Some(EditHtml), Some(SaveHtmlToLibrary)]);
        }
        if m.shape {
            acts(ui, &[Some(ShapesToHtml)]);
        }
        // ---- ws:assistant-pane ---- (the right-click already selected the clip)
        crate::ui::assistant_ui::add_to_assistant_row(ui, crate::ui::assistant_data::Pin::Clips);
    });
}

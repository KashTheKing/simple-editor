use super::feedback::Toast;
use super::thumbs::*;
use super::tools_helpers::*;
use super::*;

use crate::model::{Asset, Ease};

/// `App::new` needs a real `eframe::CreationContext` (a GL context), so there is no headless
/// App harness to build one against here - this tests the same `Toast` construction that
/// `toast`/`toast_with_folder` do (both are one-line wrappers around it).
#[test]
fn toast_with_folder_sets_open_path_plain_toast_does_not() {
    let plain = Toast::new("saved");
    assert!(plain.open_path.is_none());
    let with_folder = Toast::with_folder("saved", PathBuf::from("C:/out.mp4"));
    assert_eq!(with_folder.open_path, Some(PathBuf::from("C:/out.mp4")));
}

/// Live skill run: beat markers made inside an assistant's `edit.begin` group showed as the user's
/// (empty author); markers the agent creates are signed, ones that already have an author are kept.
#[test]
fn markers_made_in_an_agent_group_are_signed() {
    let mut p = Project::new();
    let a = p.add_marker(1.0, "beat");
    let b = p.add_marker(2.0, "mine");
    p.marker_mut(b).unwrap().author = "Sam".into();
    sign_markers(&mut p, &[a, b], "Assistant");
    assert_eq!(p.marker_mut(a).unwrap().author, "Assistant");
    assert_eq!(p.marker_mut(b).unwrap().author, "Sam", "an existing author is kept");
}

// ---- ws:audio-analysis ----

/// `mark_instead_fires_marker_added_once_per_marker` (see the audio-analysis PR's tests) against the
/// real `App` shape: `fire_markers_added`/`fire_hook` need a live `App` (see the App-construction
/// deviation note above), so this exercises the plain half they're built from - mirrors
/// `mcp_exec.rs`'s `snapshot_if_mutate`/`rollback_project` split.
#[test]
fn fire_marker_added_for_each_fires_once_per_id_in_order() {
    let ids = [1u64, 2, 3];
    let mut calls: Vec<(String, Value)> = Vec::new();
    fire_marker_added_for_each(&ids, &mut |event, payload| calls.push((event.to_string(), payload)));
    assert_eq!(calls.len(), 3, "exactly once per marker");
    for (i, (event, payload)) in calls.iter().enumerate() {
        assert_eq!(event, "marker_added");
        assert_eq!(payload["marker_id"], json!(ids[i]));
    }
    // zero ids -> zero calls (not called "at least once")
    let mut none: Vec<(String, Value)> = Vec::new();
    fire_marker_added_for_each(&[], &mut |event, payload| none.push((event.to_string(), payload)));
    assert!(none.is_empty());
}

#[test]
fn box_blur_spreads_and_preserves_flat_areas() {
    // a flat image stays exactly flat
    let (w, h) = (8, 8);
    let mut flat = vec![100u8; w * h * 4];
    box_blur(&mut flat, w, h, 2);
    assert!(flat.iter().all(|&v| v == 100));
    // a single bright pixel spreads to its neighbours and dims in place
    let mut img = vec![0u8; w * h * 4];
    let centre = ((4 * w + 4) * 4) as usize;
    img[centre] = 255;
    box_blur(&mut img, w, h, 1);
    assert!(img[centre] < 255, "the spike must dim");
    let neighbour = ((4 * w + 5) * 4) as usize;
    assert!(img[neighbour] > 0, "and bleed into the pixel beside it");
    // radius 0 is a no-op and empty buffers don't panic
    let mut same = vec![7u8; 16];
    box_blur(&mut same, 2, 2, 0);
    assert_eq!(same, vec![7u8; 16]);
    box_blur(&mut [], 0, 0, 3);
}

fn asset(path: &str) -> Asset {
    Asset {
        id: Id::default(),
        path: path.into(),
        kind: ClipKind::Video,
        duration: 1.0,
        width: 0,
        height: 0,
        fps: 0.0,
        audio_streams: Vec::new(),
        codec: String::new(),
        folder: String::new(),
        tags: Vec::new(),
        label: 0,
        description: String::new(),
        rel_path: None,
        parent: None,
        range: None,
        effects: Vec::new(),
        html: None,
        proxy: None,
    }
}

/// Ctrl+V was dead because egui-winit only emits `Event::Paste` when the SYSTEM clipboard holds
/// text, and an internal clip copy never wrote to it - so the chord produced no event at all and no
/// binding could see it. Copying clips must therefore also queue text for the OS clipboard.
#[test]
fn copying_clips_also_writes_the_os_clipboard() {
    let mut p = Project::from_media(long_asset("C:/x.mp4"));
    let id = p.tracks[0].clips[0].id;
    let t = crate::engine::presets::capture_template("clipboard", &p, &[id]);
    assert!(!t.json.is_empty(), "a captured clip serialises to something");
    // what act(CopyClips) stores: the same JSON goes to both clipboards
    let os = t.json.clone();
    assert!(
        crate::engine::presets::decode_template(&t).is_some(),
        "the internal clipboard still decodes back into clips"
    );
    assert!(os.contains("clips") || os.contains("start"), "the OS text is the template JSON: {os:.80}");
    // and the ripple that Paste Insert performs opens exactly the span it is given
    let before = p.tracks[0].clips[0].start;
    p.ripple_open(before, 2.0, &[0]); // ws:trim-model: ripple_open now takes an explicit track scope
    assert!(
        (p.tracks[0].clips[0].start - (before + 2.0)).abs() < 1e-6,
        "ripple_open slides the clip right by the span: {} -> {}",
        before,
        p.tracks[0].clips[0].start
    );
}

/// A 10 s video asset, long enough to split a few times.
fn long_asset(path: &str) -> Asset {
    Asset { duration: 10.0, width: 320, height: 240, fps: 30.0, ..asset(path) }
}

#[test]
fn relocate_assets_falls_back_to_project_dir() {
    let dir = std::env::temp_dir().join(format!("se-relocate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.mp4"), b"x").unwrap();
    let mut p = Project::new();
    p.assets.push(asset("Z:\\gone\\a.mp4"));
    p.assets.push(asset("Z:\\gone\\b.mp4"));
    let missing = relocate_assets(&mut p, Some(&dir));
    assert_eq!(p.assets[0].path, dir.join("a.mp4").to_string_lossy());
    assert_eq!(missing, vec!["Z:\\gone\\b.mp4".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project made on the other system: everything in it that moved along is found, sub-folders first.
#[test]
fn a_project_from_the_other_system_finds_what_moved_with_it() {
    let dir = std::env::temp_dir().join(format!("se-foreign-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for f in ["media/a.mp4", "a.mp4", "looks/warm.cube", "SFX/hit.wav", "b.png", "page/card.html"] {
        std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
        std::fs::write(dir.join(f), b"x").unwrap();
    }
    let there = |p: &str| if cfg!(windows) { format!("/Users/k/Trip/{p}") } else { format!(r"D:\Trip\{}", p.replace('/', "\\")) };
    let mut p = Project::new();
    p.version = Project::VERSION;
    for f in ["media/a.mp4", "gone/b.png", "nowhere.mov"] {
        p.add_asset(asset(&there(f)));
    }
    p.assets[0].html = Some(crate::model::HtmlSource { file: there("page/card.html"), ..Default::default() });
    p.media_io.insert(there("media/a.mp4"), crate::media::io_override::MediaIo { rotate: Some(90), ..Default::default() });
    p.linked_bins.push(crate::model::LinkedBin { bin: "SFX".into(), path: there("SFX") });
    p.linked_folders.push(there("SFX"));
    let aid = p.assets[0].id;
    let clip = p.insert_asset_clips(aid, 0.0, None)[0];
    p.clip_mut(clip).unwrap().name = "C: is where it was".into();
    // the review's DL2: text that reads like a path is somebody's text
    let title = p.add_text_clip(0.0, 2.0);
    p.clip_mut(title).unwrap().text.as_mut().unwrap().text = there("SFX");
    p.clip_mut(title).unwrap().name = there("SFX");
    p.add_marker(1.0, &there("media/a.mp4"));
    p.add_cue(0.0, 1.0, &there("b.png"));
    p.notes.push(crate::model::Note { title: there("SFX"), body: there("looks/warm.cube"), ..Default::default() });
    let page = "<title>T</title>\n<meta name=\"se:field\" content=\"say | text | hi\">\n<meta name=\"se:field\" content=\"pic | image | \">";
    let fields = ["say", "pic"].map(|n| (n.to_string(), there("b.png"))).into();
    p.assets[1].html = Some(crate::model::HtmlSource { src: page.into(), fields, ..Default::default() });
    let mut look = crate::model::Effect::new(crate::model::EffectKind::Lut);
    look.lut = there("looks/warm.cube");
    p.clip_mut(clip).unwrap().effects.push(look);
    let mut wipe: crate::model::Transition = serde_json::from_str(&format!(r#"{{"id":77,"right":{clip},"kind":"Shader","duration":1.0,"edge":"In"}}"#)).unwrap();
    wipe.shader = crate::engine::shaderlib::with_image("// @name Gradient\nvoid main() {}\n", &there("b.png"));
    p.tracks[0].transitions.push(wipe);
    let missing = relocate_assets(&mut p, Some(&dir));
    let at = |p: &str| p.split('/').fold(dir.clone(), |d, x| d.join(x)).to_string_lossy().into_owned();
    assert_eq!(missing, vec![there("nowhere.mov")]);
    assert_eq!((p.assets[0].path.clone(), p.assets[1].path.clone()), (at("media/a.mp4"), at("b.png")));
    assert_eq!(p.assets[0].html.as_ref().unwrap().file, at("page/card.html"));
    assert_eq!(p.media_io_of(&at("media/a.mp4")).rotate, Some(90), "the override follows its file");
    assert_eq!(p.linked_bins[0].path, at("SFX"));
    assert_eq!(p.linked_folders, [at("SFX")]);
    let mut only = Project::new();
    only.linked_folders.push(there("SFX"));
    relocate_assets(&mut only, Some(&dir));
    assert_eq!(only.linked_folders, [at("SFX")], "also when no media tells where the project comes from");
    assert_eq!(p.clip(clip).unwrap().name, "C: is where it was");
    let c = p.clip(title).unwrap();
    assert_eq!((c.text.as_ref().unwrap().text.clone(), c.name.clone()), (there("SFX"), there("SFX")));
    assert_eq!((p.markers[0].name.clone(), p.subtitles[0].text.clone()), (there("media/a.mp4"), there("b.png")));
    assert_eq!((p.notes[0].title.clone(), p.notes[0].body.clone()), (there("SFX"), there("looks/warm.cube")));
    let f = &p.assets[1].html.as_ref().unwrap().fields;
    assert_eq!((f["say"].clone(), f["pic"].clone()), (there("b.png"), at("b.png")), "a text field, a picture field");
    assert_eq!(p.clip(clip).unwrap().effects[0].lut, at("looks/warm.cube"));
    let t = p.tracks.iter().flat_map(|t| &t.transitions).find(|t| !t.shader.is_empty()).unwrap();
    assert_eq!(crate::engine::shaderlib::parse_meta(&t.shader).image, at("b.png"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn converted_path_never_hits_the_source_or_an_existing_file() {
    let dir = std::env::temp_dir().join(format!("se-conv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("clip.mp4");
    std::fs::write(&src, b"x").unwrap();
    // converting to the same container must not write over the source
    let out = converted_path(&src, "mp4");
    assert_ne!(out, src);
    assert_eq!(out.file_name().unwrap(), "clip_converted.mp4");
    // nor over a file that is already there (the timeline may be using it)
    std::fs::write(&out, b"y").unwrap();
    assert_eq!(converted_path(&src, "mp4").file_name().unwrap(), "clip_converted_2.mp4");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_open_sequence_is_not_an_empty_timeline() {
    let mut p = Project::from_media(asset("a.mp4"));
    assert!(!timeline_is_empty(&p));
    let ids: Vec<Id> = p.all_clips().map(|(_, c)| c.id).collect();
    let seq = p.nest_selection(&ids, "S").unwrap();
    assert!(p.open_sequence(seq));
    let inner: Vec<Id> = p.all_clips().map(|(_, c)| c.id).collect();
    p.delete_clips(&inner, false);
    assert!(p.is_empty()); // this sequence is empty…
    assert!(!timeline_is_empty(&p)); // …but the main timeline still holds the Sequence clip
    p.close_sequence();
    let all: Vec<Id> = p.all_clips().map(|(_, c)| c.id).collect();
    p.delete_clips(&all, false);
    assert!(timeline_is_empty(&p));
}

#[test]
fn undo_snapshot_is_capped_and_clears_redo() {
    let mut undo: Vec<UndoEntry> = Vec::new();
    let mut redo: Vec<UndoEntry> =
        vec![UndoEntry { json: "r".into(), label: "r".into(), category: HistoryCategory::Editing, at: 0.0 }];
    for i in 0..205 {
        push_undo_json(&mut undo, &mut redo, i.to_string());
    }
    assert_eq!(undo.len(), 200);
    assert_eq!(undo[0].json, "5");
    assert!(redo.is_empty());
}

#[test]
fn base64_rfc4648_vectors() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foob"), "Zm9vYg==");
    assert_eq!(base64(b"fooba"), "Zm9vYmE=");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}

#[test]
fn parse_ease_names_and_bezier() {
    assert_eq!(parse_ease("Linear"), Some(Ease::Linear));
    assert_eq!(parse_ease("Hold"), Some(Ease::Hold));
    assert_eq!(
        parse_ease("cubic-bezier(0.42, 0, 0.58, 1)"),
        Some(Ease::Bezier { x1: 0.42, y1: 0.0, x2: 0.58, y2: 1.0 })
    );
    assert_eq!(parse_ease("cubic-bezier(1,2,3)"), None);
    assert_eq!(parse_ease("bogus"), None);
}

#[test]
fn clip_fields_apply_and_reject() {
    let mut c = Clip::new(1, ClipKind::Video, "c", 0.0, 4.0);
    apply_clip_fields(
        &mut c,
        &json!({"name": "renamed", "enabled": false, "label": 3, "blend": "Screen",
                     "fade_in": 0.5, "opacity": 0.25, "freeze": 1.5}),
    )
    .unwrap();
    assert_eq!(c.name, "renamed");
    assert!(!c.enabled);
    assert_eq!(c.label, 3);
    assert_eq!(c.blend, BlendMode::Screen);
    assert_eq!(c.fade_in, 0.5);
    assert_eq!(c.opacity.value, 0.25);
    assert_eq!(c.freeze, Some(1.5));
    apply_clip_fields(&mut c, &json!({"freeze": null})).unwrap();
    assert_eq!(c.freeze, None);
    // setting a constant clears animation
    c.opacity.toggle_key(1.0);
    assert!(c.opacity.is_animated());
    apply_clip_fields(&mut c, &json!({"opacity": 1.0})).unwrap();
    assert!(!c.opacity.is_animated());
    // unknown fields / text fields on a non-text clip are errors
    assert!(apply_clip_fields(&mut c, &json!({"nope": 1})).is_err());
    assert!(apply_clip_fields(&mut c, &json!({"text": "hi"})).is_err());
    // text clip accepts text style fields
    let mut t = Clip::new(2, ClipKind::Text, "t", 0.0, 4.0);
    apply_clip_fields(&mut t, &json!({"text": "hello", "size": 90, "color": [10, 20, 30, 255], "align": 0})).unwrap();
    let ts = t.text.as_ref().unwrap();
    assert_eq!(ts.text, "hello");
    assert_eq!(ts.size.value, 90.0);
    assert_eq!(ts.color, [10, 20, 30, 255]);
    assert_eq!(ts.align, 0);
}

/// Ctrl+T repeats the last transition: same kind and duration, on the selected clip's left cut.
#[test]
fn last_transition_is_remembered_and_reapplied() {
    let mut p = Project::from_media(long_asset("a.mp4"));
    let ids: Vec<Id> = p.split_at(1.0, None);
    let (first, second) = (p.all_clips().next().unwrap().1.id, ids[0]);
    // the "Add Transition" action's default: cross fade, 1 s - remembered in the panel state
    let mut st = transitions_ui::TransitionsState::default();
    let add = transitions_ui::add_transitions;
    assert_eq!(add(&mut p, &[second], &mut st, TransitionKind::CrossFade, 1.0, false), 1);
    let tr = p.tracks[0].transitions[0].clone();
    assert_eq!((tr.kind, tr.duration), (TransitionKind::CrossFade, 1.0));
    // a different choice replaces the memory and Ctrl+T applies exactly that at the next cut
    let ids2 = p.split_at(2.0, None);
    assert_eq!(add(&mut p, &ids2, &mut st, TransitionKind::Wipe, 0.4, false), 1);
    assert_eq!(st.kind(), TransitionKind::Wipe, "Ctrl+T follows whatever went through the funnel");
    let tr = p.tracks[0].transitions.iter().find(|t| t.right == ids2[0]).expect("second transition");
    assert_eq!((tr.kind, tr.duration), (TransitionKind::Wipe, 0.4));
    // nothing abuts the very first clip's left edge → it blends in from nothing instead
    assert_eq!(add(&mut p, &[first], &mut st, TransitionKind::Wipe, 0.4, false), 1);
    let tr = p.tracks[0].transitions.iter().find(|t| t.right == first).expect("edge transition");
    assert_eq!(tr.edge, crate::model::TransitionEdge::In);
}

#[test]
fn masks_land_on_the_last_effect_then_the_clip() {
    let mut p = Project::from_media(long_asset("a.mp4"));
    let id = p.all_clips().next().unwrap().1.id;
    // no effects: the clip itself gets the mask
    assert!(add_mask(&mut p, id, MaskShape::Ellipse));
    assert_eq!(p.clip(id).unwrap().mask.as_ref().map(|m| m.shape), Some(MaskShape::Ellipse));
    assert!(!add_mask(&mut p, id, MaskShape::Rect), "a second mask on the same clip is refused");
    // with an effect, the mask goes on the effect (that is what a mask usually means)
    p.clip_mut(id).unwrap().effects.push(Effect::new(EffectKind::Blur));
    assert!(add_mask(&mut p, id, MaskShape::Polygon));
    assert_eq!(p.clip(id).unwrap().effects[0].mask.as_ref().map(|m| m.shape), Some(MaskShape::Polygon));
    assert!(!add_mask(&mut p, 999, MaskShape::Rect), "unknown clip");
    // a mask shapes pixels: audio takes none, through either route (Ctrl+Shift+M or MCP)
    let a = p.new_id();
    p.tracks[1].clips.push(Clip::new(a, ClipKind::Audio, "a", 0.0, 1.0));
    assert!(!add_mask(&mut p, a, MaskShape::Rect), "audio clips take no mask");
    assert!(mask_slot(&mut p, a, None).is_err(), "and clip.add_mask / clip.set_mask refuse them");
    assert!(p.clip(a).unwrap().mask.is_none());
}

/// Paste Attributes only touches the boxes that were ticked (and never timing or media).
#[test]
fn paste_attributes_applies_only_the_chosen_fields() {
    let mut p = Project::from_media(long_asset("a.mp4"));
    let ids = p.split_at(2.0, None);
    let src_id = p.all_clips().next().unwrap().1.id;
    {
        let c = p.clip_mut(src_id).unwrap();
        c.opacity.value = 0.25;
        c.blend = BlendMode::Screen;
        c.effects.push(Effect::new(EffectKind::Blur));
        c.label = 3;
    }
    let src = p.copy_attributes(src_id).unwrap();
    let target = ids[0];
    let (start, dur) = (p.clip(target).unwrap().start, p.clip(target).unwrap().duration);
    let set = crate::model::AttrSet { opacity: true, ..crate::model::AttrSet::NONE };
    assert_eq!(p.paste_attributes(&src, &[target], set), 1);
    let c = p.clip(target).unwrap();
    assert_eq!(c.opacity.value, 0.25);
    assert_eq!(c.blend, BlendMode::Normal, "blend was not ticked");
    assert!(c.effects.is_empty(), "effects were not ticked");
    assert_eq!(c.label, 0, "label was not ticked");
    assert_eq!((c.start, c.duration), (start, dur), "timing is never pasted");
    // ticking effects + label copies those too
    let set = crate::model::AttrSet { effects: true, label: true, ..crate::model::AttrSet::NONE };
    p.paste_attributes(&src, &[target], set);
    let c = p.clip(target).unwrap();
    assert_eq!(c.effects.len(), 1);
    assert_eq!(c.label, 3);
}

#[test]
fn frame_export_and_preview_sizes() {
    // downscale: render straight at the target
    assert_eq!(frame_render_size((1920, 1080), (960, 540)), (960, 540));
    assert_eq!(frame_render_size((1920, 1080), (1920, 1080)), (1920, 1080));
    // upscale (2x / 4x buttons): render at project size, ffmpeg enlarges with the chosen flag
    assert_eq!(frame_render_size((1920, 1080), (3840, 2160)), (1920, 1080));
    // mixed (wider but shorter) counts as an upscale, and degenerate sizes are clamped
    assert_eq!(frame_render_size((1920, 1080), (4000, 100)), (1920, 1080));
    assert_eq!(frame_render_size((0, 0), (0, 0)), (16, 16));
    // preview quality scales the canvas, keeps zero at zero and never goes below 16 px
    assert_eq!(preview_canvas((800, 600), 100), (800, 600));
    assert_eq!(preview_canvas((800, 600), 50), (400, 300));
    assert_eq!(preview_canvas((800, 600), 1), (200, 150)); // clamped to 25 %
    assert_eq!(preview_canvas((0, 600), 50), (0, 0));
    assert_eq!(preview_canvas((10, 10), 25), (16, 16));
}

/// The GPU renders at `self.canvas`, the player decodes at its own clamp - they must agree, or the
/// preview comes out squashed whenever the pane is wider than preview_max_width.
#[test]
fn canvas_clamp_keeps_the_aspect_ratio() {
    assert_eq!(clamp_canvas(800, 450, 1280), (800, 450), "under the limit: untouched");
    assert_eq!(clamp_canvas(800, 450, 320), (320, 180), "height scales with the width");
    assert_eq!(clamp_canvas(1920, 1080, 0), (1920, 1080), "0 = no limit (same as Player::set_canvas)");
    assert_eq!(clamp_canvas(1000, 3, 100), (100, 1), "never collapses to zero");
    // the same numbers the player would land on
    let (w, h) = (1600u32, 900u32);
    let max = 640u32;
    assert_eq!(clamp_canvas(w, h, max), (max, ((h as u64 * max as u64) / w as u64) as u32));
}

#[test]
fn effect_thumbnail_cache_keys() {
    let a = effect_thumb_key(EffectKind::Blur, (96, 54), "");
    assert_eq!(a, effect_thumb_key(EffectKind::Blur, (96, 54), ""), "stable for the same inputs");
    assert_ne!(a, effect_thumb_key(EffectKind::Vhs, (96, 54), ""), "kind matters");
    assert_ne!(a, effect_thumb_key(EffectKind::Blur, (192, 108), ""), "size matters");
    assert_ne!(a, effect_thumb_key(EffectKind::Blur, (96, 54), "C:/pic.png"), "stock image matters");
    // every kind gets its own key at one size
    let mut keys: Vec<u64> = EffectKind::ALL.iter().map(|&k| effect_thumb_key(k, (96, 54), "x")).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), EffectKind::ALL.len());
    // no stock image set => the embedded default, unscaled at card size and resampled elsewhere
    assert_eq!(STOCK.len(), (STOCK_W * STOCK_H * 4) as usize, "embedded RGBA is not W*H*4");
    let card = effect_thumb_source("", STOCK_W, STOCK_H, Backend::Ffmpeg);
    assert_eq!(card.rgba, STOCK, "at card size the embedded image is copied through untouched");
    let f = effect_thumb_source("", 32, 24, Backend::Ffmpeg);
    assert_eq!((f.width, f.height), (32, 24));
    assert_eq!(f.rgba.len(), 32 * 24 * 4);
    assert!(f.rgba.chunks_exact(4).all(|p| p[3] == 255), "the stock image must be opaque");
    assert!(f.rgba.chunks_exact(4).any(|p| p[0] != p[1] || p[1] != p[2]), "the stock image has colour in it");
}

/// The frame writer really produces an image of the requested size (needs ffmpeg; skipped without).
#[test]
fn write_image_scales_and_writes() {
    if media::ffpipe::ffmpeg_exe().is_none() {
        println!("write_image test: no ffmpeg, skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("se-frame-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let frame = effect_thumb_source("", 64, 48, Backend::Ffmpeg);
    for (name, quality) in [("shot.png", 100), ("shot.jpg", 80), ("shot.webp", 80)] {
        let out = dir.join(name);
        #[cfg(target_os = "macos")] // Homebrew's ffmpeg writes no WebP; the app's own download does
        if let Err(e) = crate::mac::programs::with("libwebp", name).and(Ok(())).or(if name.ends_with("webp") { Err("no libwebp here") } else { Ok(()) }) {
            println!("write_image test: {name} skipped, {e}");
            continue;
        }
        let opts = frame_ui::FrameExport {
            out: out.clone(),
            size: (128, 96), // upscaled by ffmpeg, like a 2x frame export
            scaler: Scaler::Bilinear,
            resize: "lanczos".into(),
            with_effects: true,
            quality,
        };
        write_image(&frame, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(out.is_file(), "{name} not written");
        let probe = media::probe(&out.to_string_lossy(), Backend::Ffmpeg).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((probe.width, probe.height), (128, 96), "{name} size");
    }
    // a path ffmpeg cannot write is an error, not a panic
    let bad = frame_ui::FrameExport {
        out: PathBuf::from("Z:/nope/shot.png"),
        size: (64, 48),
        scaler: Scaler::Bilinear,
        resize: String::new(),
        with_effects: true,
        quality: 90,
    };
    assert!(write_image(&frame, &bad).is_err());
    assert!(write_image(&Frame::default(), &bad).is_err(), "an empty frame is refused");
    let _ = std::fs::remove_dir_all(&dir);
}

// ws:source-monitor: `lib_preview_seek_math` moved with `step_time` to `ui::source_ui::tests::
// source_seek_math` (lib_preview.rs is deleted; Pane::Source owns the source player now).

/// Every action is dispatched (`act` matches exhaustively) and every pane can be toggled from
/// the View menu; here we only check the round-3 actions still carry their advertised bindings.
#[test]
fn round3_actions_are_bound() {
    use crate::hotkeys::Hotkeys;
    let h = Hotkeys::defaults();
    for (a, text) in [
        (Action::AddLastTransition, "Ctrl+T"),
        (Action::CopyAttributes, "Ctrl+Alt+C"),
        (Action::PasteAttributes, "Ctrl+Alt+V"),
        // bare M adds a marker (the user's explicit ask); the Marker tool sits on Shift+M
        (Action::AddMarker, "M"),
        (Action::AddMask, "Ctrl+Shift+M"),
        (Action::ExportFrame, "Ctrl+Shift+F"),
    ] {
        assert_eq!(h.chord(a), text, "{a:?}");
    }
}

#[test]
fn anim_of_props_and_effect_params() {
    let mut c = Clip::new(1, ClipKind::Video, "c", 0.0, 4.0);
    assert!(anim_of(&mut c, "Position X").is_some());
    assert!(anim_of(&mut c, "Volume").is_some());
    assert!(anim_of(&mut c, "Nope").is_none());
    // the short names and any case (a bug report: "X" did nothing)
    for n in ["X", "x", "position_y", "SCALE", "width", "Speed"] {
        assert!(anim_of(&mut c, n).is_some(), "{n}");
    }
    c.effects.push(crate::model::Effect::new(EffectKind::Blur));
    let pname = EffectKind::Blur.params()[0].name;
    assert!(anim_of(&mut c, &format!("Blur: {pname}")).is_some());
    assert!(anim_of(&mut c, "Blur: Nope").is_none());
}

// deviation (see PR body): the plan's `presets_pane_applies_reuse_rows` and
// `help_changelog_and_templates_save_round_trip` tests both need a live `&mut App` (to draw
// `Pane::Presets` / to call a `ToolDef::run`), and - as `tools_registry_tests.rs` already documents -
// there is no headless App-construction path anywhere in this crate (`eframe::CreationContext` has no
// public constructor). `Pane::Presets`'s new body is `library::reuse_ui` + the same 4 response-field
// handlers `library_pane.rs` already has for `Pane::Library`, copied verbatim - already covered by
// `library.rs`'s own `reuse_sections`/`reuse_pick`/`LibraryResponse` tests, which this PR does not touch.
// `help.changelog`/`templates.save`'s registration (name/kind/args, without invoking `run`) is checked
// below instead, the same non-App-dependent technique `run_tool_undoable_snapshots_only_mutate` above uses.

/// `help.changelog` and `templates.save` are registered in `TOOL_TABLES` (via `whatsnew::TOOLS`) with
/// the kind/args the plan specifies - `mcp::tools::find` reads the static registry and needs no `&mut App`.
#[test]
fn help_changelog_and_templates_save_are_registered() {
    use crate::mcp::tools::ToolKind;
    let help = crate::mcp::tools::find("help.changelog").expect("help.changelog must be registered");
    assert_eq!(help.kind, ToolKind::Read);
    assert!(help.args.is_empty());
    let save = crate::mcp::tools::find("templates.save").expect("templates.save must be registered");
    assert_eq!(save.kind, ToolKind::Ui);
    assert!(save.args.iter().any(|a| a.starts_with("name:string:true")), "{:?}", save.args);
    assert!(save.args.iter().any(|a| a.starts_with("clip_ids:")), "{:?}", save.args);
}

/// Tripwire: this PR does not migrate any of the pre-existing raw `ctx.request_repaint_after(...)`
/// call sites named in CHANGELOG.md/goals.md (most live in files another workstream owns exclusively
/// in a later wave) - only NEW code (winpos.rs, whatsnew.rs; ws:forgiveness's own new sites in
/// autosave.rs use `App::animate_until` too) routes through that funnel. ws:forgiveness's toast
/// extraction (feedback.rs) DID relocate mod.rs's one pre-existing site (the toast area's own
/// `request_repaint_after`) out of this test's scanned files - that call still exists, just outside
/// the list below now, so the count drops from 17 to 16 (see CHANGELOG.md's forgiveness entry).
/// ws:source-monitor then deleted lib_preview.rs outright: its one site (the buffering spinner's
/// 50 ms poll) is a genuine migration - source_pane.rs routes the same poll through
/// `App::animate_until` - so the count drops again, 16 to 15 (CHANGELOG.md's source-monitor entry).
/// ws:jobs-panel then deleted `job_window` (mod.rs) outright: its one 150 ms site is a genuine
/// migration - `jobs_pane::tick` routes the same cadence through `App::animate_until` - so the count
/// drops again, 15 to 14 (CHANGELOG.md's jobs-panel entry).
/// bugfixes (#76) then routed the Subtitles pane's Transcribe through `App::transcribe_clip`: the
/// section's own 150 ms job poll (subtitles_ui.rs) is deleted - `transcript_ctl::tick` already polls
/// every run - so the count drops again, 14 to 13.
/// ws:addon-faster-whisper then added one in subtitles_ui.rs (`addon_offer`'s 250 ms progress poll, only
/// while the add-on installs; a shared widget with no `&mut App` for `animate_until`), 13 to 14.
/// Counts real call lines across the files that had them before this PR (skipping doc-comment text and
/// `animate_until`'s own internal `ctx.request_repaint_after(dt)` funnel call), so a future edit that
/// silently adds, removes or migrates one of the 15 is caught here instead of going unnoticed.
#[test]
fn pre_existing_repaint_sites_unchanged_and_named() {
    let files = [
        include_str!("mod.rs"),
        include_str!("mcp_exec.rs"),
        include_str!("jobs.rs"),
        include_str!("../planner.rs"),
        include_str!("../preview.rs"),
        include_str!("../subtitles_ui.rs"),
    ];
    let count = files
        .iter()
        .flat_map(|f| f.lines())
        .filter(|l| !l.trim_start().starts_with("//"))
        .filter(|l| l.contains("request_repaint_after(") && !l.contains("request_repaint_after(dt)"))
        .count();
    assert_eq!(
        count, 14,
        "the count of pre-existing raw request_repaint_after sites moved - if that was intentional, \
         update this count AND the tracked-gap note in CHANGELOG.md/goals.md"
    );
}

// ---- ws:export-deliver ----
/// `tools_export::frame_tick` asks for a repaint only while something is queued or baking - with
/// `export` None and both lists empty it must request nothing over any number of frames (the
/// idle-CPU-0% principle). No headless `App` exists (see the note atop this file), so this pins the
/// pure decision `frame_tick` gates its `animate_until` on, plus its "nothing to pop" half.
#[test]
fn assert_no_idle_repaint_export_idle() {
    use super::tools_export::{next_queued, wants_repaint};
    for _ in 0..30 {
        assert!(!wants_repaint(0, 0), "idle delivery must not repaint");
    }
    assert!(wants_repaint(1, 0) && wants_repaint(0, 1));
    let mut empty: std::collections::VecDeque<u8> = std::collections::VecDeque::new();
    assert_eq!(next_queued(&mut empty, true), None, "an empty queue pops nothing, so nothing starts");
    // and the four delivery actions resolve through ui.action's id round-trip like every other Action
    for a in [Action::QuickExport, Action::RenderSelection, Action::BakeSelection, Action::ExportMarkers] {
        assert_eq!(Action::from_id(a.id()), Some(a));
    }
    let key = if cfg!(target_os = "macos") { "Ctrl+Enter" } else { "Ctrl+M" }; // ⌘M minimises
    assert_eq!(crate::hotkeys::Hotkeys::defaults().chord(Action::QuickExport), key);
}

// ---- ws:command-palette ----
/// `App::enabled`'s wave-0b `enabled_for` half already has its own pinned test
/// (`tools_registry_tests::action_enabled_toasts_reason`) against its own 3-arg shape; this exercises
/// the second guard match this workstream added (`enabled_for2`) the same way - via the pure fn
/// directly, since `enabled` itself needs a live `App` (no headless harness - see `App::new`'s doc
/// comment / the App-construction note in `tools_registry_tests.rs`).
#[test]
fn enabled_for2_reports_reason_for_known_disabled_actions() {
    assert_eq!(App::enabled_for2(Action::Undo, true, false, false, false), Err("Nothing to undo"));
    assert_eq!(App::enabled_for2(Action::Undo, false, false, false, false), Ok(()));
    assert_eq!(App::enabled_for2(Action::Redo, false, true, false, false), Err("Nothing to redo"));
    assert_eq!(
        App::enabled_for2(Action::Split, false, false, true, false),
        Err("Nothing to split - the timeline is empty")
    );
    for a in [Action::Delete, Action::RippleDelete] {
        assert_eq!(App::enabled_for2(a, false, false, false, true), Err("Select something to delete first"));
        assert_eq!(App::enabled_for2(a, false, false, false, false), Ok(()));
    }
    // an action this guard doesn't know about is always Ok
    assert_eq!(App::enabled_for2(Action::CommandPalette, true, true, true, true), Ok(()));
}

/// Clicking a transition clears the clip selection, so Delete's guard must count `sel_transitions` too.
/// Source scan: `enabled` itself needs a live `App` (see above).
#[test]
fn delete_is_enabled_with_only_a_transition_selected() {
    let src = include_str!("mod.rs");
    let body = &src[src.find("fn enabled(&self").unwrap()..src.find("fn enabled_for2(").unwrap()];
    assert!(body.contains("self.selection.is_empty() && self.sel_transitions.is_empty()"), "{body}");
}

/// Backspace aliases Delete only where no pane owns Delete itself (curves, nodes, the transcript).
#[test]
fn backspace_is_delete_except_over_panes_that_own_delete() {
    for p in [Pane::Curves, Pane::Nodes, Pane::Subtitles] {
        assert!(!App::backspace_is_delete(Some(p)), "{p:?}");
    }
    assert!(App::backspace_is_delete(Some(Pane::Timeline)));
    assert!(App::backspace_is_delete(None));
}

// ---- ws:panels-multiscreen ----
/// The Voiceover, transcript and export-progress windows are gone; the actions that opened them bring up
/// their panes instead. Source scan: `App` has no headless harness (see the note atop this file).
#[test]
fn old_popups_are_gone_or_forwarded_to_panes() {
    let windows = include_str!("windows.rs");
    assert!(!windows.contains("\"Exporting…\""), "the export progress window is the Rendering pane");
    assert!(!windows.contains("frame_ui::show(ctx"), "Export Frame draws in the Rendering pane");
    assert!(windows.contains("render_pane::reveal_on_start(self)"));
    let capture = include_str!("../capture_ui.rs");
    assert!(!capture.contains("\"Voiceover\""), "no Voiceover window");
    assert!(!capture.contains("egui::Window"), "no Screen Recording popup: it is the Screen Recording pane");
    let transcript = include_str!("../transcript_ui.rs");
    assert!(!transcript.contains("egui::Window"), "no View transcript window");
    let reg = include_str!("mod.rs");
    assert!(!reg.contains("    transcript_ctl::window,"), "its WINDOW_DRAWERS entry is gone");
    for drawer in ["voiceover_pane::draw,", "transcript_pane::draw,", "render_pane::draw,", "recorder_pane::draw,"] {
        assert!(reg.contains(drawer), "{drawer} is a PANE_DRAWERS entry");
    }
    let acts = include_str!("actions.rs");
    assert!(acts.contains("Voiceover => self.toggle_pane(Pane::Voiceover)"));
    let tctl = include_str!("transcript_ctl.rs");
    assert!(tctl.contains("transcript_pane::open(app, c,"), "View Transcript opens the pane");
    assert!(tctl.contains("app.toggle_pane(Pane::Transcript)"), "Show / Hide Transcript toggles the pane");
    // and each pane is in the Window menu and reached by one palette row (`palette_has_one_row_per_pane`)
    assert!(acts.contains("recorder_pane::open(self)"), "Screen Recording opens in its own window");
    assert!(include_str!("recorder_pane.rs").contains("app.layout.popout(Pane::ScreenRecording)"));
    for p in [Pane::Voiceover, Pane::Transcript, Pane::Rendering, Pane::ScreenRecording] {
        assert!(Pane::ALL.contains(&p) && Pane::by_title(p.title()) == Some(p), "{p:?}");
    }
}

// ---- ws:page-switch-freeze ----
/// The first visit to the Audio page froze the editor for 5-16 s: the Voiceover pane's first draw ran
/// `ffmpeg -list_devices` on the UI thread (and the Export page's first draw `ffmpeg -encoders`, 2-3 s).
/// The UI reads both through `*_nonblocking` (a background `BgProbe`); this pins that no UI code calls
/// the blocking probes again.
#[test]
fn audio_page_first_draw_does_no_blocking_probe() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"), &mut files);
    let mut hits = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        for (i, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains(".contains(\"") {
                continue; // this test's own patterns
            }
            if code.contains("capture::audio_devices)") || code.contains("capture::audio_devices(")
                || code.contains("detect_encoders(")
            {
                hits.push(format!("{}:{}", f.display(), i + 1));
            }
        }
    }
    assert!(hits.is_empty(), "blocking ffmpeg probes called from UI code: {hits:?}");
    // (that the non-blocking path never waits is `bg_probe::tests::get_never_waits_on_the_job`: running
    // the real probes here would start the hardware-encoder probe for the whole test process)
}

// ---- perf: instant trims ----

/// A realistic heavy project: 10 tracks, ~300 clips (video+audio, HTML layers), transitions, and ~4.7 MB
/// of embedded HTML sources (the shape of a real 5 MB project, where `assets[].html.src` is 98% of it).
fn heavy_project(media: &Path) -> Project {
    let media = media.to_string_lossy().replace('\\', "/");
    let mut p = Project::new();
    while p.video_tracks().len() < 5 {
        p.add_track(TrackKind::Video);
    }
    while p.audio_tracks().len() < 5 {
        p.add_track(TrackKind::Audio);
    }
    let asset = |json: String| serde_json::from_str::<Asset>(&json).unwrap();
    let vids: Vec<Id> = (0..40)
        .map(|i| {
            p.add_asset(asset(format!(
                r#"{{"id":0,"path":"{media}/v{i}.mp4","kind":"Video","duration":30.0,"width":1920,"height":1080,"fps":30.0,"audio_streams":[{{"index":0}}]}}"#
            )))
        })
        .collect();
    let page = format!("<html><style>{}</style><body>title</body></html>", ".a{color:red;} ".repeat(15_000));
    let htmls: Vec<Id> = (0..20)
        .map(|i| {
            let mut a = asset(format!(
                r#"{{"id":0,"path":"html:{i}","kind":"Image","duration":5.0,"width":1920,"height":1080,"fps":30.0}}"#
            ));
            a.html = Some(crate::model::HtmlSource { name: format!("t{i}"), src: page.clone(), duration: 5.0, ..Default::default() });
            p.add_asset(a)
        })
        .collect();
    let vt = p.video_tracks();
    // V1: 100 back-to-back video clips (each with its audio on A1) with cross fades on every cut
    for i in 0..100 {
        let at = i as f64 * 4.0;
        p.insert_asset_clips_ranged(vids[i % vids.len()], at, Some(vt[0]), None, Some((0.0, 4.0)));
    }
    let v1: Vec<Id> = p.tracks[vt[0]].clips.iter().map(|c| c.id).collect();
    for &id in v1.iter().skip(1) {
        p.add_transition(id, crate::model::TransitionKind::CrossFade, 0.5);
    }
    // V2..V4: HTML layers spread over the timeline
    for i in 0..60 {
        p.insert_asset_clips_ranged(htmls[i % htmls.len()], i as f64 * 6.5, Some(vt[1 + i % 3]), None, None);
    }
    p
}

/// `cargo test bench_trim_commit -- --ignored --nocapture` times the three simple edits (edge trim,
/// ripple trim, overwrite drop) on `heavy_project()` through the same steps the timeline runs: press
/// snapshot, model op, undo push, `after_edit`, then one UI frame.
/// Fully sandboxed: settings, APPDATA, LOCALAPPDATA and the cache folder all point at a scratch folder
/// under the temp dir, and the media paths point there too (no file exists, so nothing is decoded and
/// no proxy, peak or thumbnail can land in the user's real cache). Never point it at a real project.
#[test]
#[ignore]
fn bench_trim_commit() {
    use std::time::Instant;
    let scratch = std::env::temp_dir().join(format!("se-bench-trim-{}", std::process::id()));
    std::env::set_var("APPDATA", scratch.join("appdata"));
    std::env::set_var("LOCALAPPDATA", scratch.join("localappdata"));
    crate::settings::Settings::set_cache_folder(&scratch.join("se-cache").to_string_lossy());
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch.join("settings"));
    assert!(crate::settings::Settings::cache_dir().starts_with(&scratch));
    let project = heavy_project(&scratch.join("media"));
    let ctx = egui::Context::default();
    let mut app = App::build(&ctx, None, None);
    app.set_project(project, None);
    let mut frame = eframe::Frame::_new_kittest();
    let mut run_frame = |app: &mut App| {
        let t = Instant::now();
        let _ = ctx.run(egui::RawInput::default(), |ctx| eframe::App::update(app, ctx, &mut frame));
        t.elapsed()
    };
    for _ in 0..3 {
        run_frame(&mut app);
    }
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    let pick = |p: &Project| {
        let (ti, _) = p.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Video).max_by_key(|(_, t)| t.clips.len()).unwrap();
        let cl = &p.tracks[ti].clips[p.tracks[ti].clips.len() / 2];
        (cl.id, cl.end(), cl.asset, ti)
    };
    eprintln!("project: {} clips, json {} KB", app.project.tracks.iter().map(|t| t.clips.len()).sum::<usize>(), app.project.to_json().len() / 1024);
    eprintln!("idle UI frame {:6.2} ms", ms(run_frame(&mut app)));
    for edit in ["edge trim", "ripple trim", "overwrite"] {
        let (id, end, asset, ti) = pick(&app.project);
        let t0 = Instant::now();
        let before = app.project.clone(); // the gesture's press-time copy (timeline drag)
        let t_press = t0.elapsed();
        let t1 = Instant::now();
        let changed = match edit {
            "edge trim" => app.project.trim_clip(id, None, Some(end - 0.5)).is_ok(),
            "ripple trim" => app.project.ripple_trim(id, false, end - 0.5, true),
            _ => !app.project.overwrite_asset(asset, end - 1.0, Some(ti), None, Some((0.0, 2.0))).is_empty(),
        };
        assert!(changed, "{edit} must change the project");
        let t_op = t1.elapsed();
        let t2 = Instant::now();
        push_undo_json(&mut app.undo, &mut app.redo, before); // a lazy Snap, as the timeline pushes it
        let t_undo = t2.elapsed();
        let t3 = Instant::now();
        app.after_edit();
        let t_after = t3.elapsed();
        let commit = t0.elapsed();
        let t_frame = run_frame(&mut app);
        // after_edit's two main pieces, timed again on their own
        let t4 = Instant::now();
        app.player.set_project(&app.project);
        let t_player = t4.elapsed();
        let t5 = Instant::now();
        audio_only::edited(&app.project);
        let t_mix = t5.elapsed();
        eprintln!("{:12} (player.set_project {:6.2}, audio_only::edited {:6.2})", "", ms(t_player), ms(t_mix));
        eprintln!(
            "{edit:12} press {:6.2} op {:6.2} undo {:6.2} after_edit {:6.2} | commit {:6.2} ms, next UI frame {:6.2} ms",
            ms(t_press), ms(t_op), ms(t_undo), ms(t_after), ms(commit), ms(t_frame)
        );
        for _ in 0..3 {
            run_frame(&mut app);
        }
    }
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = std::fs::remove_dir_all(&scratch);
}

/// User report: with Loop on, moving In / Out kept looping the old range. An In / Out loop follows the
/// marks; a loop someone else set (the Animator's) is left alone.
#[test]
fn the_in_out_loop_follows_the_marks() {
    let scratch = std::env::temp_dir().join(format!("se-inout-loop-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&scratch);
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch.clone());
    let mut app = App::build(&egui::Context::default(), None, None);
    app.project.add_text_clip(0.0, 20.0);
    app.player.set_project(&app.project);
    (app.project.in_point, app.project.out_point) = (Some(2.0), Some(6.0));
    app.act(Action::LoopInOut);
    assert_eq!(app.player.loop_range(), Some((2.0, 6.0)));
    app.project.out_point = Some(9.0);
    super::preview_pane::follow_inout_loop(&mut app);
    assert_eq!(app.player.loop_range(), Some((2.0, 9.0)), "follows the moved Out");
    app.player.set_loop(Some((1.0, 3.0))); // another loop took over
    app.project.in_point = Some(4.0);
    super::preview_pane::follow_inout_loop(&mut app);
    assert_eq!(app.player.loop_range(), Some((1.0, 3.0)), "someone else's loop stays");
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = std::fs::remove_dir_all(&scratch);
}

// ---- ux-keys ----
/// An editor without a window, in a scratch profile named after the test.
pub(super) fn test_app(name: &str) -> App {
    let scratch = std::env::temp_dir().join(format!("se-{name}-{}", std::process::id()));
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
    let app = App::build(&egui::Context::default(), None, None);
    *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    app
}

fn toasts(app: &App) -> Vec<&str> {
    app.toasts.iter().map(|t| t.msg.as_str()).collect()
}

/// Entering a name field leaves a step that changed nothing: Undo steps over those, but never over a layout step.
#[test]
fn skip_unchanged_drops_the_empty_steps_on_top() {
    let (mut undo, mut redo) = (Vec::new(), Vec::new());
    let mut p = Project::new();
    push_undo_json(&mut undo, &mut redo, p.clone());
    p.add_text_clip(0.0, 5.0);
    for _ in 0..2 {
        push_undo_json(&mut undo, &mut redo, p.clone());
    }
    let mut live = p.clone();
    live.audio_only_preview = !live.audio_only_preview; // a view setting, not an edit
    skip_unchanged(&mut undo, &live);
    assert_eq!(undo.len(), 1, "the edit under them stays");
    push_undo_json(&mut undo, &mut redo, p.to_json()); // the same as text
    skip_unchanged(&mut undo, &live);
    assert_eq!(undo.len(), 1);
    push_undo_json(&mut undo, &mut redo, p.clone());
    push_undo_json(&mut undo, &mut redo, LAYOUT_STEP.to_owned());
    skip_unchanged(&mut undo, &live);
    assert_eq!(undo.len(), 3);
}

/// The name typed for one project's export is not offered for the next one's: it would write over that file.
#[test]
fn a_new_project_gets_its_own_export_name() {
    let mut app = test_app("export-name");
    (app.export_ui.out_name, app.export_ui.out_name_auto) = ("trip-final".into(), "trip_edit".into());
    app.set_project(Project::new(), None);
    assert_eq!(app.export_ui.out_name, app.export_ui.out_name_auto, "the suggestion again");
}

/// An Action's step is named after it, Undo and Redo say that name in one toast, and a step that changed nothing does
/// not swallow an Undo.
#[test]
fn undo_and_redo_say_what_they_did() {
    let mut app = test_app("undo-says");
    app.act(Action::AddText);
    let id = app.selection[0];
    assert_eq!(app.undo.last().unwrap().label, "Add Text Clip");
    app.push_undo(); // an Inspector edit: named by what it changed
    app.project.clip_mut(id).unwrap().opacity.value = 0.5;
    app.after_edit();
    app.push_undo(); // a name field entered and left
    app.toasts.clear();
    assert_eq!(app.undo_name(), "Edit project");
    app.act(Action::Undo);
    assert_eq!(toasts(&app), ["Undid Change opacity"]);
    assert_eq!(app.project.clip(id).unwrap().opacity.value, 1.0);
    app.act(Action::Undo);
    assert_eq!(toasts(&app), ["Undid Add Text Clip"], "one toast, reused");
    assert!(app.project.clip(id).is_none());
    assert_eq!(app.redo_name(), "Add Text Clip");
    app.act(Action::Redo);
    app.act(Action::Redo);
    assert_eq!(toasts(&app), ["Redid Change opacity"]);
    assert_eq!(app.undo.len(), 2);
    // nothing but empty steps left
    app.undo.clear();
    app.push_undo();
    app.act(Action::Undo);
    assert!(toasts(&app).contains(&"Nothing to undo"));
}

/// Two clips with linked sound, side by side on magnetic V1 and on A1; picture and sound of the first, then the second.
fn two_linked_clips(app: &mut App) -> [Id; 4] {
    let mut a = asset("/x/a.mp4");
    (a.duration, a.audio_streams) = (30.0, vec![Default::default()]);
    let aid = app.project.add_asset(a);
    let mut ids = Vec::new();
    for t in [0.0, 10.0] {
        let pair = app.project.insert_asset_clips(aid, t, None);
        for &id in &pair {
            let c = app.project.clip_mut(id).unwrap();
            (c.start, c.duration) = (t, 10.0);
        }
        ids.extend(pair);
    }
    app.project.tracks[0].magnetic = true;
    ids.try_into().unwrap()
}

fn spans(p: &Project, ids: &[Id]) -> Vec<(f64, f64)> {
    ids.iter().map(|&i| p.clip(i).map(|c| (c.start, c.end())).unwrap()).collect()
}

/// The review's DL1 on the other ways in: a dynamic trim takes the linked sound along, and neither it nor an agent's
/// trim closes a gap up over a sound that ends later.
#[test]
fn a_dynamic_trim_never_lays_sound_over_sound() {
    use crate::model::ops::trim::{EditPoint, Side};
    let mut app = test_app("dyn-trim");
    let ids = two_linked_clips(&mut app);
    let track = app.project.track_of(ids[0]).unwrap();
    let whole = spans(&app.project, &ids);
    let point = |t: f64| Some(EditPoint { track, t, side: Side::Left });
    let tool = |app: &mut App, name: &str, args: serde_json::Value| (crate::mcp::tools::find(name).unwrap().run)(app, &args);

    // picture alone (the only thing these two do): refused, and it says why
    for (name, args) in [
        ("timeline.ripple_trim", json!({"clip_id": ids[0], "start": false, "edge": 5.0, "ripple": true})),
        ("timeline.extend", json!({"track": track, "t": 10.0, "side": "Left", "to": 5.0})),
    ] {
        let e = tool(&mut app, name, args).err().unwrap_or_else(|| panic!("{name} left {:?}", spans(&app.project, &ids)));
        assert!(e.contains("linked"), "{name}: {e}");
        assert_eq!(spans(&app.project, &ids), whole, "{name}: nothing moved");
    }
    // the way the message names: the sound first, without ripple
    let before = app.project.clone();
    assert!(tool(&mut app, "timeline.ripple_trim", json!({"clip_id": ids[1], "start": false, "edge": 5.0})).is_ok());
    assert!(tool(&mut app, "timeline.ripple_trim", json!({"clip_id": ids[0], "start": false, "edge": 5.0, "ripple": true})).is_ok());
    assert_eq!(spans(&app.project, &ids), [(0.0, 5.0), (0.0, 5.0), (5.0, 15.0), (5.0, 15.0)]);
    app.project = before.clone();

    // the shuttle stops at 5 s, and the same through the tool
    app.timeline.edit_point = point(10.0);
    assert!(tool(&mut app, "timeline.dynamic_trim", json!({"edit_point_side": "left", "dt": -5.0})).is_ok());
    let by_tool = std::mem::replace(&mut app.project, before).to_json();
    (app.timeline.edit_point, app.playhead) = (point(10.0), 5.0);
    monitor::commit_dynamic_trim(&mut app);
    assert_eq!(spans(&app.project, &ids), [(0.0, 5.0), (0.0, 5.0), (5.0, 15.0), (5.0, 15.0)]);
    assert_eq!(app.timeline.edit_point.unwrap().t, 5.0);
    assert_eq!(app.project.to_json(), by_tool);

    // a sound longer than its picture has no room: refused, and said
    app.project.clip_mut(ids[1]).unwrap().link = 0;
    let l_cut = spans(&app.project, &ids);
    (app.timeline.edit_point, app.playhead) = (point(5.0), 3.0);
    let said = app.toasts.len();
    monitor::commit_dynamic_trim(&mut app);
    assert_eq!(spans(&app.project, &ids), l_cut);
    assert_eq!(app.toasts.len(), said + 1, "{:?}", toasts(&app));
    let e = tool(&mut app, "timeline.dynamic_trim", json!({"edit_point_side": "left", "dt": -2.0})).err();
    assert!(e.is_some() && spans(&app.project, &ids) == l_cut);
}

/// A voiceover take that can't start, or ends by itself, is over in the app too: no REC over nothing. What was
/// recorded is placed, and why it ended is said.
#[test]
fn a_take_that_ends_by_itself_is_taken_in() {
    use crate::engine::capture::Capture;
    let (mut app, ctx) = (test_app("vo-ends"), egui::Context::default());
    let out = std::env::temp_dir().join(format!("se-vo-ends-{}.wav", std::process::id()));
    let start = |app: &mut App| {
        let p = Progress::new();
        app.voice_rec = Some((Capture::for_test(p.clone()), out.clone(), (3.0, false)));
        p
    };
    let p = start(&mut app);
    app.poll_voiceover();
    assert!(app.voice_rec.is_some() && app.toasts.is_empty(), "it runs");
    p.finish(Some("the microphone is off".into()));
    app.poll_voiceover();
    app.poll_recordings(&ctx);
    assert!(app.voice_rec.is_none() && app.pending_recordings.is_empty());
    assert_eq!(toasts(&app), ["the microphone is off"]);

    app.toasts.clear();
    let p = start(&mut app);
    p.set(0.0, "The microphone was disconnected: the take ends at 1:02");
    p.finish(None);
    app.poll_voiceover();
    assert!(app.voice_rec.is_none());
    assert_eq!((app.pending_recordings.len(), app.pending_recordings[0].at), (1, Some(3.0)), "what there is gets placed");
    if cfg!(target_os = "macos") {
        assert_eq!(toasts(&app), ["The microphone was disconnected: the take ends at 1:02"]);
    }
}

/// #178: a timeline import with nothing to report becomes the project by itself, but not over unsaved work: the
/// question comes first, and the report is still there when it is answered with Cancel.
#[test]
fn a_clean_import_needs_no_click_and_is_never_lost() {
    let mut app = test_app("clean-import");
    let report = |missing_media| crate::engine::import::ImportReport {
        project: Project { name: "From elsewhere".into(), ..Project::new() },
        issues: Vec::new(),
        clips: 1,
        tracks: 1,
        missing_media,
    };
    let offer = |app: &mut App, r| {
        (app.import_ui.report, app.import_ui.open, app.import_ui.taken) = (Some(r), true, false);
        app.take_clean_import();
    };
    offer(&mut app, report(1));
    assert!(app.import_ui.open && app.project.name != "From elsewhere", "a file is missing: the report asks");
    app.act(Action::AddText);
    offer(&mut app, report(0));
    app.take_clean_import();
    assert!(app.import_ui.open && app.import_ui.report.is_some() && app.project.name != "From elsewhere", "unsaved work is asked about");
    app.dirty = false;
    offer(&mut app, report(0));
    assert!(!app.import_ui.open && app.project.name == "From elsewhere");
}

/// #178: M is a marker on the timeline, whatever is selected; the clip's own is Add Marker on Clip. No panel opens.
#[test]
fn m_marks_the_timeline_and_the_clip_has_its_own_row() {
    let mut app = test_app("markers");
    app.act(Action::AddText);
    let clip = app.selection[0];
    app.playhead = 1.0;
    let shown = app.layout.is_visible(Pane::Markers);
    app.act(Action::AddMarker);
    assert_eq!((app.project.markers.len(), app.project.clip(clip).unwrap().markers.len()), (1, 0));
    assert_eq!(app.layout.is_visible(Pane::Markers), shown);
    assert!(toasts(&app).iter().any(|t| t.starts_with("Marker added")), "{:?}", toasts(&app));
    app.act(Action::AddClipMarker);
    assert_eq!((app.project.markers.len(), app.project.clip(clip).unwrap().markers.len()), (1, 1));
    app.act(Action::Undo);
    app.act(Action::Undo);
    assert_eq!(app.project.markers.len(), 0);
}

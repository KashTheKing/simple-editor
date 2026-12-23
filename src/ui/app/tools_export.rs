//! ---- ws:export-deliver ----
//! Delivery: the render queue drain (`App.export_queue`, one job at a time through the single
//! `App.export` slot), Quick Export (Ctrl+M: re-run `Settings.last_export`, else the first platform
//! tile), Render Selection (`App::request_prerender_range`), the bake pipeline (render the selected
//! clip(s) alone → optional ffmpeg filter → swap them onto the new asset, one undo, original kept) and
//! the 11 `export.*` / `markers.*` / `render.range` MCP tools. `frame_tick` is the FRAME_HOOKS entry,
//! `act` the ACT_HANDLERS one.

use super::feedback::{Toast, ToastKind};
use super::tools_helpers::*;
use super::*;
use crate::engine::convert::{self, BakeFilter};
use crate::mcp::tools::{ToolDef, ToolKind, ToolOutcome};
use crate::settings::ExportPresetRef;
use crate::ui::markers_ui::{self, MarkerFmt};

/// What a bake does to the rendered clip(s) before swapping them in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BakeKind {
    /// Effects/transform/speed flattened into a plain video asset.
    Render,
    /// + ffmpeg `deshake`.
    Stabilize,
    /// + speech denoise: Some(strength) = DeepFilterNet (the add-on), None = ffmpeg `afftdn`.
    Denoise(Option<f64>),
    /// + `setpts`/`minterpolate` at this speed factor (0.5 = half speed).
    SlowMo(f64),
    // ---- ws:mixed-footage ----
    /// Optical-flow frame-rate conversion of one clip at its speed: the clip is rendered at its SOURCE rate
    /// and normal speed (every real frame, nothing sampled), then `setpts`/`minterpolate` makes the project
    /// rate at the clip's speed. Offline, like every bake - never on the playback path.
    Flow(f64),
    // ---- ws:parity-preview-tools ----
    /// The SOURCE file through `hqdn3d` / `nlmeans` (`BakeFilter::DenoiseVideo`), then the clips swap
    /// to it keeping their effects, transform and trims (see `from_source`).
    DenoiseVideo { strength: u8, best: bool },
    /// The SOURCE file through `bwdif`, swapped the same way.
    Deinterlace,
}

impl BakeKind {
    fn label(self) -> &'static str {
        match self {
            BakeKind::Render => "Render in place",
            BakeKind::Stabilize => "Stabilize",
            BakeKind::Denoise(_) => "Denoise",
            BakeKind::SlowMo(_) => "Slow motion",
            BakeKind::Flow(_) => "Optical flow",
            BakeKind::DenoiseVideo { .. } => "Denoise video",
            BakeKind::Deinterlace => "Deinterlace",
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            BakeKind::Render => "baked",
            BakeKind::Stabilize => "stabilized",
            BakeKind::Denoise(_) => "denoised",
            BakeKind::SlowMo(_) => "slowmo",
            BakeKind::Flow(_) => "flow",
            BakeKind::DenoiseVideo { .. } => "clean",
            BakeKind::Deinterlace => "progressive",
        }
    }
    fn filter(self, fps: f64) -> Option<BakeFilter> {
        match self {
            BakeKind::Render => None,
            BakeKind::Stabilize => Some(BakeFilter::Stabilize),
            BakeKind::Denoise(_) => Some(BakeFilter::Denoise),
            BakeKind::SlowMo(f) | BakeKind::Flow(f) => Some(BakeFilter::SlowMo { factor: f, fps }),
            BakeKind::DenoiseVideo { strength, best } => Some(BakeFilter::DenoiseVideo { strength, best }),
            BakeKind::Deinterlace => Some(BakeFilter::Deinterlace),
        }
    }
    /// ws:parity-preview-tools: filters the clip's source file itself instead of a render of the clip.
    /// Deinterlacing must see the original fields (a render has already scaled / mixed them) and a
    /// cleanup belongs before the effects, so the clips keep their effects, transform, speed and trims
    /// and only their asset changes (`source_swap`). The new file has the source's exact timing.
    fn from_source(self) -> bool {
        matches!(self, BakeKind::DenoiseVideo { .. } | BakeKind::Deinterlace)
    }
    /// How much longer the baked file runs than the timeline span it came from.
    fn factor(self) -> f64 {
        match self {
            BakeKind::SlowMo(f) | BakeKind::Flow(f) => f.clamp(0.05, 1.0),
            _ => 1.0,
        }
    }
}

pub(crate) enum BakeStage {
    Render(Arc<Progress>),
    Filter(Arc<Progress>),
    // ---- ws:job-completion-hitches ----
    /// `media::probe` of the finished file on a worker (the ~100 ms ffprobe that used to run on the
    /// UI thread in `finish_bake`); the result lands in `BakeJob::probed`.
    Probe(Arc<Progress>),
}

/// One in-flight bake. Polled by `frame_tick`; `overall` is what an MCP `export.bake` caller waits on
/// (finished only once the swap has landed, so the reply sees the new asset).
pub(crate) struct BakeJob {
    stage: BakeStage,
    clip_ids: Vec<Id>,
    /// Earliest selected clip start - timeline time of the rendered file's t=0.
    t0: f64,
    tmp: PathBuf,
    out: PathBuf,
    kind: BakeKind,
    label: &'static str,
    overall: Arc<Progress>,
    // ---- ws:job-completion-hitches ----
    /// The probed output asset, written by the `BakeStage::Probe` worker and taken by `finish_bake`.
    probed: Arc<std::sync::Mutex<Option<Result<crate::model::Asset, String>>>>,
    // ---- ws:parity-preview-tools ----
    /// A source bake (`BakeKind::from_source`): the asset whose file was filtered.
    source: Option<Id>,
}

impl BakeJob {
    pub(crate) fn progress(&self) -> Arc<Progress> {
        match &self.stage {
            BakeStage::Render(p) | BakeStage::Filter(p) | BakeStage::Probe(p) => p.clone(),
        }
    }
    pub(crate) fn title(&self) -> String {
        let stage = match self.stage {
            BakeStage::Render(_) => "rendering",
            BakeStage::Filter(_) => "filtering",
            BakeStage::Probe(_) => "probing",
        };
        format!("{} · {stage} · {}", self.label, self.out.file_name().unwrap_or_default().to_string_lossy())
    }
}

/// `[earliest start, latest end)` of the given clips.
pub(crate) fn span(project: &Project, ids: &[Id]) -> Option<(f64, f64)> {
    let clips: Vec<&Clip> = ids.iter().filter_map(|&id| project.clip(id)).collect();
    let a = clips.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
    let b = clips.iter().map(|c| c.end()).fold(f64::NEG_INFINITY, f64::max);
    (a.is_finite() && b > a).then_some((a, b))
}

/// The project with only `ids` left on it, shifted so the earliest clip starts at 0 - what a bake
/// renders. Every other clip and every emptied track is dropped; transitions between two kept clips
/// survive (`tidy` prunes the rest); subtitles/in-out never bake in.
/// ponytail: a whole-project clone stripped down, not a scoped single-layer compositor mode - correct
/// today, wasteful on huge projects; a scoped render path in Compositor is the upgrade if profiled.
pub(crate) fn isolated_project(base: &Project, ids: &[Id]) -> Option<Project> {
    let (t0, _) = span(base, ids)?;
    let mut p = base.clone();
    for t in &mut p.tracks {
        t.clips.retain(|c| ids.contains(&c.id));
        for c in &mut t.clips {
            c.start -= t0;
        }
    }
    p.tracks.retain(|t| !t.clips.is_empty());
    p.tidy();
    p.in_point = None;
    p.out_point = None;
    p.subtitles.clear();
    p.preview_bg = crate::model::BackgroundMode::Black;
    Some(p)
}

/// Why `ids` can't be baked as a unit, if they can't: an adjustment clip alone renders nothing
/// meaningful, and a node graph pulling another (unselected) clip's layer would silently diverge from
/// the visible composite.
pub(crate) fn bake_refusal(project: &Project, ids: &[Id]) -> Option<String> {
    for &id in ids {
        let Some(c) = project.clip(id) else { return Some(format!("no such clip {id}")) };
        if c.kind == ClipKind::Adjustment {
            return Some("Adjustment clips can't be baked alone - they only affect what is below them".into());
        }
        if let Some(g) = &c.graph {
            if g.nodes.iter().any(|n| matches!(n.kind, NodeKind::Clip(other) if !ids.contains(&other))) {
                return Some(format!("'{}' has a node graph reading another clip - select that clip too", c.name));
            }
        }
    }
    None
}

/// Point `clip_id` at the baked asset: a fresh clip at the same place/length/link/label/markers, with
/// effects, graph, mask, transform, speed and fades flattened away (they're in the pixels now) and
/// `src_in` = where its timeline start falls in the rendered file (scaled by a slow-mo factor).
/// ponytail: a local, container-agnostic field-set - swap to trim-model's `Project::replace_clip`
/// once its link-pair semantics are what a bake needs; one call site.
pub(crate) fn swap_clip_asset(project: &mut Project, clip_id: Id, new_asset: Id, t0: f64, factor: f64) -> bool {
    let Some(c) = project.clip_mut(clip_id) else { return false };
    let kind = if c.kind == ClipKind::Audio { ClipKind::Audio } else { ClipKind::Video };
    let mut fresh = Clip::new(c.id, kind, c.name.clone(), c.start, c.duration);
    fresh.link = c.link;
    fresh.label = c.label;
    fresh.bus = c.bus;
    fresh.markers = std::mem::take(&mut c.markers);
    fresh.audio_role = c.audio_role;
    fresh.keep_pitch = c.keep_pitch;
    fresh.asset = new_asset;
    fresh.src_in = ((c.start - t0) / factor.max(1e-6)).max(0.0);
    *c = fresh;
    true
}

/// `<dir>/<stem>.<ext>`, or `<stem>_2.<ext>`, … - never an existing file.
pub(crate) fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    p
}

/// The next queued job, if the export slot is free - the pure half of `frame_tick`'s drain.
pub(crate) fn next_queued<T>(queue: &mut std::collections::VecDeque<T>, slot_free: bool) -> Option<T> {
    if slot_free {
        queue.pop_front()
    } else {
        None
    }
}

/// Does delivery need the frame loop running? Only while something is queued or baking - an idle
/// editor with nothing to do must request no repaint from here.
pub(crate) fn wants_repaint(queued: usize, baking: usize) -> bool {
    queued > 0 || baking > 0
}

/// What Quick Export re-runs: the last export, else an mp4 at the project's size with the Export pane's
/// quality (ws:export-size: it used to fall back to Max quality, a file 3-4x the size).
pub(crate) fn quick_target(settings: &Settings) -> Result<ExportPresetRef, &'static str> {
    Ok(settings.last_export.clone().unwrap_or(ExportPresetRef::Custom { ext: "mp4".into(), width: 0, height: 0 }))
}

/// Build the `ExportChoice` a target describes, plus a short label for the toast. `settings` is
/// cloned on purpose: a tile's crf/loudnorm apply to this export, not to the user's saved settings.
pub(crate) fn quick_choice(
    target: &ExportPresetRef,
    project: &Project,
    settings: &Settings,
    out_path: PathBuf,
) -> Result<(export_ui::ExportChoice, String), String> {
    let mut st =
        export_ui::ExportUi { preset: "project".into(), custom: (project.width, project.height), ..Default::default() };
    let mut s = settings.clone();
    let label = match target {
        ExportPresetRef::Preset(name) => {
            // built-ins, platform tiles and the user's own presets alike
            let p = s.export_preset(name).ok_or_else(|| format!("no export preset '{name}'"))?;
            export_ui::apply_preset(&mut st, &mut s, &p);
            p.name.clone()
        }
        ExportPresetRef::Custom { ext, width, height } => {
            if *width > 0 && *height > 0 {
                st.preset = "custom".into();
                st.custom = (*width, *height);
            }
            st.ext = ext.clone();
            format!("{ext} · {}", if *width > 0 { format!("{width}×{height}") } else { "project size".into() })
        }
    };
    Ok((export_ui::build_choice(&st, project, &s, out_path), label))
}

/// Default output folder for a Quick Export / bake: beside the project file, else beside the source
/// video, else the download folder.
pub(super) fn default_out_dir(app: &App) -> PathBuf {
    app.project_path
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| app.project.source_video.as_ref().and_then(|s| crate::paths::folder(s)))
        .unwrap_or_else(|| app.download_dir())
}

/// Quick Export: re-run `target` (default: `quick_target`) to `path` (default: a fresh file beside the
/// project). Starts now, or - with an export already running - joins the queue.
/// Returns the started job, or None when it was queued (or refused with a toast).
pub(crate) fn quick_export(
    app: &mut App,
    target: Option<ExportPresetRef>,
    path: Option<PathBuf>,
) -> Result<Option<(Arc<Progress>, PathBuf)>, String> {
    if app.timeline_is_empty() {
        return Err("Nothing to export - the timeline is empty".into());
    }
    if media::ffpipe::ffmpeg_exe().is_none() {
        return Err(crate::media::ffpipe::missing("ffmpeg.exe not found").into());
    }
    let target = match target {
        Some(t) => t,
        None => quick_target(&app.settings).map_err(str::to_string)?,
    };
    let project = app.export_project();
    let out = match path {
        Some(p) => p,
        None => {
            let (suffix, ext) = match &target {
                ExportPresetRef::Preset(name) => {
                    let ext = app.settings.export_preset(name).map(|p| p.ext).unwrap_or_else(|| "mp4".into());
                    (export_ui::slug(name), ext)
                }
                ExportPresetRef::Custom { ext, .. } => ("edit".into(), ext.clone()),
            };
            let (dir, stem) = (default_out_dir(app), format!("{}_{suffix}", project.name));
            match crate::engine::export::sequence_ext(&ext) {
                // ws:gap-alpha-export: a preset saved with a sequence format writes into a fresh folder
                Some(fext) => {
                    let (mut name, mut n) = (stem.clone(), 2);
                    while dir.join(&name).exists() {
                        name = format!("{stem}_{n}");
                        n += 1;
                    }
                    crate::engine::export::sequence_path(&dir, &name, fext)
                }
                None => unique_path(&dir, &stem, &ext),
            }
        }
    };
    let (choice, label) = quick_choice(&target, &project, &app.settings, out.clone())?;
    if app.export.is_some() || !app.bake_jobs.is_empty() {
        if files::refuses_source(&app.project, &choice.opts.out_path) {
            return Err(crate::hotkeys::words("That file is a source of this project - use Overwrite Original Video (Ctrl+S) instead").into());
        }
        app.export_queue.push_back(choice);
        app.toast(format!("Quick Export queued ({label}) - {} waiting", app.export_queue.len()));
        return Ok(None);
    }
    let prog = app.start_export_choice(choice).ok_or("Export could not start")?;
    app.toast(format!("Quick Export: {label} → {}", out.file_name().unwrap_or_default().to_string_lossy()));
    Ok(Some((prog, out)))
}

/// Start a bake of `ids` (expanded through links). Stage 1 renders the isolated clips with the same
/// export path everything else uses; `frame_tick` runs stage 2 (filter) and the swap.
pub(crate) fn start_bake(app: &mut App, ids: &[Id], kind: BakeKind) -> Result<(Arc<Progress>, PathBuf), String> {
    if media::ffpipe::ffmpeg_exe().is_none() {
        return Err(crate::media::ffpipe::missing("ffmpeg.exe not found").into());
    }
    if app.export.is_some() || !app.bake_jobs.is_empty() {
        return Err("An export or bake is already running - try again when it finishes".into());
    }
    let ids = app.project.expand_links(ids);
    if ids.is_empty() {
        return Err("Select a clip first".into());
    }
    if kind.from_source() {
        return start_source_bake(app, ids, kind);
    }
    // the live project, not `export_project()`: a bake inside an open sequence renders that sequence's
    // own tracks, which is where the selected ids live
    let base = app.project.clone();
    if let Some(why) = bake_refusal(&base, &ids) {
        return Err(why);
    }
    let mut iso = isolated_project(&base, &ids).ok_or("Nothing to bake")?;
    // ws:mixed-footage: optical flow renders the source's own frames (its rate, normal speed) for minterpolate
    let flow_fps = match kind {
        BakeKind::Flow(_) => flow_source(&mut iso, ids[0]),
        _ => None,
    };
    let (t0, _) = span(&base, &ids).ok_or("Nothing to bake")?;
    let first = base.clip(ids[0]).ok_or("no such clip")?;
    let (dir, stem) = base
        .asset(first.asset)
        .map(|a| Path::new(&a.path))
        .and_then(|p| Some((p.parent()?.to_path_buf(), p.file_stem()?.to_string_lossy().into_owned())))
        .unwrap_or_else(|| (default_out_dir(app), first.name.clone()));
    let out = unique_path(&dir, &format!("{stem}_{}", kind.suffix()), "mp4");
    let tmp = if kind.filter(base.fps).is_some() {
        out.with_file_name(format!(".{}.bake-tmp.mp4", out.file_stem().unwrap_or_default().to_string_lossy()))
    } else {
        out.clone()
    };
    app.player.pause();
    let mut opts = app.export_opts(tmp.clone());
    opts.loudnorm = false; // a bake is a picture/sound replacement, not a delivery master
    opts.audio = export::AudioLayout::Mix; // ws:export-audio-tracks: and never carries stems
    if flow_fps.is_some() {
        opts.fps = flow_fps; // ws:mixed-footage
    }
    let prog = export::start_export(iso, opts, app.text.clone());
    let overall = Progress::new();
    overall.set(0.0, kind.label());
    app.bake_jobs.push(BakeJob {
        stage: BakeStage::Render(prog),
        clip_ids: ids,
        t0,
        tmp,
        out: out.clone(),
        kind,
        label: kind.label(),
        overall: overall.clone(),
        probed: Arc::default(),
        source: None,
    });
    Ok((overall, out))
}

// ---- ws:mixed-footage ----
/// Make `iso`'s clip `id` play its source window at normal speed and return the source's frame rate - what
/// an optical-flow bake renders before `minterpolate` (None: no rate known, it renders at the project's).
pub(crate) fn flow_source(iso: &mut Project, id: Id) -> Option<f64> {
    let fps = iso.clip(id).and_then(|c| iso.asset(c.asset)).map(|a| a.fps).filter(|f| *f > 1.0)?;
    let c = iso.clip_mut(id)?;
    c.speed_curve = crate::model::a1();
    c.set_speed(1.0);
    Some(crate::model::snap_fps(fps))
}

// ---- ws:parity-preview-tools ----
/// The one video asset a source bake filters: every selected video clip must play the same video file
/// (a source bake changes the file under the clips, so two files would be two bakes). Pure, for tests.
pub(crate) fn source_bake_target(project: &Project, ids: &[Id]) -> Result<Id, String> {
    let mut found: Option<Id> = None;
    for &id in ids {
        let Some(c) = project.clip(id) else { return Err(format!("no such clip {id}")) };
        if c.kind != ClipKind::Video {
            continue;
        }
        match found {
            Some(a) if a != c.asset => return Err("Select clips of one video file - each file is its own bake".into()),
            _ => found = Some(c.asset),
        }
    }
    let aid = found.ok_or("Select a video clip")?;
    let a = project.asset(aid).ok_or("The clip has no media")?;
    if a.kind != ClipKind::Video || a.html.is_some() || a.path.is_empty() || media::proxy::is_stacked(Path::new(&a.path)) {
        return Err(format!("'{}' is not a video file this can clean up", a.name()));
    }
    Ok(aid)
}

/// Start a source bake: the asset's file through the filter (no render stage), probed, then swapped
/// under the selected video clips by `source_swap`.
fn start_source_bake(app: &mut App, ids: Vec<Id>, kind: BakeKind) -> Result<(Arc<Progress>, PathBuf), String> {
    let aid = source_bake_target(&app.project, &ids)?;
    let src = PathBuf::from(&app.project.asset(aid).ok_or("no media")?.path);
    if !src.exists() {
        return Err(format!("{} is offline - relink it first", src.display()));
    }
    let dir = src.parent().map(Path::to_path_buf).unwrap_or_else(|| default_out_dir(app));
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let out = unique_path(&dir, &format!("{stem}_{}", kind.suffix()), "mp4");
    let filter = kind.filter(app.project.fps).ok_or("no filter")?;
    let s = &app.settings;
    let p = convert::start_bake_filter(src, out.clone(), filter, s.encoder.clone(), s.crf, s.preset.clone());
    let overall = Progress::new();
    overall.set(0.0, kind.label());
    let t0 = span(&app.project, &ids).map_or(0.0, |(a, _)| a);
    app.bake_jobs.push(BakeJob {
        stage: BakeStage::Filter(p),
        clip_ids: ids,
        t0,
        tmp: out.clone(),
        out: out.clone(),
        kind,
        label: kind.label(),
        overall: overall.clone(),
        probed: Arc::default(),
        source: Some(aid),
    });
    Ok((overall, out))
}

/// Point the video clips among `clip_ids` that play `old` at the filtered copy of its file. Unlike
/// `bake_swap` nothing is flattened: the copy has the same timing, so effects, transform, speed, fades
/// and trims stay as they are. The new asset inherits the old one's master effects, folder, tags and
/// subclip range; the old asset stays in the library. Linked audio keeps playing the original. Rolls
/// back (no orphan asset) when none of the clips is left.
pub(crate) fn source_swap(
    project: &mut Project,
    before: &str,
    clip_ids: &[Id],
    mut asset: crate::model::Asset,
    old: Id,
) -> Result<usize, String> {
    if let Some(o) = project.asset(old) {
        asset.effects = o.effects.clone();
        asset.folder = o.folder.clone();
        asset.tags = o.tags.clone();
        asset.label = o.label;
        asset.range = o.range;
    }
    let aid = project.add_asset(asset);
    let mut n = 0;
    for &id in clip_ids {
        if let Some(c) = project.clip_mut(id).filter(|c| c.asset == old && c.kind == ClipKind::Video) {
            c.asset = aid;
            n += 1;
        }
    }
    if n == 0 {
        if let Some(p) = super::mcp_exec::rollback_project(before) {
            *project = p;
        }
        return Err("the clips are no longer on the timeline".into());
    }
    Ok(n)
}

/// A bake picked from a menu: start it and say where it goes (or why it could not start).
pub(crate) fn bake_from_menu(app: &mut App, kind: BakeKind) {
    let ids = app.selection.clone();
    match start_bake(app, &ids, kind) {
        Ok((_, out)) => {
            app.toast(format!("{} → {}", kind.label(), out.file_name().unwrap_or_default().to_string_lossy()))
        }
        Err(e) => app.toast(e),
    }
}

/// A bake stage finished: fail out, start the filter stage, or swap the clips onto the new asset.
fn advance_bake(app: &mut App, mut job: BakeJob) {
    let prog = job.progress();
    if let Some(e) = prog.error() {
        // a source bake writes straight to `out` (tmp == out): a failed / cancelled one leaves a partial file
        if job.tmp != job.out || job.source.is_some() && !matches!(job.stage, BakeStage::Probe(_)) {
            let _ = std::fs::remove_file(&job.tmp);
        }
        let msg =
            if prog.is_cancelled() { format!("{} cancelled", job.label) } else { format!("{} failed: {e}", job.label) };
        app.push_toast(Toast::new(msg.clone()).kind(ToastKind::Error));
        job.overall.finish(Some(msg));
        return;
    }
    // ---- ws:addon-deepfilternet ---- the Denoise bake through DeepFilterNet: picture copied, sound cleaned
    if let (BakeStage::Render(_), BakeKind::Denoise(Some(strength))) = (&job.stage, job.kind) {
        let (src, out) = (job.tmp.clone(), job.out.clone());
        let p = export::spawn_job("denoise-bake", move |p| crate::engine::deepfilter::remux(&src, &out, strength, p));
        job.overall.set(0.5, "Cleaning speech…");
        job.stage = BakeStage::Filter(p);
        app.bake_jobs.push(job);
        return;
    }
    if matches!(job.stage, BakeStage::Render(_)) {
        if let Some(filter) = job.kind.filter(app.project.fps) {
            let s = &app.settings;
            let p = convert::start_bake_filter(
                job.tmp.clone(),
                job.out.clone(),
                filter,
                s.encoder.clone(),
                s.crf,
                s.preset.clone(),
            );
            job.overall.set(0.5, "Filtering…");
            job.stage = BakeStage::Filter(p);
            app.bake_jobs.push(job);
            return;
        }
    }
    if !matches!(job.stage, BakeStage::Probe(_)) {
        if job.tmp != job.out {
            let _ = std::fs::remove_file(&job.tmp);
        }
        // ---- ws:job-completion-hitches ----
        // last ffmpeg pass done: probe the file on a worker (spawn_job = catch_unwind, MF objects
        // created and dropped on that thread - never shared), then come back through frame_tick
        let (out, backend, probed) = (job.out.to_string_lossy().into_owned(), app.backend(), job.probed.clone());
        let p = export::spawn_job("bake-probe", move |_| {
            let r = media::probe(&out, backend);
            *probed.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            Ok(())
        });
        job.overall.set(0.9, "Probing…");
        job.stage = BakeStage::Probe(p);
        app.bake_jobs.push(job);
        return;
    }
    match finish_bake(app, &job) {
        Ok(n) => {
            let name = job.out.file_name().unwrap_or_default().to_string_lossy().into_owned();
            app.push_toast(
                Toast::with_folder(
                    format!("{}: {n} clip(s) now play {name} (original kept in the library)", job.label),
                    job.out.clone(),
                )
                .kind(ToastKind::Success)
                .undo(Action::Undo),
            );
            job.overall.set(1.0, "Done");
            job.overall.finish(None);
        }
        Err(e) => {
            app.push_toast(Toast::new(format!("{} failed: {e}", job.label)).kind(ToastKind::Error));
            job.overall.finish(Some(e));
        }
    }
}

/// "Convert to HTML Layer": the selected shape clips become ONE HTML layer holding an inline SVG
/// (logos, badges), cropped to their bounds, placed where they were, spanning their times. The
/// shapes' look at their own start is kept (keyframes are not carried over). One undo step.
fn shapes_to_html(app: &mut App, ids: &[Id]) -> Result<usize, String> {
    use crate::engine::shapes;
    let p = &app.project;
    // bottom track first, so later (higher) tracks paint on top as in the timeline
    let mut found: Vec<(usize, &crate::model::Clip)> = Vec::new();
    for (ti, tr) in p.tracks.iter().enumerate() {
        for c in &tr.clips {
            if ids.contains(&c.id) && c.shape.is_some() {
                found.push((ti, c));
            }
        }
    }
    if found.is_empty() {
        return Err("Select one or more shape clips".into());
    }
    let vids = p.video_tracks();
    found.sort_by_key(|(ti, _)| std::cmp::Reverse(vids.iter().position(|v| v == ti).unwrap_or(0)));
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let (mut t0, mut t1) = (f64::MAX, f64::MIN);
    let mut body = String::new();
    for (_, c) in &found {
        let st = c.shape.as_ref().unwrap();
        let (cx, cy) = (c.x.value as f32, c.y.value as f32);
        let k = c.scale.value as f32;
        let (sx, sy) = (k * c.scale_x.value as f32, k * c.scale_y.value as f32);
        let rot = c.rotation.value as f32;
        let (lw, lh) = shapes::ShapeRasterizer::size(st, 0.0);
        let (hw, hh) = (lw * sx.abs() * 0.5, lh * sy.abs() * 0.5);
        let (sn, cs) = rot.to_radians().sin_cos();
        let (ex, ey) = (hw * cs.abs() + hh * sn.abs(), hw * sn.abs() + hh * cs.abs());
        x0 = x0.min(cx - ex);
        x1 = x1.max(cx + ex);
        y0 = y0.min(cy - ey);
        y1 = y1.max(cy + ey);
        t0 = t0.min(c.start);
        t1 = t1.max(c.start + c.duration);
        body += &format!(
            "  <g transform=\"translate({cx:.2} {cy:.2}) rotate({rot:.2}) scale({sx:.4} {sy:.4})\" opacity=\"{:.3}\">{}</g>
",
            c.opacity.value,
            shapes::svg(st, 0.0)
        );
    }
    let pad = 4.0;
    let (x0, y0, x1, y1) = (x0 - pad, y0 - pad, x1 + pad, y1 + pad);
    let (bw, bh) = (x1 - x0, y1 - y0);
    let k = crate::engine::html::scale_for(p.width, p.height) as f32;
    let even = |v: f32| (((v / k).ceil() as u32 + 1) & !1).clamp(2, 3840);
    let (cw, ch) = (even(bw), even(bh));
    let html_src = format!(
        "<!doctype html>
<html><head><title>Shapes</title>
<meta name=\"se:size\" content=\"{cw}x{ch}\">
         <meta name=\"se:duration\" content=\"{:.2}\">
<style>html,body{{margin:0;overflow:hidden;background:transparent}}         svg{{display:block;width:100vw;height:100vh}}</style></head>
<body>
         <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0:.2} {y0:.2} {bw:.2} {bh:.2}\" preserveAspectRatio=\"xMidYMid meet\">
{body}</svg>
</body></html>
",
        (t1 - t0).clamp(0.5, 60.0)
    );
    let n = found.len();
    let gone: Vec<Id> = found.iter().map(|(_, c)| c.id).collect();
    let before = app.project.to_json();
    let id = app.add_html_clip(&html_src, Some("Shapes"), Some(t0), Some(t1 - t0), &[])?;
    for tr in app.project.tracks.iter_mut() {
        tr.clips.retain(|c| !gone.contains(&c.id));
    }
    if let Some(c) = app.project.clip_mut(id) {
        c.x.value = ((x0 + x1) * 0.5) as f64;
        c.y.value = ((y0 + y1) * 0.5) as f64;
    }
    app.selection = vec![id];
    app.push_undo_labeled(before, "Convert to HTML Layer");
    app.after_edit();
    Ok(n)
}

/// Render in Place for HTML layers: their render is already a video file (transparency kept), so no
/// export runs - the file (H.264, stacked when it has transparency) is copied beside the project and each selected
/// clip's asset becomes a plain video asset of it, effects and keyframes untouched. One undo step.
/// None = the selection is not all rendered HTML layers (the normal bake handles it).
fn html_to_video(app: &mut App, ids: &[Id]) -> Option<Result<usize, String>> {
    let ids = app.project.expand_links(ids);
    let mut assets: Vec<Id> = Vec::new();
    for &id in &ids {
        let a = app.project.clip(id).and_then(|c| app.project.asset(c.asset))?;
        a.html.as_ref()?;
        if !assets.contains(&a.id) {
            assets.push(a.id);
        }
    }
    if assets.is_empty() {
        return None;
    }
    let dir = default_out_dir(app);
    let mut fresh: Vec<(Id, crate::model::Asset)> = Vec::new();
    for aid in assets {
        let a = app.project.asset(aid)?;
        let src = Path::new(&a.path);
        let name = src.file_name().unwrap_or_default().to_string_lossy();
        if name == "pending.png" || crate::engine::html::is_interim(src) || !src.exists() {
            return Some(Err(format!("'{}' is still rendering - try again when it is done", a.name())));
        }
        let stem: String = a.name().chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        // a render with transparency keeps its stacked suffix, so the copy still decodes with alpha
        let ext = if media::proxy::is_stacked(src) {
            "stacked.mp4".into()
        } else {
            src.extension().unwrap_or_default().to_string_lossy().into_owned()
        };
        let out = unique_path(&dir, &format!("{stem}_html"), &ext);
        if let Err(e) = std::fs::copy(src, &out) {
            return Some(Err(format!("copy to {}: {e}", out.display())));
        }
        let mut v = a.clone();
        v.html = None;
        v.path = out.to_string_lossy().into_owned();
        fresh.push((aid, v));
    }
    let before = app.project.to_json();
    let mut n = 0;
    for (old, asset) in fresh {
        let new = app.project.add_asset(asset);
        for &id in &ids {
            if let Some(c) = app.project.clip_mut(id).filter(|c| c.asset == old) {
                c.asset = new;
                n += 1;
            }
        }
    }
    app.push_undo_labeled(before, "Render HTML in place");
    app.after_edit();
    Some(Ok(n))
}

/// The pure "add the probed asset, point clips at it, roll back if none survived" half of
/// `finish_bake` - no live `App` needed, so a test can exercise the exact rollback path taken when
/// every target clip vanished while the (async, minutes-long) bake was rendering. `add_asset` mutates
/// `project` immediately; without the rollback here, a bake that finds nothing left to swap onto would
/// leave that probed asset permanently orphaned in the library - no undo entry, `dirty` never set.
/// Mirrors `mcp_exec.rs`'s `snapshot_if_mutate`/`rollback_project` split (same "a failed mutate must be
/// a no-op" idiom used everywhere else in this codebase).
pub(crate) fn bake_swap(
    project: &mut Project,
    before: &str,
    clip_ids: &[Id],
    asset: crate::model::Asset,
    t0: f64,
    factor: f64,
) -> Result<usize, String> {
    let aid = project.add_asset(asset);
    let n = clip_ids.iter().filter(|&&id| swap_clip_asset(project, id, aid, t0, factor)).count();
    if n == 0 {
        if let Some(p) = super::mcp_exec::rollback_project(before) {
            *project = p;
        }
        return Err("the clips are no longer on the timeline".into());
    }
    Ok(n)
}

/// Import the rendered file as an asset and re-point the clips - one labelled undo step. The asset was
/// probed by the `BakeStage::Probe` worker; nothing here touches ffprobe (`finish_bake_never_calls_media_probe`).
fn finish_bake(app: &mut App, job: &BakeJob) -> Result<usize, String> {
    let asset = take_probed(&job.probed)?;
    let before = app.project.to_json();
    let n = match job.source {
        Some(old) => source_swap(&mut app.project, &before, &job.clip_ids, asset, old)?,
        None => bake_swap(&mut app.project, &before, &job.clip_ids, asset, job.t0, job.kind.factor())?,
    };
    app.push_undo_labeled(before, job.label);
    app.after_edit();
    Ok(n)
}

/// What the probe worker left behind; `None` (it panicked before writing) reads as a probe error.
pub(crate) fn take_probed(
    holder: &std::sync::Mutex<Option<Result<crate::model::Asset, String>>>,
) -> Result<crate::model::Asset, String> {
    holder.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_else(|| Err("probe crashed".into()))
}

/// FRAME_HOOKS: pop the next queued export once the slot is free (re-checking the source-overwrite
/// refusal at pop time, inside `start_export_choice`), and step every bake job.
pub(super) fn frame_tick(app: &mut App, ctx: &egui::Context) {
    let free = app.export.is_none() && app.bake_jobs.is_empty();
    if let Some(choice) = next_queued(&mut app.export_queue, free) {
        app.start_export_choice(choice);
        ctx.request_repaint();
    }
    let mut i = 0;
    while i < app.bake_jobs.len() {
        if app.bake_jobs[i].progress().is_done() {
            let job = app.bake_jobs.remove(i);
            advance_bake(app, job);
        } else {
            i += 1;
        }
    }
    if wants_repaint(app.export_queue.len(), app.bake_jobs.len()) {
        app.animate_until(ctx, Instant::now() + Duration::from_millis(150));
    }
}

/// The current in/out span, else the selection's span.
fn selection_span(app: &App) -> Option<(f64, f64)> {
    match (app.project.in_point, app.project.out_point) {
        (None, None) => span(&app.project, &app.selection),
        (a, b) => {
            let (a, b) = (a.unwrap_or(0.0), b.unwrap_or_else(|| app.project.duration()));
            (b > a).then_some((a, b))
        }
    }
}

// ---- ws:pages ----
/// PANE_DRAWERS entry: the Export pane (the Export window's body until ws:pages). Export… starts right
/// away; Add to Queue joins the render queue (the Jobs pane beside it on the Export page).
pub(super) fn draw_pane(app: &mut App, ui: &mut egui::Ui, pane: Pane) -> bool {
    if pane != Pane::Export {
        return false;
    }
    app.detect_encoders_once();
    // the export always renders the MAIN timeline - show its size/lossless state, not the open sequence's
    let main = app.project.editing.is_some().then(|| app.export_project());
    // ws:zones-markers: Export each section, above the body (which fills whatever is left of the pane)
    super::tools_zones::sections_row(app, ui);
    let (choice, edited) = {
        let App { project, settings, export_ui: st, encoders, export, undo, redo, .. } = app;
        // the project settings form edits the live project (one undo step per change, like the Inspector)
        let mut push = |p: &Project| super::push_undo_json(undo, redo, p.to_json());
        export_ui::body(ui, st, project, main.as_ref(), settings, encoders, export.is_some(), &mut push)
    };
    if edited {
        app.after_edit();
    }
    size_probe_tick(app, main);
    match choice {
        Some((c, false)) => {
            app.start_export_choice(c);
        }
        // the source-overwrite refusal runs again at pop time (start_export_choice); here it just saves
        // the user a wait
        Some((c, true)) if files::refuses_source(&app.project, &c.opts.out_path) => {
            app.toast(crate::hotkeys::words("That file is a source of this project - use Overwrite Original Video (Ctrl+S) instead"));
        }
        Some((c, true)) => {
            app.export_queue.push_back(c);
            let n = app.export_queue.len();
            app.toast(format!("Added to the render queue ({n} waiting)"));
        }
        None => {}
    }
    true
}

// ---- ws:export-size ----
/// Keep the Export pane's measured size estimate current (`engine::size_probe`): re-measured when the
/// settings or the project change; not while an export runs, for a lossless cut, or in Target size
/// mode (whose size is the target).
fn size_probe_tick(app: &App, main: Option<Project>) {
    use crate::engine::size_probe;
    let st = &app.export_ui;
    if app.export.is_some() || st.lossless || app.settings.export_target_bytes().is_some() || app.timeline_is_empty() {
        return;
    }
    let ext = if st.ext.is_empty() { "mp4" } else { st.ext.as_str() };
    let project = main.as_ref().unwrap_or(&app.project);
    let mut c = export_ui::build_choice(st, project, &app.settings, format!("estimate.{ext}").into());
    let rev = format!("{}:{}:{:?}", app.undo.len(), app.redo.len(), app.undo.last().map(|e| e.at));
    if size_probe::current(&size_probe::key(&c.opts), &rev) {
        return;
    }
    c.opts.frames = app.export_frames();
    size_probe::request(rev, project, &c.opts, &app.text);
}

/// The palette's "Quick export": the save dialog (the Export pane's remembered folder and name), then
/// the Export pane's current settings - started now, or queued behind a running export. The file opens
/// in the media player when it is done, like every Quick Export.
pub(super) fn quick_export_pane(app: &mut App) {
    if app.ffmpeg_missing() || app.timeline_is_empty() {
        return;
    }
    app.detect_encoders_once();
    let main = app.project.editing.is_some().then(|| app.export_project());
    let choice = {
        let App { project, settings, export_ui: st, .. } = app;
        export_ui::quick_pick(st, main.as_ref().unwrap_or(project), settings)
    };
    let Some(c) = choice else { return };
    if files::refuses_source(&app.project, &c.opts.out_path) {
        app.toast(crate::hotkeys::words("That file is a source of this project - use Overwrite Original Video (Ctrl+S) instead"));
        return;
    }
    let out = c.opts.out_path.clone();
    if app.export.is_some() || !app.bake_jobs.is_empty() {
        app.export_queue.push_back(c);
        let n = app.export_queue.len();
        app.toast(format!("Added to the render queue ({n} waiting)"));
    } else if app.start_export_choice(c).is_some() {
        app.quick_open = Some(out);
    }
}

pub(super) fn act(app: &mut App, a: Action) -> bool {
    match a {
        Action::QuickExport => {
            if let Err(e) = quick_export(app, None, None) {
                app.toast(e);
            }
            true
        }
        Action::RenderSelection => {
            match selection_span(app) {
                Some((a, b)) => match app.request_prerender_range(a, b) {
                    Ok(()) => app.toast(format!("Pre-rendering {a:.1}–{b:.1} s")),
                    Err(e) => app.toast(e),
                },
                None => app.toast("Set In/Out points or select clips to render"),
            }
            true
        }
        Action::BakeSelection => {
            let ids = app.selection.clone();
            match html_to_video(app, &ids) {
                Some(Ok(n)) => {
                    app.toast(format!("{n} HTML layer{} now a plain video", if n == 1 { " is" } else { "s are" }));
                    return true;
                }
                Some(Err(e)) => {
                    app.toast(e);
                    return true;
                }
                None => {}
            }
            match start_bake(app, &ids, BakeKind::Render) {
                Ok((_, out)) => {
                    app.toast(format!("Rendering in place → {}", out.file_name().unwrap_or_default().to_string_lossy()))
                }
                Err(e) => app.toast(e),
            }
            true
        }
        Action::ShapesToHtml => {
            let ids = app.selection.clone();
            match shapes_to_html(app, &ids) {
                Ok(n) => app.toast(format!("{n} shape{} now one HTML layer", if n == 1 { " is" } else { "s are" })),
                Err(e) => app.toast(e),
            }
            true
        }
        Action::ExportMarkers => {
            match markers_ui::export_markers_dialog(&app.project, MarkerFmt::Csv) {
                Ok(Some(p)) => app.toast_with_folder("Markers exported", p),
                Ok(None) => {}
                Err(e) => app.toast(format!("Markers export failed: {e}")),
            }
            true
        }
        _ => false,
    }
}

fn bake_tool(app: &mut App, args: &Value, kind: BakeKind) -> Result<ToolOutcome, String> {
    let ids = req(arg_ids(args, "clip_ids"), "clip_ids")?;
    start_bake(app, &ids, kind).map(|(p, out)| ToolOutcome::Job(p, out))
}

/// ws:parity-preview-tools: `export.denoise_video`'s strength name as `BakeFilter::DenoiseVideo`'s step.
fn denoise_strength(s: Option<&str>) -> Result<u8, String> {
    match s {
        Some("light") => Ok(0),
        None | Some("medium") => Ok(1),
        Some("strong") => Ok(2),
        Some(o) => Err(format!("unknown strength '{o}' (light | medium | strong)")),
    }
}

/// "#rrggbb" / "rrggbb" → [r, g, b] (a preset card's colour from MCP).
fn hex_rgb(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "export.presets",
        desc: "List every export preset card in order: the 2 built-ins (project size; max quality / fast preview), the platform tiles, then the user's own. width/height 0 = the project's size; kind = builtin | platform | custom.",
        args: &[],
        kind: ToolKind::Read,
        run: |app, _| {
            let s = &app.settings;
            let kind = |name: &str| {
                if export::is_builtin_preset(name) {
                    "builtin"
                } else if s.export_presets.iter().any(|p| p.name == name) {
                    "platform"
                } else {
                    "custom"
                }
            };
            let list: Vec<Value> = s
                .all_export_presets()
                .iter()
                .map(|p| {
                    json!({"name": p.name, "kind": kind(&p.name), "ext": p.ext, "width": p.width, "height": p.height,
                        "crf": p.crf, "quality_percent": export::quality_percent_from_crf(p.crf), "loudnorm": p.loudnorm,
                        "encoder": if p.encoder.is_empty() { "auto" } else { p.encoder.as_str() },
                        "speed": if p.speed.is_empty() { "balanced" } else { p.speed.as_str() },
                        "audio": p.audio, "icon": p.icon,
                        "color": p.color.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")),
                        "selected": app.export_ui.tile.as_deref() == Some(p.name.as_str())})
                })
                .collect();
            Ok(ToolOutcome::Done(json!(list)))
        },
    },
    ToolDef {
        name: "export.preset_save",
        desc: "Save the Export pane's current settings (size, format, quality, encoder, speed, audio) as a custom preset card; Quick Export finds it by name too. Overwrites a custom preset of the same name; built-in and platform names are refused.",
        args: &[
            "name:string:true:",
            "icon:string:false:brand (youtube, youtubeshorts, tiktok, instagram, x, facebook, vimeo, twitch) or glyph (bookmark, star, bolt, ...)",
            "color:string:false:#rrggbb card accent",
        ],
        kind: ToolKind::Ui,
        run: |app, args| {
            let name = req(arg_str(args, "name"), "name")?.trim().to_string();
            let project = app.export_project();
            if app.export_ui.preset.is_empty() {
                app.export_ui.preset = "project".into();
                app.export_ui.custom = (project.width, project.height);
            }
            let mut p = export_ui::current_as_preset(&app.export_ui, &app.settings, &project, &name);
            p.icon = arg_str(args, "icon").unwrap_or("bookmark").to_string();
            p.color = match arg_str(args, "color") {
                Some(c) => Some(hex_rgb(c).ok_or_else(|| format!("color: '{c}' is not #rrggbb"))?),
                None => None,
            };
            export_ui::save_user_preset(&mut app.settings, p, true)?;
            app.export_ui.tile = Some(name.clone());
            app.settings.save();
            Ok(ToolOutcome::Done(json!({"ok": true, "name": name})))
        },
    },
    ToolDef {
        name: "export.preset_apply",
        desc: "Apply an export preset card (any kind) to the Export pane, as clicking it does.",
        args: &["name:string:true:"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let name = req(arg_str(args, "name"), "name")?;
            let p = app.settings.export_preset(name).ok_or_else(|| format!("no export preset '{name}'"))?;
            export_ui::apply_preset(&mut app.export_ui, &mut app.settings, &p);
            app.settings.save();
            Ok(ToolOutcome::Done(json!({"ok": true, "name": p.name})))
        },
    },
    ToolDef {
        name: "export.preset_rename",
        desc: "Rename a custom export preset (optionally a new icon and #rrggbb color, or color none). Built-in and platform presets refuse.",
        args: &["name:string:true:", "new_name:string:true:", "icon:string:false:", "color:string:false:#rrggbb or none"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let name = req(arg_str(args, "name"), "name")?;
            let new_name = req(arg_str(args, "new_name"), "new_name")?;
            let color = match arg_str(args, "color") {
                None => None,
                Some("none") | Some("") => Some(None),
                Some(c) => Some(Some(hex_rgb(c).ok_or_else(|| format!("color: '{c}' is not #rrggbb"))?)),
            };
            export_ui::edit_user_preset(&mut app.settings, name, new_name, arg_str(args, "icon"), color)?;
            if app.export_ui.tile.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(name)) {
                app.export_ui.tile = Some(new_name.trim().to_string());
            }
            app.settings.save();
            Ok(ToolOutcome::Done(json!({"ok": true})))
        },
    },
    ToolDef {
        name: "export.preset_delete",
        desc: "Delete a custom export preset. Built-in and platform presets refuse.",
        args: &["name:string:true:"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let name = req(arg_str(args, "name"), "name")?;
            export_ui::delete_user_preset(&mut app.settings, name)?;
            if app.export_ui.tile.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(name)) {
                app.export_ui.tile = None;
            }
            app.settings.save();
            Ok(ToolOutcome::Done(json!({"ok": true})))
        },
    },
    ToolDef {
        name: "export.quick",
        desc: "Export with the last-used (or given) preset/options; blocks until the file is written (up to 30 min).",
        args: &["preset:string:false:preset name, default last used", "path:string:false:default alongside the project/source"],
        kind: ToolKind::Job,
        run: |app, args| {
            if app.export.is_some() || !app.bake_jobs.is_empty() {
                return Err("an export is already running".into());
            }
            let target = arg_str(args, "preset").map(|n| ExportPresetRef::Preset(n.to_string()));
            let path = arg_str(args, "path").map(PathBuf::from);
            match quick_export(app, target, path)? {
                Some((p, out)) => Ok(ToolOutcome::Job(p, out)),
                None => Err("export was queued instead of started".into()),
            }
        },
    },
    ToolDef {
        name: "export.queue",
        desc: "Append an export job to the render queue; returns immediately with its queue position.",
        args: &[
            "preset:string:false:preset name, default last used",
            "path:string:true:",
            "range_in:number:false:seconds",
            "range_out:number:false:seconds",
            "audio:string:false:mix | streams | stems, default the Export pane's",
            "stem_by:string:false:track | bus | role, default the Export pane's",
        ],
        // Ui, not Mutate (the issue table says Mutate): the queue is App state, not the Project - the
        // Mutate path's unconditional after_edit would dirty a clean project for no project change.
        kind: ToolKind::Ui,
        run: |app, args| {
            let path = PathBuf::from(req(arg_str(args, "path"), "path")?);
            let target = match arg_str(args, "preset") {
                Some(n) => ExportPresetRef::Preset(n.to_string()),
                None => quick_target(&app.settings)?,
            };
            let project = app.export_project();
            let (mut choice, _) = quick_choice(&target, &project, &app.settings, path)?;
            if let (Some(a), Some(b)) = (arg_f64(args, "range_in"), arg_f64(args, "range_out")) {
                if b <= a {
                    return Err("range_out must be after range_in".into());
                }
                choice.opts.range = Some((a, b));
                choice.lossless = false;
            }
            // ws:export-audio-tracks
            if let Some(a) = arg_str(args, "audio") {
                choice.opts.audio = export::AudioLayout::parse(a);
            }
            if let Some(b) = arg_str(args, "stem_by") {
                choice.opts.stem_by = export::StemBy::parse(b);
            }
            if files::refuses_source(&app.project, &choice.opts.out_path) {
                return Err("that path is a source of this project".into());
            }
            app.export_queue.push_back(choice);
            Ok(ToolOutcome::Done(json!({"ok": true, "position": app.export_queue.len()})))
        },
    },
    ToolDef {
        name: "export.status",
        desc: "Current export progress (fraction, status, ETA seconds) and the queue / bake counts.",
        args: &[],
        kind: ToolKind::Read,
        run: |app, _| {
            let (running, fraction, status, eta) = match &app.export {
                Some((p, _)) => (true, p.fraction(), p.status(), p.eta().map(|d| d.as_secs_f64())),
                None => (false, 0.0, String::new(), None),
            };
            Ok(ToolOutcome::Done(json!({
                "running": running, "fraction": fraction, "status": status, "eta_secs": eta,
                "queued": app.export_queue.len(), "bakes": app.bake_jobs.len(),
            })))
        },
    },
    ToolDef {
        name: "export.bake",
        desc: "Render the given clip(s) in place (effects flattened into a new asset) and swap them onto it; the original asset stays in the library. Blocks until the swap lands.",
        args: &["clip_ids:array:true:"],
        kind: ToolKind::Job,
        run: |app, args| bake_tool(app, args, BakeKind::Render),
    },
    ToolDef {
        name: "export.stabilize",
        desc: "Bake the clip(s) through ffmpeg deshake, then swap them onto the result.",
        args: &["clip_ids:array:true:"],
        kind: ToolKind::Job,
        run: |app, args| bake_tool(app, args, BakeKind::Stabilize),
    },
    ToolDef {
        name: "export.slowmo",
        desc: "Bake the clip(s) through setpts+minterpolate optical-flow slow motion (the sound slowed with ffmpeg atempo, pitch kept), then swap them onto the result (the clip keeps its length and now shows the first part of the slowed footage - extend its end to reveal the rest).",
        args: &["clip_ids:array:true:", "factor:number:false:speed, default 0.5 (= half speed)"],
        kind: ToolKind::Job,
        run: |app, args| bake_tool(app, args, BakeKind::SlowMo(arg_f64(args, "factor").unwrap_or(0.5))),
    },
    ToolDef {
        name: "export.denoise",
        desc: "Bake the clip(s) through speech denoise - DeepFilterNet when the add-on is installed (denoise.install), else ffmpeg afftdn - then swap them onto the result.",
        args: &[
            "clip_ids:array:true:",
            "engine:string:false:deepfilter | ffmpeg (default deepfilter when installed)",
            "strength:number:false:0..1, default 0.8 (DeepFilterNet only)",
        ],
        kind: ToolKind::Job,
        run: |app, args| {
            let engine = denoise_ctl::bake_engine(args)?;
            bake_tool(app, args, BakeKind::Denoise(engine))
        },
    },
    // ---- ws:parity-preview-tools ----
    ToolDef {
        name: "export.denoise_video",
        desc: "Clean video noise: filter the selected clips' SOURCE file (ffmpeg hqdn3d, or nlmeans with method best - slower, keeps more detail) into a new file beside it and swap the video clips onto it, keeping their effects, transform and trims. The original stays in the library; linked audio is untouched. One video file per call.",
        args: &[
            "clip_ids:array:true:",
            "strength:string:false:light | medium | strong, default medium",
            "method:string:false:fast (hqdn3d) | best (nlmeans), default fast",
        ],
        kind: ToolKind::Job,
        run: |app, args| {
            let strength = denoise_strength(arg_str(args, "strength").as_deref())?;
            let best = match arg_str(args, "method").as_deref() {
                None | Some("fast") => false,
                Some("best") => true,
                Some(m) => return Err(format!("unknown method '{m}' (fast | best)")),
            };
            bake_tool(app, args, BakeKind::DenoiseVideo { strength, best })
        },
    },
    ToolDef {
        name: "export.deinterlace",
        desc: "Deinterlace: filter the selected clips' SOURCE file through ffmpeg bwdif (frame rate kept) into a new file beside it and swap the video clips onto it, keeping their effects, transform and trims. The original stays in the library. One video file per call.",
        args: &["clip_ids:array:true:"],
        kind: ToolKind::Job,
        run: |app, args| bake_tool(app, args, BakeKind::Deinterlace),
    },
    ToolDef {
        name: "markers.export",
        desc: "Write every marker in timeline order to a CSV, a YouTube-chapters or an Avid Markers text file.",
        args: &["path:string:true:", "format:string:false:csv | youtube_chapters | avid, default csv"],
        kind: ToolKind::Read,
        run: |app, args| {
            let path = PathBuf::from(req(arg_str(args, "path"), "path")?);
            let fmt = match arg_str(args, "format") {
                None => MarkerFmt::Csv,
                Some(s) => MarkerFmt::parse(s).ok_or("format must be csv | youtube_chapters | avid")?,
            };
            let text = markers_ui::export_markers(&app.project, app.project.fps, fmt);
            std::fs::write(&path, &text).map_err(|e| e.to_string())?;
            let count = app.project.markers_in_timeline().len();
            Ok(ToolOutcome::Done(json!({"ok": true, "path": path.to_string_lossy(), "count": count})))
        },
    },
    ToolDef {
        name: "markers.import",
        desc: "Add project markers from a CSV file (time,name[,note,label] - or markers.export's own header form).",
        args: &["path:string:true:"],
        kind: ToolKind::Mutate,
        run: |app, args| {
            let path = req(arg_str(args, "path"), "path")?;
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let added = markers_ui::import_markers_csv(&mut app.project, &text);
            Ok(ToolOutcome::Done(json!({"ok": true, "added": added})))
        },
    },
    ToolDef {
        name: "render.range",
        desc: "Pre-render [a, b) into the movie-mode cache without touching the in/out points.",
        args: &["a:number:true:seconds", "b:number:true:seconds"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let a = req(arg_f64(args, "a"), "a")?;
            let b = req(arg_f64(args, "b"), "b")?;
            app.request_prerender_range(a, b)?;
            Ok(ToolOutcome::Done(json!({"ok": true})))
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Asset;

    fn asset(id: Id, path: &str) -> Asset {
        Asset {
            id,
            path: path.into(),
            kind: ClipKind::Video,
            duration: 10.0,
            width: 320,
            height: 240,
            fps: 30.0,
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

    /// Two video tracks + an audio track; the selection is clips 2 and 3 (V1 at 2–5 s, V2 at 3–4 s).
    fn project() -> Project {
        let mut p = Project::new();
        p.assets.push(asset(7, "C:/x.mp4"));
        p.add_track(TrackKind::Video);
        let mut a = Clip::new(1, ClipKind::Video, "a", 0.0, 2.0);
        a.asset = 7;
        let mut b = Clip::new(2, ClipKind::Video, "b", 2.0, 3.0);
        b.asset = 7;
        b.effects.push(Effect::new(EffectKind::Blur));
        p.tracks[0].clips.extend([a, b]);
        let mut c = Clip::new(3, ClipKind::Video, "c", 3.0, 1.0);
        c.asset = 7;
        p.tracks[2].clips.push(c);
        p.tracks[1].clips.push(Clip::new(4, ClipKind::Audio, "music", 0.0, 8.0));
        p
    }

    // ---- ws:parity-preview-tools ----
    #[test]
    fn video_cleanup_bakes_filter_the_source_and_keep_timing() {
        for k in [BakeKind::DenoiseVideo { strength: 1, best: true }, BakeKind::Deinterlace] {
            assert!(k.from_source(), "{k:?}");
            assert_eq!(k.factor(), 1.0, "{k:?}: same timing as the source");
        }
        for k in [BakeKind::Render, BakeKind::Stabilize, BakeKind::Denoise(None), BakeKind::SlowMo(0.5)] {
            assert!(!k.from_source(), "{k:?} still renders the clip first");
        }
        assert_eq!(
            BakeKind::DenoiseVideo { strength: 2, best: false }.filter(30.0),
            Some(BakeFilter::DenoiseVideo { strength: 2, best: false })
        );
        assert_eq!(BakeKind::Deinterlace.filter(30.0), Some(BakeFilter::Deinterlace));
        assert_eq!(denoise_strength(None), Ok(1));
        assert_eq!(denoise_strength(Some("strong")), Ok(2));
        assert!(denoise_strength(Some("max")).is_err());
    }

    #[test]
    fn source_bake_target_wants_one_video_file() {
        let mut p = project();
        // the video clips 1-3 all play asset 7; the audio clip 4 is skipped, not a refusal
        assert_eq!(source_bake_target(&p, &[1, 2, 3, 4]), Ok(7));
        assert!(source_bake_target(&p, &[4]).is_err(), "audio only: nothing to clean");
        assert!(source_bake_target(&p, &[999]).is_err());
        // a second file in the selection is refused (each file is its own bake)
        p.assets.push(asset(8, "C:/y.mp4"));
        p.clip_mut(3).unwrap().asset = 8;
        assert!(source_bake_target(&p, &[1, 3]).unwrap_err().contains("one video file"));
        // a still image is not a video file
        p.assets.push(Asset { kind: ClipKind::Image, ..asset(9, "C:/still.png") });
        p.clip_mut(3).unwrap().asset = 9;
        assert!(source_bake_target(&p, &[3]).is_err());
    }

    #[test]
    fn source_swap_keeps_the_clips_edits_and_master_effects() {
        let mut p = Project::from_json(&project().to_json()).unwrap();
        p.assets[0].effects.push(Effect::new(EffectKind::Sharpen));
        p.assets[0].folder = "Interview".into();
        p.clip_mut(2).unwrap().src_in = 1.25;
        p.clip_mut(2).unwrap().speed = 2.0;
        let mut audio = Clip::new(5, ClipKind::Audio, "a", 2.0, 3.0);
        audio.asset = 7;
        p.tracks[1].clips.push(audio);
        let before = p.to_json();
        let n = source_swap(&mut p, &before, &[2, 5], asset(0, "C:/x_clean.mp4"), 7).unwrap();
        assert_eq!(n, 1, "only the video clip swaps");
        let b = p.clip(2).unwrap();
        assert_ne!(b.asset, 7);
        assert_eq!((b.src_in, b.speed, b.start, b.duration), (1.25, 2.0, 2.0, 3.0), "timing untouched");
        assert!(b.has_effects(), "the clip's own Blur stays editable");
        let a = p.asset(b.asset).unwrap();
        assert_eq!((a.path.as_str(), a.folder.as_str()), ("C:/x_clean.mp4", "Interview"));
        assert_eq!(a.effects.len(), 1, "master effects carried over");
        assert_eq!(p.clip(5).unwrap().asset, 7, "linked audio keeps the original sound");
        assert_eq!(p.clip(1).unwrap().asset, 7, "unselected clips of the same file are left alone");
        assert!(p.asset(7).is_some(), "the original stays in the library");
        // every target gone: rolled back, no orphan asset
        let mut q = Project::from_json(&project().to_json()).unwrap();
        let before = q.to_json();
        let n_assets = q.assets.len();
        assert!(source_swap(&mut q, &before, &[999], asset(0, "C:/x_clean.mp4"), 7).is_err());
        assert_eq!(q.assets.len(), n_assets);
    }

    #[test]
    fn video_cleanup_tools_are_registered() {
        for name in ["export.denoise_video", "export.deinterlace"] {
            let t = TOOLS.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("{name}"));
            assert!(matches!(t.kind, ToolKind::Job), "{name} runs as a job");
        }
    }

    // ---- ws:job-completion-hitches ----
    #[test]
    fn finish_bake_adopts_a_worker_probed_asset_without_probing_on_the_caller() {
        let mut p = Project::from_json(&project().to_json()).unwrap();
        let before = p.to_json();
        let holder = std::sync::Mutex::new(Some(Ok(asset(0, "C:/baked.mp4"))));
        let a = take_probed(&holder).expect("the worker's Ok lands as the asset");
        assert_eq!(a.path, "C:/baked.mp4");
        assert!(holder.lock().unwrap().is_none(), "taken, not cloned");
        let n = bake_swap(&mut p, &before, &[2, 3], a, 2.0, 1.0).unwrap();
        assert_eq!(n, 2);
        assert_eq!(p.clip(2).unwrap().asset, p.clip(3).unwrap().asset, "both clips now play the baked asset");
        assert_ne!(p.clip(2).unwrap().asset, 7);
        // a worker probe error surfaces as the bake's error, before any project mutation
        let holder = std::sync::Mutex::new(Some(Err::<Asset, _>("ffprobe: boom".to_string())));
        assert_eq!(take_probed(&holder).unwrap_err(), "ffprobe: boom");
        // a worker that panicked before writing anything is an error too, not a hang or a bare unwrap
        assert_eq!(take_probed(&std::sync::Mutex::new(None)).unwrap_err(), "probe crashed");
    }

    #[test]
    fn finish_bake_never_calls_media_probe() {
        let src = include_str!("tools_export.rs");
        let start = src.find("fn finish_bake(").expect("finish_bake");
        let end = start
            + src[start..]
                .find(
                    "
}
",
                )
                .expect("end of fn");
        let body = &src[start..end];
        assert!(
            !body.contains("media::probe("),
            "finish_bake must adopt the worker-probed asset, not ffprobe on the UI thread:
{body}"
        );
    }

    #[test]
    fn isolated_project_zero_shifts_selection_only() {
        let base = project();
        assert_eq!(span(&base, &[2, 3]), Some((2.0, 5.0)));
        let iso = isolated_project(&base, &[2, 3]).expect("two clips");
        let ids: Vec<Id> = iso.all_clips().map(|(_, c)| c.id).collect();
        assert_eq!(ids, vec![2, 3], "only the selection survives");
        assert_eq!(iso.tracks.len(), 2, "the emptied audio track is dropped");
        assert_eq!(iso.clip(2).unwrap().start, 0.0, "earliest start becomes 0");
        assert_eq!(iso.clip(3).unwrap().start, 1.0);
        assert!((iso.duration() - 3.0).abs() < 1e-9, "duration = the selection's span");
        assert!(iso.clip(2).unwrap().has_effects(), "effects stay - they're what gets baked");
        assert!(iso.in_point.is_none() && iso.subtitles.is_empty());
        assert!(isolated_project(&base, &[999]).is_none());
        assert!(base.clip(4).is_some(), "the base project is untouched");
    }

    #[test]
    fn swap_clip_asset_flattens_onto_the_new_asset() {
        let mut p = project();
        p.clip_mut(2).unwrap().scale.value = 2.0;
        p.clip_mut(2).unwrap().speed = 2.0;
        p.clip_mut(2).unwrap().markers.push(crate::model::Marker { id: 50, t: 1.0, ..Default::default() });
        let aid = p.add_asset(asset(0, "C:/x_baked.mp4"));
        assert!(swap_clip_asset(&mut p, 2, aid, 2.0, 1.0));
        assert!(swap_clip_asset(&mut p, 3, aid, 2.0, 1.0));
        let b = p.clip(2).unwrap();
        assert_eq!((b.asset, b.src_in, b.start, b.duration), (aid, 0.0, 2.0, 3.0));
        assert!(!b.has_effects() && b.speed == 1.0 && b.scale.value == 1.0, "flattened");
        assert_eq!(b.markers.len(), 1, "clip markers ride along");
        assert_eq!(p.clip(3).unwrap().src_in, 1.0, "V2's clip starts 1 s into the rendered file");
        // half-speed bake: the timeline offset lands twice as far into the (twice as long) file
        assert!(swap_clip_asset(&mut p, 3, aid, 2.0, 0.5));
        assert_eq!(p.clip(3).unwrap().src_in, 2.0);
        p.clip_mut(3).unwrap().keep_pitch = false;
        assert!(swap_clip_asset(&mut p, 3, aid, 2.0, 1.0));
        assert!(!p.clip(3).unwrap().keep_pitch, "an old clip's Keep pitch setting is kept, not reset");
        assert!(!swap_clip_asset(&mut p, 999, aid, 0.0, 1.0));
        assert!(p.asset(7).is_some(), "the original asset is kept");
    }

    /// PR #51 review bug: the bake pipeline is async (can take minutes); if every target clip is gone
    /// by the time it finishes (deleted mid-bake, or by an MCP script), `finish_bake` used to call
    /// `add_asset` (mutating the project) before discovering `n == 0` and returning `Err` - leaving the
    /// probed asset permanently orphaned with no undo entry and no dirty flag. `bake_swap` must roll
    /// the project all the way back to `before` instead.
    #[test]
    fn finish_bake_rolls_back_the_asset_add_when_every_target_clip_is_gone() {
        // round-trip once first so `next_id` is already at its steady-state (`project()` hand-assigns
        // clip ids below what `from_json` computes) - otherwise the *real* rollback below (which reparses
        // through `from_json`, same as `finish_bake` does) would legitimately bump `next_id` and the
        // to_json comparison would flag that no-op normalization as a mismatch.
        let mut p = Project::from_json(&project().to_json()).unwrap();
        let before_assets = p.assets.len();
        // clips 2 and 3 (this bake's targets) vanish from the timeline before the bake's swap runs
        for t in &mut p.tracks {
            t.clips.retain(|c| c.id != 2 && c.id != 3);
        }
        let before = p.to_json(); // exactly what `finish_bake` would snapshot at this point
        let baked = asset(0, "C:/baked.mp4");

        let err = bake_swap(&mut p, &before, &[2, 3], baked, 2.0, 1.0);

        assert_eq!(err, Err("the clips are no longer on the timeline".into()));
        assert_eq!(p.assets.len(), before_assets, "the probed asset must not orphan into the library");
        assert_eq!(p.to_json(), before, "the project is rolled back to exactly its pre-swap state");
        // `finish_bake` only calls `push_undo_labeled`/`after_edit` after `bake_swap`'s `?` succeeds -
        // structurally unreachable here, so no undo entry and no dirty flag follow from this Err.
    }

    #[test]
    fn bake_refuses_cross_clip_graphs_and_adjustment_clips() {
        let mut p = project();
        assert_eq!(bake_refusal(&p, &[2, 3]), None);
        let mut next = 500u64;
        let mut g = crate::model::NodeGraph::new(&mut || {
            next += 1;
            next
        });
        g.nodes.push(crate::model::Node { id: 999, kind: NodeKind::Clip(1), x: 0.0, y: 0.0, enabled: true });
        p.clip_mut(2).unwrap().graph = Some(g);
        assert!(bake_refusal(&p, &[2]).is_some(), "reads clip 1, which isn't selected");
        assert_eq!(bake_refusal(&p, &[1, 2]), None, "selecting the referenced clip too is fine");
        p.tracks[2].clips.push(Clip::new(9, ClipKind::Adjustment, "adj", 0.0, 1.0));
        assert!(bake_refusal(&p, &[9]).is_some());
        assert!(bake_refusal(&p, &[123]).is_some(), "unknown id");
    }

    /// Two queued jobs pop strictly in order and only while the slot is free; a queued path that
    /// resolves to a project source is refused (the same check `start_export_choice` runs at pop).
    #[test]
    fn queue_drains_in_order_and_refuses_source_overwrite() {
        let mut q: std::collections::VecDeque<&str> = ["first", "second"].into_iter().collect();
        assert_eq!(next_queued(&mut q, false), None, "nothing pops while an export runs");
        assert_eq!(q.len(), 2);
        assert_eq!(next_queued(&mut q, true), Some("first"));
        assert_eq!(next_queued(&mut q, true), Some("second"));
        assert_eq!(next_queued(&mut q, true), None);

        let dir = std::env::temp_dir().join(format!("se-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        std::fs::write(&src, b"x").unwrap();
        let mut p = Project::new();
        p.assets.push(asset(1, &src.to_string_lossy()));
        assert!(files::refuses_source(&p, &src), "writing over a source asset is refused");
        assert!(
            files::refuses_source(&p, &dir.join("..").join(dir.file_name().unwrap()).join("src.mp4")),
            "canonicalised"
        );
        assert!(!files::refuses_source(&p, &dir.join("out.mp4")));
        assert!(
            !files::refuses_source(&p, &dir.join("missing.mp4")),
            "a path that doesn't exist yet can't be a source"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_export_falls_back_to_the_default_quality() {
        let mut s = Settings::default();
        let project_mp4 = ExportPresetRef::Custom { ext: "mp4".into(), width: 0, height: 0 };
        assert_eq!(quick_target(&s), Ok(project_mp4.clone()));
        let custom = ExportPresetRef::Custom { ext: "webm".into(), width: 640, height: 360 };
        s.last_export = Some(custom.clone());
        assert_eq!(quick_target(&s), Ok(custom.clone()));
        s.export_presets.clear();
        s.last_export = None;
        assert_eq!(quick_target(&s), Ok(project_mp4));

        // the fallback really drives the options: project size, the default quality, auto encoder
        let s = Settings::default();
        let mut p = Project::new();
        p.width = 1280;
        p.height = 720;
        let (choice, label) = quick_choice(&quick_target(&s).unwrap(), &p, &s, "out.mp4".into()).unwrap();
        assert_eq!(label, "mp4 · project size");
        assert_eq!(choice.opts.out_size, None, "the project's own size");
        assert_eq!(choice.opts.crf, export::DEFAULT_CRF);
        assert_eq!(choice.opts.encoder, "auto");
        let (choice, label) =
            quick_choice(&ExportPresetRef::Preset("YouTube 1080p".into()), &p, &s, "out.mp4".into()).unwrap();
        assert_eq!(label, "YouTube 1080p");
        assert_eq!(choice.opts.out_size, Some((1920, 1080)));
        assert!(choice.opts.letterbox && choice.opts.loudnorm);
        assert_eq!(choice.opts.crf, export::DEFAULT_CRF - 2);
        assert_eq!(choice.last, ExportPresetRef::Preset("YouTube 1080p".into()));
        let (c2, _) = quick_choice(&custom, &p, &s, "out.webm".into()).unwrap();
        assert_eq!(c2.opts.out_size, Some((640, 360)));
        assert!(!c2.opts.letterbox, "a custom size keeps the plain stretch");
        assert!(quick_choice(&ExportPresetRef::Preset("nope".into()), &p, &s, "x.mp4".into()).is_err());
    }

    /// A user's own preset (Export ▸ Save current settings as preset…) is visible to Quick Export by name.
    #[test]
    fn quick_export_finds_custom_presets() {
        let mut s = Settings::default();
        let p = Project::new();
        s.export_user_presets.push(crate::engine::export::ExportPreset {
            name: "Client review".into(),
            ext: "mov".into(),
            width: 1280,
            height: 720,
            crf: 26,
            encoder: "libx264".into(),
            speed: "speed".into(),
            stretch: true,
            ..Default::default()
        });
        let (c, label) =
            quick_choice(&ExportPresetRef::Preset("client REVIEW".into()), &p, &s, "o.mov".into()).unwrap();
        assert_eq!(label, "Client review");
        assert_eq!((c.opts.out_size, c.opts.crf, c.opts.preset.as_str()), (Some((1280, 720)), 26, "speed"));
        assert!(!c.opts.letterbox);
        s.last_export = Some(c.last.clone());
        assert_eq!(quick_target(&s), Ok(ExportPresetRef::Preset("Client review".into())));
        assert_eq!(hex_rgb("#ff0069"), Some([255, 0, 105]));
        assert_eq!(hex_rgb("nope"), None);
        // the MCP rows exist
        for t in [
            "export.presets",
            "export.preset_save",
            "export.preset_apply",
            "export.preset_rename",
            "export.preset_delete",
        ] {
            assert!(TOOLS.iter().any(|d| d.name == t), "{t}");
        }
    }

    #[test]
    fn unique_path_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("se-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a", "mp4"), dir.join("a.mp4"));
        std::fs::write(dir.join("a.mp4"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "a", "mp4"), dir.join("a_2.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bake_kind_filters_and_factors() {
        assert_eq!(BakeKind::Render.filter(30.0), None);
        assert_eq!(BakeKind::Stabilize.filter(30.0), Some(BakeFilter::Stabilize));
        assert_eq!(BakeKind::SlowMo(0.5).filter(25.0), Some(BakeFilter::SlowMo { factor: 0.5, fps: 25.0 }));
        assert_eq!(BakeKind::SlowMo(0.25).factor(), 0.25);
        assert_eq!(BakeKind::Denoise(None).factor(), 1.0);
        assert_eq!(BakeKind::Denoise(Some(0.8)).filter(30.0), Some(BakeFilter::Denoise));
    }
}

impl App {
    /// Removes whole tracks (clips and all) as one undo step - the timeline's Delete on selected headers.
    pub(crate) fn delete_tracks(&mut self, ids: &[Id]) {
        let before = self.project.to_json();
        crate::ui::timeline::remove_tracks(&mut self.project, ids);
        let p = &self.project;
        self.selection.retain(|id| p.clip(*id).is_some());
        self.push_undo_labeled(before, "Delete tracks");
        self.after_edit();
    }
}

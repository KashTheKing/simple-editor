//! Import timelines from other editors, with an honest per-item report.
//!
//! Supported: Shotcut `.mlt` projects (`mlt`), Final Cut Pro 7 XML (`.xml` - what Premiere Pro exports and DaVinci Resolve reads/writes),
//! EDL (CMX 3600) and *uncompressed* Premiere `.prproj` (the same XML reader). A real `.prproj` is
//! gzip-wrapped and there is no inflate in-tree, so those are accepted by the picker only to answer
//! with the "export FCP7 XML instead" note below. Anything the reader cannot map (unknown effects,
//! missing media, speed ramps, colour pages) becomes an `Issue` instead of failing the import.

use crate::media::{self, is_image_path, Backend};
use crate::model::{Asset, AudioStreamInfo, Clip, ClipKind, Id, Marker, Project, TrackKind, TransitionKind, MIN_CLIP};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Ok,
    Warning,
    Skipped,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Level::Ok => "Ok",
            Level::Warning => "Warning",
            Level::Skipped => "Skipped",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Issue {
    pub level: Level,
    /// What it was about ("clip 'a.mp4'", "effect 'Gaussian Blur'", "track V2").
    pub subject: String,
    pub detail: String,
}

#[derive(Debug)]
pub struct ImportReport {
    pub project: Project,
    pub issues: Vec<Issue>,
    pub clips: usize,
    pub tracks: usize,
    pub missing_media: usize,
}

impl ImportReport {
    pub fn ok(&self) -> usize {
        self.issues.iter().filter(|i| i.level == Level::Ok).count()
    }
    pub fn problems(&self) -> usize {
        self.issues.iter().filter(|i| i.level != Level::Ok).count()
    }
    /// Markdown table for the import dialog / clipboard.
    pub fn to_markdown(&self) -> String {
        let mut s = String::with_capacity(256 + self.issues.len() * 80);
        let _ = writeln!(s, "# Import: {}\n", self.project.name);
        let _ = writeln!(
            s,
            "{} clips on {} tracks, {}×{} @ {:.3} fps.",
            self.clips, self.tracks, self.project.width, self.project.height, self.project.fps
        );
        let _ =
            writeln!(s, "{} missing files, {} problems, {} notes.\n", self.missing_media, self.problems(), self.ok());
        let _ = writeln!(s, "| Level | Item | Detail |");
        let _ = writeln!(s, "| --- | --- | --- |");
        for i in &self.issues {
            let _ = writeln!(s, "| {} | {} | {} |", i.level.name(), cell(&i.subject), cell(&i.detail));
        }
        s
    }
}

/// A markdown table cell: no pipes, no line breaks.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

/// Detect the format by extension + content and import it.
pub fn import_file(path: &std::path::Path) -> Result<ImportReport, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let stem = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut b = Build::new(dir, &stem);
    if bytes.starts_with(&[0x1f, 0x8b]) {
        // ponytail: no inflate in-tree (no new crates) - say so instead of failing silently
        b.note(
            Level::Skipped,
            format!("file '{stem}'"),
            "Premiere .prproj files are gzip-compressed and cannot be read here. In Premiere Pro use \
             File → Export → Final Cut Pro XML (or Media Browser → export an EDL) and import that file.",
        );
        return Ok(b.finish());
    }
    let text = decode(&bytes);
    #[cfg(target_os = "macos")]
    let text = crate::paths::composed(&text); // (Mac editors write names with their accents apart)
    if text.contains("<mlt") && !text.contains("<xmeml") {
        mlt::read_mlt(&text, &mut b)?; // ws:parity-editing: Shotcut projects
    } else if text.contains("<xmeml") {
        read_xmeml(&text, &mut b)?;
    } else if text.contains("<fcpxml") {
        b.note(
            Level::Skipped,
            format!("file '{stem}'"),
            "This is Final Cut Pro X XML. Only the FCP7 / xmeml interchange format is supported - \
             re-export as \"Final Cut Pro XML\" (version 4/5) or as an EDL.",
        );
    } else if crate::engine::export::ext_of(path) == "edl" || looks_like_edl(&text) {
        read_edl(&text, &mut b);
    } else {
        return Err("Not a timeline: expected FCP7 XML (xmeml), EDL or an uncompressed .prproj.".into());
    }
    Ok(b.finish())
}

pub const IMPORT_EXTS: &[&str] = &["xml", "fcpxml", "edl", "prproj", "mlt"];

// ---- ws:parity-editing ----
mod mlt;

/// Bytes → text: strips a UTF-8 BOM, decodes UTF-16 (LE/BE BOM) and never fails.
fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xff, 0xfe, rest @ ..] => utf16(rest, true),
        [0xfe, 0xff, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn utf16(bytes: &[u8], le: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
        .collect();
    String::from_utf16_lossy(&units)
}

// ---------------------------------------------------------------- report building

struct Build {
    project: Project,
    issues: Vec<Issue>,
    dir: PathBuf,
    /// Asset paths that could not be found on disk.
    missing: Vec<String>,
}

impl Build {
    fn new(dir: PathBuf, name: &str) -> Self {
        let mut project = Project::new();
        project.name = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Self { project, issues: Vec::new(), dir, missing: Vec::new() }
    }
    fn note(&mut self, level: Level, subject: impl Into<String>, detail: impl Into<String>) {
        self.issues.push(Issue { level, subject: subject.into(), detail: detail.into() });
    }
    /// Existing path for `raw` (relinked next to the imported file when missing), plus a note.
    fn resolve(&mut self, raw: &str, subject: &str) -> String {
        if raw.is_empty() {
            return raw.to_string();
        }
        if Path::new(raw).is_file() {
            return raw.to_string();
        }
        if let Some(p) = relink(&self.dir, raw) {
            let p = p.to_string_lossy().into_owned();
            self.note(Level::Ok, subject, format!("relinked to {p}"));
            return p;
        }
        if !self.missing.iter().any(|m| m.eq_ignore_ascii_case(raw)) {
            self.missing.push(raw.to_string());
            self.note(Level::Warning, subject, format!("media not found: {raw} (relink it in the library)"));
        }
        raw.to_string()
    }
    /// Add an asset, filling the metadata from the real file when it exists.
    fn add_asset(&mut self, mut a: Asset) -> Id {
        if Path::new(&a.path).is_file() {
            if let Ok(p) = crate::media::probe(&a.path, crate::media::Backend::Auto) {
                a = Asset { folder: a.folder, tags: a.tags, label: a.label, description: a.description, ..p };
            }
        }
        self.project.add_asset(a)
    }
    fn finish(mut self) -> ImportReport {
        self.project.tidy();
        let clips = self.project.tracks.iter().map(|t| t.clips.len()).sum();
        let tracks = self.project.tracks.iter().filter(|t| !t.clips.is_empty()).count();
        ImportReport { issues: self.issues, clips, tracks, missing_media: self.missing.len(), project: self.project }
    }
}

/// Look for the file next to the imported timeline, then one level of sub-folders.
fn relink(dir: &Path, path: &str) -> Option<PathBuf> {
    #[cfg(not(windows))]
    if let Some(p) = crate::paths::beside(dir, path).filter(|p| p.is_file()) {
        return Some(p); // the sub-folders it had, below the imported file
    }
    let stored = crate::paths::of(path);
    let name = stored.file_name()?;
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            let p = e.path().join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

// ---- ws:media-library ----

/// A numbered run of stills (`shot_0001.png`, `shot_0002.png`, …) that imports as ONE video asset.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageSequence {
    pub dir: PathBuf,
    /// Display/glob form of the run, e.g. `shot_*.png`.
    pub pattern: String,
    pub ext: String,
    /// Every frame, in numeric order (gaps tolerated - the bake lists files, it never counts).
    pub frames: Vec<PathBuf>,
}

/// Still extensions that mean "render output": camera rolls number their jpgs too, and baking three
/// holiday photos into a 0.1 s video is the wrong surprise, so jpg/webp never count as a sequence.
const SEQUENCE_EXTS: &[&str] = &["png", "tif", "tiff", "bmp", "tga", "dpx", "exr"];

/// The sequence `path` belongs to: siblings with the same stem prefix + ext whose stem ends in
/// digits, at least 3 of them (a lone still, or two, is just stills). Sorted by frame number.
pub fn detect_sequence(path: &Path) -> Option<ImageSequence> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if !SEQUENCE_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let digits = stem.chars().rev().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let prefix = &stem[..stem.len() - digits];
    let dir = path.parent()?.to_path_buf();
    let mut frames: Vec<(u64, PathBuf)> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !p.extension().is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(&ext)) {
                return None;
            }
            let s = p.file_stem()?.to_string_lossy().into_owned();
            let rest = s.strip_prefix(prefix)?;
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((rest.parse::<u64>().ok()?, p))
        })
        .collect();
    if frames.len() < 3 {
        return None;
    }
    frames.sort_by_key(|(n, _)| *n);
    Some(ImageSequence {
        dir,
        pattern: format!("{prefix}*.{ext}"),
        ext,
        frames: frames.into_iter().map(|(_, p)| p).collect(),
    })
}

/// Relink a missing file inside a user-picked folder: by file name first (this folder, then one level
/// of sub-folders - the same rule `relink` applies to an imported timeline), then by duration for a
/// renamed file: any sibling with the same extension whose container duration is within one frame
/// of `want_secs`. `want_secs <= 0` (an unprobed placeholder) skips the duration pass.
/// ponytail: the duration pass runs ffprobe per candidate (~100 ms each) on the calling thread -
/// bounded by "same extension, one folder + one level", and only ever behind an explicit folder pick.
pub fn relink_by_duration(dir: &Path, name: &str, want_secs: f64, fps: f64) -> Option<PathBuf> {
    if let Some(p) = relink(dir, name) {
        return Some(p);
    }
    if want_secs <= 0.0 {
        return None;
    }
    let ext = Path::new(name).extension()?.to_string_lossy().to_ascii_lowercase();
    let tol = 1.0 / fps.max(1.0);
    let same_ext = |p: &Path| p.extension().is_some_and(|x| x.to_string_lossy().eq_ignore_ascii_case(&ext));
    let mut candidates: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Ok(sub) = std::fs::read_dir(&p) {
                candidates.extend(sub.flatten().map(|e| e.path()).filter(|p| p.is_file() && same_ext(p)));
            }
        } else if same_ext(&p) {
            candidates.push(p);
        }
    }
    candidates
        .into_iter()
        .find(|p| crate::engine::convert::probe_seconds(p).is_some_and(|d| (d - want_secs).abs() <= tol))
}

/// Import Report ▸ "Locate missing…": re-resolve every missing asset of the report's project against
/// `dir` (name, then duration), and rewrite the matching Warning issue + `missing_media` in place so the
/// visible table and count update without a second import. Returns how many were found.
pub fn relocate_report(report: &mut ImportReport, dir: &Path) -> usize {
    let mut found = 0;
    for a in &mut report.project.assets {
        if Path::new(&a.path).is_file() {
            continue;
        }
        let Some(p) = relink_by_duration(dir, &a.name(), a.duration, a.fps) else { continue };
        let old = std::mem::replace(&mut a.path, p.to_string_lossy().into_owned());
        let needle = format!("media not found: {old}");
        for i in report.issues.iter_mut().filter(|i| i.level == Level::Warning && i.detail.starts_with(&needle)) {
            i.level = Level::Ok;
            i.detail = format!("relinked to {}", a.path);
        }
        report.missing_media = report.missing_media.saturating_sub(1);
        found += 1;
    }
    found
}

/// Ensure the `n`-th track of `kind` exists and return its index.
fn track_slot(p: &mut Project, kind: TrackKind, n: usize) -> usize {
    loop {
        let list = if kind == TrackKind::Video { p.video_tracks() } else { p.audio_tracks() };
        if let Some(&i) = list.get(n) {
            return i;
        }
        p.add_track(kind);
    }
}

/// Put the clip on `ti`, or on the first track of the same kind with room (a new one if needed).
fn place(p: &mut Project, ti: usize, c: Clip) -> Id {
    let id = c.id;
    let ti = if p.tracks[ti].fits(c.start, c.duration, &[]) {
        ti
    } else {
        p.find_free_track(p.tracks[ti].kind, c.start, c.duration, None)
    };
    p.tracks[ti].clips.push(c);
    p.tracks[ti].sort();
    id
}

/// Clips of one asset at the same place on different tracks are one linked group (video + its audio),
/// which is how `Project::insert_asset_clips` builds them.
fn link_stacks(p: &mut Project) {
    let mut groups: HashMap<(Id, i64, i64), Vec<Id>> = HashMap::new();
    for (_, c) in p.all_clips() {
        if c.asset != 0 {
            groups.entry((c.asset, ms(c.start), ms(c.duration))).or_default().push(c.id);
        }
    }
    for ids in groups.into_values().filter(|g| g.len() > 1) {
        let link = p.new_id();
        for id in ids {
            if let Some(c) = p.clip_mut(id) {
                c.link = link;
            }
        }
    }
}

fn ms(t: f64) -> i64 {
    (t * 1000.0).round() as i64
}

// ---------------------------------------------------------------- FCP7 XML (xmeml)

fn read_xmeml(text: &str, b: &mut Build) -> Result<(), String> {
    let root = parse_xml(text)?;
    let mut seqs = Vec::new();
    root.find_all("sequence", &mut seqs);
    let seq = *seqs.first().ok_or("no <sequence> in this XML")?;
    if seqs.len() > 1 {
        b.note(Level::Warning, "file", format!("{} sequences found; only the first was imported", seqs.len()));
    }
    let fps = rate_of(seq)
        .or_else(|| seq.path(&["media", "video", "format", "samplecharacteristics"]).and_then(rate_of))
        .unwrap_or(30.0)
        .max(1.0);
    let name = seq.text_of("name");
    if !name.is_empty() {
        b.project.name = name.to_string();
    }
    b.project.fps = crate::model::snap_fps(fps);
    if let Some(sc) = seq.path(&["media", "video", "format", "samplecharacteristics"]) {
        let (w, h) = (sc.num("width").unwrap_or(0.0) as u32, sc.num("height").unwrap_or(0.0) as u32);
        if w > 0 && h > 0 {
            b.project.width = w;
            b.project.height = h;
        }
    }
    b.note(
        Level::Ok,
        format!("sequence '{}'", b.project.name),
        format!("{}×{} @ {fps:.3} fps", b.project.width, b.project.height),
    );

    b.project.tracks.clear();
    let mut files: HashMap<String, Id> = HashMap::new();
    // (track index, cut time, kind, duration, effect name)
    let mut transitions: Vec<(usize, f64, TransitionKind, f64, String)> = Vec::new();

    for (kind, section) in [(TrackKind::Video, "video"), (TrackKind::Audio, "audio")] {
        let Some(sec) = seq.path(&["media", section]) else { continue };
        for (n, tr) in sec.kids_named("track").enumerate() {
            let ti = track_slot(&mut b.project, kind, n);
            let mut label = b.project.tracks[ti].name.clone();
            // not part of xmeml v5, but some writers add it - keep it when present
            let tname = tr.text_of("name");
            if !tname.is_empty() {
                b.note(Level::Ok, format!("track {label}"), format!("named '{tname}'"));
                b.project.tracks[ti].name = tname.to_string();
                label = tname.to_string();
            }
            if tr.text_of("enabled").eq_ignore_ascii_case("false") {
                b.project.tracks[ti].muted = true;
            }
            if tr.text_of("locked").eq_ignore_ascii_case("true") {
                b.note(Level::Warning, format!("track {label}"), "locked tracks are imported unlocked");
            }
            for item in tr.kids_named("clipitem") {
                read_clipitem(item, kind, ti, fps, &mut files, b);
            }
            for t in tr.kids_named("transitionitem") {
                if let Some(x) = read_transitionitem(t, ti, fps, b) {
                    transitions.push(x);
                }
            }
        }
    }
    if b.project.tracks.is_empty() {
        b.project.add_track(TrackKind::Video);
        b.project.add_track(TrackKind::Audio);
    }
    link_stacks(&mut b.project);

    for (ti, cut, kind, dur, name) in transitions {
        let right = b.project.tracks[ti].clips.iter().find(|c| (c.start - cut).abs() < 1.0 / fps).map(|c| c.id);
        match right.and_then(|id| b.project.add_transition(id, kind, dur)) {
            Some(_) => b.note(Level::Ok, format!("transition '{name}'"), format!("{kind:?} over {dur:.2} s")),
            None => b.note(
                Level::Warning,
                format!("transition '{name}'"),
                "dropped: it does not sit on a cut between two clips",
            ),
        }
    }
    for m in seq.kids_named("marker") {
        let (t, duration, name, note) = marker_of(m, fps);
        let id = b.project.add_marker(t, name.clone());
        if let Some(mm) = b.project.marker_mut(id) {
            mm.duration = duration;
            mm.note = note;
        }
        b.note(Level::Ok, format!("marker '{name}'"), format!("sequence marker at {t:.2} s"));
    }
    Ok(())
}

/// `<marker>` → (seconds, duration, name, comment). `<out>` -1 (or missing) is a point marker.
fn marker_of(m: &El, fps: f64) -> (f64, f64, String, String) {
    let fin = m.num("in").unwrap_or(0.0).max(0.0);
    let out = m.num("out").unwrap_or(-1.0);
    let duration = if out > fin { (out - fin) / fps } else { 0.0 };
    (fin / fps, duration, m.text_of("name").to_string(), m.text_of("comment").to_string())
}

fn read_clipitem(item: &El, kind: TrackKind, ti: usize, fps: f64, files: &mut HashMap<String, Id>, b: &mut Build) {
    let name = item.text_of("name").to_string();
    let subject = format!("clip '{}'", if name.is_empty() { "(unnamed)" } else { name.as_str() });
    let (Some(start), Some(end)) = (item.num("start"), item.num("end")) else {
        b.note(Level::Skipped, subject, "no <start>/<end>");
        return;
    };
    if start < 0.0 || end <= start {
        // FCP writes start -1 for items that live inside a transition rather than on the timeline
        b.note(Level::Skipped, subject, format!("not placed on the timeline (start {start}, end {end})"));
        return;
    }
    let Some(file) = item.child("file") else {
        b.note(Level::Skipped, subject, "no <file> - generators and titles are not interchangeable");
        return;
    };
    let Some(aid) = asset_of(file, fps, files, &subject, b) else {
        b.note(Level::Skipped, subject, "its <file> was never defined in this XML");
        return;
    };
    let size = (b.project.width as f64, b.project.height as f64);
    let asset_kind = b.project.asset(aid).map(|a| a.kind).unwrap_or(ClipKind::Video);
    let clip_kind = match kind {
        TrackKind::Audio => ClipKind::Audio,
        TrackKind::Video if asset_kind == ClipKind::Image => ClipKind::Image,
        TrackKind::Video => ClipKind::Video,
    };
    let dur = ((end - start) / fps).max(MIN_CLIP);
    let id = b.project.new_id();
    let mut c = Clip::new(id, clip_kind, name, start / fps, dur);
    c.asset = aid;
    c.src_in = item.num("in").unwrap_or(0.0).max(0.0) / fps;
    c.enabled = !item.text_of("enabled").eq_ignore_ascii_case("false");
    if kind == TrackKind::Audio {
        let idx = item.child("sourcetrack").and_then(|s| s.num("trackindex")).unwrap_or(1.0);
        c.audio_stream = (idx as usize).saturating_sub(1);
    }
    if let Some(sp) = item.num("speed") {
        if (sp - 100.0).abs() > 0.5 {
            b.note(Level::Warning, subject.clone(), format!("speed {sp} % not imported (clip plays at 100 %)"));
        }
    }
    read_filters(item, &mut c, size, &subject, b);
    for m in item.kids_named("marker") {
        // clip markers are in source-media frames; ours are clip-local seconds
        let (src_t, duration, name, note) = marker_of(m, fps);
        let id = b.project.new_id();
        c.markers.push(Marker {
            id,
            t: (src_t - c.src_in).clamp(0.0, c.duration),
            duration,
            name: name.clone(),
            note,
            ..Default::default()
        });
        b.note(Level::Ok, format!("marker '{name}'"), format!("on {subject}"));
    }
    place(&mut b.project, ti, c);
}

/// Asset for a `<file>`: defined once, then referenced by id (`<file id="file-3"/>`).
fn asset_of(file: &El, fps: f64, files: &mut HashMap<String, Id>, subject: &str, b: &mut Build) -> Option<Id> {
    let fid = file.attr("id").to_string();
    if let Some(&id) = files.get(&fid) {
        return Some(id);
    }
    if file.kids.is_empty() {
        return None;
    }
    let raw = from_pathurl(file.text_of("pathurl"));
    let path = b.resolve(&raw, subject);
    if path.is_empty() {
        return None;
    }
    let file_fps = rate_of(file).unwrap_or(fps).max(1.0);
    let sc = file.path(&["media", "video", "samplecharacteristics"]);
    let (w, h) =
        sc.map(|s| (s.num("width").unwrap_or(0.0) as u32, s.num("height").unwrap_or(0.0) as u32)).unwrap_or_default();
    let audio = file.path(&["media", "audio"]);
    let kind = if is_image_path(&path) {
        ClipKind::Image
    } else if sc.is_some() || w > 0 {
        ClipKind::Video
    } else {
        ClipKind::Audio
    };
    let asset = Asset {
        id: 0,
        path,
        kind,
        duration: file.num("duration").unwrap_or(0.0) / file_fps,
        width: w,
        height: h,
        fps: sc.and_then(rate_of).unwrap_or(file_fps),
        audio_streams: audio
            .map(|a| {
                vec![AudioStreamInfo {
                    index: 0,
                    channels: a.num("channelcount").unwrap_or(2.0) as u32,
                    sample_rate: a.num("samplerate").unwrap_or(48000.0) as u32,
                    ..Default::default()
                }]
            })
            .unwrap_or_default(),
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
    };
    let id = b.add_asset(asset);
    files.insert(fid, id);
    Some(id)
}

/// Opacity / Basic Motion become clip properties; everything else is reported.
fn read_filters(item: &El, c: &mut Clip, size: (f64, f64), subject: &str, b: &mut Build) {
    for f in item.kids_named("filter") {
        let Some(effect) = f.child("effect") else { continue };
        let id = effect.text_of("effectid").to_ascii_lowercase();
        let name = effect.text_of("name").to_string();
        let param = |key: &str| -> Option<f64> {
            effect
                .kids_named("parameter")
                .find(|p| p.text_of("parameterid").eq_ignore_ascii_case(key))
                .and_then(|p| p.num("value"))
        };
        let animated = effect.kids_named("parameter").any(|p| p.child("keyframe").is_some());
        match id.as_str() {
            "opacity" => {
                if let Some(v) = param("opacity") {
                    c.opacity.value = (v / 100.0).clamp(0.0, 1.0);
                }
            }
            "basic" => {
                if let Some(v) = param("scale") {
                    c.scale.value = (v / 100.0).max(0.0);
                }
                if let Some(v) = param("rotation") {
                    c.rotation.value = v;
                }
                if let Some(center) = effect
                    .kids_named("parameter")
                    .find(|p| p.text_of("parameterid").eq_ignore_ascii_case("center"))
                    .and_then(|p| p.child("value"))
                {
                    // FCP centre is a fraction of the frame, ours is pixels from the middle
                    c.x.value = center.num("horiz").unwrap_or(0.0) * size.0;
                    c.y.value = center.num("vert").unwrap_or(0.0) * size.1;
                }
            }
            "audiolevels" => {
                if let Some(v) = param("level") {
                    c.volume.value = v.max(0.0);
                }
            }
            "audiopan" => {
                if let Some(v) = param("pan") {
                    c.pan.value = v.clamp(-1.0, 1.0);
                }
            }
            _ => {
                b.note(
                    Level::Warning,
                    format!("effect '{}'", if name.is_empty() { id.clone() } else { name.clone() }),
                    format!("not imported on {subject}"),
                );
                continue;
            }
        }
        if animated {
            b.note(Level::Warning, format!("effect '{name}'"), format!("keyframes flattened on {subject}"));
        }
    }
}

fn read_transitionitem(
    t: &El,
    ti: usize,
    fps: f64,
    b: &mut Build,
) -> Option<(usize, f64, TransitionKind, f64, String)> {
    let effect = t.child("effect");
    let name = effect
        .map(|e| e.text_of("name"))
        .filter(|n| !n.is_empty())
        .or_else(|| effect.map(|e| e.text_of("effectid")))
        .unwrap_or("transition")
        .to_string();
    let (Some(s), Some(e)) = (t.num("start"), t.num("end")) else {
        b.note(Level::Warning, format!("transition '{name}'"), "no <start>/<end>");
        return None;
    };
    if e <= s {
        b.note(Level::Warning, format!("transition '{name}'"), "empty");
        return None;
    }
    let cut = match t.text_of("alignment") {
        "start" | "start-black" => s,
        "end" | "end-black" => e,
        _ => (s + e) / 2.0,
    } / fps;
    Some((ti, cut, transition_kind(&name), (e - s) / fps, name))
}

fn transition_kind(name: &str) -> TransitionKind {
    let n = name.to_ascii_lowercase();
    if n.contains("dip") || n.contains("to color") || n.contains("to black") {
        TransitionKind::FadeToColor
    } else if n.contains("wipe") || n.contains("iris") || n.contains("band") {
        TransitionKind::Wipe
    } else if n.contains("push") || n.contains("slide") {
        TransitionKind::Push
    } else {
        TransitionKind::CrossFade
    }
}

fn rate_of(el: &El) -> Option<f64> {
    let r = el.child("rate")?;
    let tb = r.num("timebase")?;
    if tb <= 0.0 {
        return None;
    }
    Some(if r.text_of("ntsc").eq_ignore_ascii_case("true") { tb * 1000.0 / 1001.0 } else { tb })
}

// ---------------------------------------------------------------- EDL (CMX 3600)

struct Event {
    line: usize,
    /// "V", "A", "A2", "AA", "B", "AA/V" …
    channel: String,
    /// 'C' cut, 'D' dissolve, 'W' wipe, 'K' key.
    kind: char,
    /// Transition length in frames.
    tdur: f64,
    src_in: f64,
    src_out: f64,
    rec_in: f64,
    rec_out: f64,
    reel: String,
    name: String,
}

fn looks_like_edl(text: &str) -> bool {
    text.contains("FCM:")
        || text.lines().take(200).filter(|l| !l.trim_start().starts_with('*')).any(|l| parse_event(l, 30.0).is_some())
}

fn read_edl(text: &str, b: &mut Build) {
    let drop_frame = text.lines().any(|l| {
        let u = l.to_ascii_uppercase();
        u.contains("FCM:") && u.contains("DROP") && !u.contains("NON-DROP") && !u.contains("NON DROP")
    });
    // the app's own EDLs carry `* FPS: <rate>` (engine::edl); others get the CMX assumption, 30 / 29.97
    let stated = text.lines().find_map(|l| {
        let r = l.trim().strip_prefix('*')?.trim();
        let v = r.get(..4).filter(|k| k.eq_ignore_ascii_case("FPS:")).map(|_| r[4..].trim())?;
        v.parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0)
    });
    let fps = stated.unwrap_or(if drop_frame { 30.0 * 1000.0 / 1001.0 } else { 30.0 });
    b.project.fps = crate::model::snap_fps(fps);
    let msg = if stated.is_some() {
        format!("an EDL stores no picture size; {fps:.3} fps from its FPS comment, default size")
    } else {
        format!("an EDL stores no frame rate or picture size; assumed {fps:.3} fps at the default size")
    };
    b.note(Level::Warning, "sequence", msg);

    let mut events: Vec<Event> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('*') {
            let r = rest.trim();
            let up = r.to_ascii_uppercase();
            // the source file name always follows the event it belongs to
            for key in ["FROM CLIP NAME:", "SOURCE FILE:"] {
                if up.starts_with(key) {
                    let v = r[key.len()..].trim();
                    match events.last_mut() {
                        Some(e) if !v.is_empty() => e.name = v.to_string(),
                        _ => {}
                    }
                    break;
                }
            }
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("TITLE:") {
            let t = line[6..].trim();
            if !t.is_empty() {
                b.project.name = t.to_string();
            }
            continue;
        }
        if upper.starts_with("FCM:") || upper.starts_with("EDL") {
            continue;
        }
        match parse_event(line, fps) {
            Some(mut e) => {
                e.line = n + 1;
                events.push(e);
            }
            None => b.note(Level::Skipped, format!("line {}", n + 1), format!("not a CMX 3600 event: {line}")),
        }
    }
    if events.is_empty() {
        b.note(Level::Skipped, "file", "no usable events");
        return;
    }

    // one asset per source name, its length the furthest source-out we saw
    let mut assets: HashMap<String, Id> = HashMap::new();
    let mut source: Vec<(String, f64, bool, bool)> = Vec::new(); // name, duration, video, audio
    for e in &events {
        let key = source_name(e);
        let (video, audio) = channels(&e.channel);
        match source.iter_mut().find(|(n, ..)| *n == key) {
            Some(s) => {
                s.1 = s.1.max(e.src_out);
                s.2 |= video;
                s.3 |= !audio.is_empty();
            }
            None => source.push((key, e.src_out, video, !audio.is_empty())),
        }
    }
    for (name, duration, video, audio) in source {
        let path = b.resolve(&name, &format!("source '{name}'"));
        let kind = if is_image_path(&path) {
            ClipKind::Image
        } else if video {
            ClipKind::Video
        } else {
            ClipKind::Audio
        };
        let id = b.add_asset(Asset {
            id: 0,
            path,
            kind,
            duration,
            width: 0,
            height: 0,
            fps,
            audio_streams: if audio {
                vec![AudioStreamInfo { index: 0, channels: 2, sample_rate: 48000, ..Default::default() }]
            } else {
                Vec::new()
            },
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
        });
        assets.insert(name, id);
    }

    let mut pending: Vec<(Id, TransitionKind, f64, usize)> = Vec::new();
    for e in &events {
        let Some(&aid) = assets.get(&source_name(e)) else { continue };
        let (video, audio) = channels(&e.channel);
        let dur = (e.rec_out - e.rec_in).max(MIN_CLIP);
        if e.rec_out <= e.rec_in {
            // a zero-length cut is the outgoing ("from") half of a dissolve pair - nothing to place
            if e.rec_out < e.rec_in || e.kind != 'C' {
                b.note(Level::Warning, format!("line {}", e.line), "record out is not after record in");
            }
            continue;
        }
        let name = source_name(e);
        let title = crate::paths::of(&name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
        let mut ids = Vec::new();
        if video {
            let ti = track_slot(&mut b.project, TrackKind::Video, 0);
            let id = b.project.new_id();
            let mut c = Clip::new(id, ClipKind::Video, title.clone(), e.rec_in, dur);
            c.asset = aid;
            c.src_in = e.src_in;
            ids.push(place(&mut b.project, ti, c));
        }
        for ch in audio {
            let ti = track_slot(&mut b.project, TrackKind::Audio, ch);
            let id = b.project.new_id();
            let mut c = Clip::new(id, ClipKind::Audio, title.clone(), e.rec_in, dur);
            c.asset = aid;
            c.src_in = e.src_in;
            ids.push(place(&mut b.project, ti, c));
        }
        match e.kind {
            'C' => {}
            'K' => b.note(Level::Warning, format!("line {}", e.line), "key (superimpose) events are not imported"),
            k => {
                let kind = if k == 'W' { TransitionKind::Wipe } else { TransitionKind::CrossFade };
                for id in &ids {
                    pending.push((*id, kind, (e.tdur / fps).max(MIN_CLIP), e.line));
                }
            }
        }
    }
    link_stacks(&mut b.project);
    for (id, kind, dur, line) in pending {
        match b.project.add_transition(id, kind, dur) {
            Some(_) => b.note(Level::Ok, format!("line {line}"), format!("{kind:?} of {dur:.2} s centred on the cut")),
            None => b.note(Level::Warning, format!("line {line}"), "transition dropped: no clip abuts this cut"),
        }
    }
}

fn source_name(e: &Event) -> String {
    if e.name.is_empty() {
        e.reel.clone()
    } else {
        e.name.clone()
    }
}

/// `("V", "A", "A2", "AA", "B", "AA/V")` → (has video, audio track indices).
fn channels(chan: &str) -> (bool, Vec<usize>) {
    let c = chan.to_ascii_uppercase();
    let video = c.contains('V') || c.contains('B');
    let mut audio = Vec::new();
    if c.contains("AA") {
        audio.extend([0, 1]);
    } else if c.contains('B') {
        audio.push(0);
    } else if let Some(p) = c.find('A') {
        let n: usize = c[p + 1..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(1);
        audio.push(n.max(1) - 1);
    }
    (video, audio)
}

/// `HH:MM:SS:FF` (`;` = drop frame) → seconds.
fn timecode(s: &str, fps: f64) -> Option<f64> {
    let p: Vec<&str> = s.split([':', ';', '.']).collect();
    if p.len() != 4 || p.iter().any(|x| x.is_empty() || !x.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let n: Vec<i64> = p.iter().filter_map(|x| x.parse().ok()).collect();
    if n.len() != 4 {
        return None;
    }
    let per = fps.round().max(1.0) as i64;
    let mut frames = ((n[0] * 60 + n[1]) * 60 + n[2]) * per + n[3];
    if s.contains(';') && per == 30 && (fps - 30.0).abs() > 1e-3 {
        // 29.97 drop-frame: two frame numbers skipped every minute except every tenth
        let mins = n[0] * 60 + n[1];
        frames -= 2 * (mins - mins / 10);
    }
    Some(frames as f64 / fps)
}

/// `001  AX  V  C  00:00:00:00 00:00:02:00 00:00:00:00 00:00:02:00` (a `D`/`W` adds a frame count).
fn parse_event(line: &str, fps: f64) -> Option<Event> {
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 8 || !f[0].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let channel = f[2].to_ascii_uppercase();
    if !channel.chars().all(|c| c.is_ascii_alphanumeric() || c == '/') || !channel.contains(['V', 'A', 'B']) {
        return None;
    }
    let trans = f[3].to_ascii_uppercase();
    let kind = trans.chars().next()?;
    if !matches!(kind, 'C' | 'D' | 'W' | 'K') {
        return None;
    }
    let (tdur, times) = match (kind, f.len()) {
        ('C', _) => (0.0, &f[4..]),
        (_, n) if n >= 9 => (f[4].parse::<f64>().ok()?, &f[5..]),
        _ => (0.0, &f[4..]),
    };
    if times.len() < 4 {
        return None;
    }
    let t: Vec<f64> = times[..4].iter().filter_map(|x| timecode(x, fps)).collect();
    if t.len() != 4 {
        return None;
    }
    Some(Event {
        line: 0,
        channel,
        kind,
        tdur,
        src_in: t[0],
        src_out: t[1],
        rec_in: t[2],
        rec_out: t[3],
        reel: f[1].to_string(),
        name: String::new(),
    })
}

// ---------------------------------------------------------------- tiny XML reader

#[derive(Debug, Default)]
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    kids: Vec<El>,
}

impl El {
    fn child(&self, name: &str) -> Option<&El> {
        self.kids.iter().find(|k| k.name == name)
    }
    fn kids_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a El> + 'a {
        self.kids.iter().filter(move |k| k.name == name)
    }
    /// Descend by element name.
    fn path(&self, p: &[&str]) -> Option<&El> {
        p.iter().try_fold(self, |e, n| e.child(n))
    }
    fn attr(&self, name: &str) -> &str {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("")
    }
    fn text_of(&self, name: &str) -> &str {
        self.child(name).map(|c| c.text.trim()).unwrap_or("")
    }
    fn num(&self, name: &str) -> Option<f64> {
        self.text_of(name).parse().ok()
    }
    fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a El>) {
        if self.name == name {
            out.push(self);
        }
        for k in &self.kids {
            k.find_all(name, out);
        }
    }
}

/// Maximum element nesting. `El` drops recursively and `find_all` recurses, so an adversarial file of
/// 100k nested tags would overflow the (UI-thread) stack - which no `catch_unwind` can catch. Real
/// FCP7/EDL exports are under 20 deep.
const MAX_XML_DEPTH: usize = 256;

/// Minimal well-formed-ish XML reader: elements, attributes, text, CDATA; comments / PIs / DOCTYPE are
/// skipped. Mismatched or missing close tags unwind instead of failing - exported timelines are machine
/// written, but a truncated one should still give back what it has. Nesting is capped at
/// `MAX_XML_DEPTH`.
fn parse_xml(src: &str) -> Result<El, String> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<El> = Vec::new();
    let mut root: Option<El> = None;
    while i < b.len() {
        if b[i] != b'<' {
            let start = i;
            while i < b.len() && b[i] != b'<' {
                i += 1;
            }
            if let Some(top) = stack.last_mut() {
                let t = &src[start..i];
                if !t.trim().is_empty() {
                    top.text.push_str(&unescape(t));
                }
            }
            continue;
        }
        let rest = &src[i..];
        if rest.starts_with("<!--") {
            i += 4 + rest[4..].find("-->").ok_or("unterminated comment")? + 3;
        } else if rest.starts_with("<![CDATA[") {
            let e = rest[9..].find("]]>").ok_or("unterminated CDATA")?;
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&rest[9..9 + e]);
            }
            i += 9 + e + 3;
        } else if rest.starts_with("<?") {
            i += 2 + rest[2..].find("?>").ok_or("unterminated <?…?>")? + 2;
        } else if rest.starts_with("<!") {
            i += 2 + rest[2..].find('>').ok_or("unterminated <!…>")? + 1;
        } else if rest.starts_with("</") {
            let e = rest.find('>').ok_or("unterminated close tag")?;
            close(&mut stack, &mut root, rest[2..e].trim());
            i += e + 1;
        } else {
            let e = tag_end(rest).ok_or("unterminated tag")?;
            let inner = rest[1..e].trim_end();
            let selfclose = inner.ends_with('/');
            let el = parse_tag(inner.trim_end_matches('/'));
            i += e + 1;
            if selfclose {
                attach(&mut stack, &mut root, el);
            } else {
                if stack.len() >= MAX_XML_DEPTH {
                    return Err(format!("XML nested deeper than {MAX_XML_DEPTH} elements"));
                }
                stack.push(el);
            }
        }
    }
    while let Some(el) = stack.pop() {
        attach(&mut stack, &mut root, el);
    }
    root.ok_or_else(|| "no XML root element".to_string())
}

fn attach(stack: &mut [El], root: &mut Option<El>, el: El) {
    match stack.last_mut() {
        Some(p) => p.kids.push(el),
        None => {
            if root.is_none() {
                *root = Some(el);
            }
        }
    }
}

/// Close `name`, unwinding any elements left open inside it.
fn close(stack: &mut Vec<El>, root: &mut Option<El>, name: &str) {
    if !stack.iter().any(|e| e.name == name) {
        return; // stray close tag
    }
    while let Some(el) = stack.pop() {
        let matched = el.name == name;
        attach(stack, root, el);
        if matched {
            return;
        }
    }
}

/// Index of the `>` closing a tag, ignoring quoted attribute values.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = '\0';
    for (i, c) in rest.char_indices() {
        if quote != '\0' {
            if c == quote {
                quote = '\0';
            }
        } else if c == '"' || c == '\'' {
            quote = c;
        } else if c == '>' {
            return Some(i);
        }
    }
    None
}

fn parse_tag(inner: &str) -> El {
    let inner = inner.trim();
    let (name, mut rest) = match inner.find(char::is_whitespace) {
        Some(i) => (&inner[..i], &inner[i..]),
        None => (inner, ""),
    };
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start();
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let after = &after[q.len_utf8()..];
        let Some(end) = after.find(q) else { break };
        attrs.push((key, unescape(&after[..end])));
        rest = &after[end + q.len_utf8()..];
    }
    El { name: name.to_string(), attrs, text: String::new(), kids: Vec::new() }
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        o.push_str(&rest[..i]);
        rest = &rest[i..];
        let ch = rest.find(';').filter(|&e| e <= 12).and_then(|e| {
            let ent = &rest[1..e];
            let c = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, e + 1))
        });
        match ch {
            Some((c, n)) => {
                o.push(c);
                rest = &rest[n..];
            }
            None => {
                o.push('&');
                rest = &rest[1..];
            }
        }
    }
    o.push_str(rest);
    o
}

/// The same on a Mac: `file://localhost/Volumes/T7/v.mp4` and `file:///Users/k/v.mp4` are paths as they stand
/// (what Premiere, Resolve and Final Cut write there), a server's share is the volume it is mounted as, and an
/// address made on Windows stays the Windows path it names, to be found again by its name.
#[cfg(not(windows))]
fn from_pathurl(url: &str) -> String {
    let u = percent_decode(url.trim());
    let path = match u.strip_prefix("file://") {
        None => u,
        Some(r) if r.starts_with('/') => r.to_string(),
        Some(r) => match r.strip_prefix("localhost").filter(|p| p.starts_with('/')) {
            Some(p) => p.to_string(),
            None => {
                let mounted = r.split_once('/').map(|(_, share)| format!("/Volumes/{share}")).filter(|p| Path::new(p).exists());
                return mounted.unwrap_or_else(|| format!("//{r}").replace('/', "\\"));
            }
        },
    };
    let bare = path.trim_start_matches('/');
    if crate::paths::is_windows(bare) { bare.replace('/', "\\") } else { path }
}

/// `file://localhost/C:/a%20b/v.mp4` → `C:\a b\v.mp4`; `file://nas/share/v.mp4` → `\\nas\share\v.mp4`.
#[cfg(windows)]
fn from_pathurl(url: &str) -> String {
    let u = url.trim();
    let Some(rest) = u.strip_prefix("file://") else { return percent_decode(u).replace('/', "\\") };
    let path = if let Some(r) = rest.strip_prefix("localhost/") {
        r.to_string()
    } else if let Some(r) = rest.strip_prefix('/') {
        r.trim_start_matches('/').to_string()
    } else {
        format!("//{rest}")
    };
    percent_decode(&path).replace('/', "\\")
}

fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push((hex(b[i + 1]) << 4) | hex(b[i + 2]));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------- background asset probing ----------
//
// `media::probe` spawns ffprobe, ~100 ms a file, so ten dropped files used to stall the UI thread for
// a second. An import now drops a `placeholder` asset into the project straight away and one worker
// probes the batch; the app polls the receiver and `adopt`s each result on a later frame.

/// Paths with a probe still out. By path rather than asset id: a probe outlives the project that
/// started it, and paths are what the library has to hand.
/// ponytail: linear scan under one lock - an import batch is a handful of files, not a thousand.
static PROBING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Is this asset still waiting for its metadata? (the library says "Loading…" instead of a duration)
// ---- ws:jobs-panel ----
/// Files whose ffprobe is still running (the Jobs pane's aggregate row).
pub fn probing_count() -> usize {
    PROBING.try_lock().map(|v| v.len()).unwrap_or(0)
}

pub fn is_probing(path: &str) -> bool {
    PROBING.lock().map(|v| v.iter().any(|p| p == path)).unwrap_or(false)
}

/// One finished probe, ready for `adopt`.
pub struct Probed {
    pub id: Id,
    pub path: String,
    pub asset: Result<Asset, String>,
}

/// Stand-in asset for a file whose probe has not come back: the name and a kind guessed from the
/// extension are all we know. An audio placeholder claims one stream so that dropping a song on the
/// timeline before the probe lands still makes a clip for `adopt` to rebuild.
pub fn placeholder(path: &str) -> Asset {
    let kind = if is_image_path(path) {
        ClipKind::Image
    } else if matches!(media::ext(path).as_str(), "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma") {
        ClipKind::Audio
    } else {
        ClipKind::Video
    };
    Asset {
        id: 0,
        path: path.to_string(),
        kind,
        duration: 0.0,
        width: 0,
        height: 0,
        fps: 0.0,
        audio_streams: if kind == ClipKind::Audio { vec![AudioStreamInfo::default()] } else { Vec::new() },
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

/// forum-crash: how long one file's probe may take before the batch moves on without it.
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// `media::probe` on its own thread, so a panic or a hang (a broken file, a stuck driver) costs only
/// this file: a panic is caught, and past `timeout` the probe is left to finish (or not) on its own
/// while the caller gets an error and carries on. A native crash still takes the process, but the
/// probe is fingerprinted (`crashguard::Kind::Probe`), so the next start takes this file offline.
pub fn guarded_probe(path: &str, backend: Backend, timeout: std::time::Duration) -> Result<Asset, String> {
    guarded(timeout, {
        let path = path.to_string();
        move || media::probe(&path, backend)
    })
}

/// The pure half of `guarded_probe`, over any job (tests pass a panicking or sleeping one).
fn guarded<T: Send + 'static>(
    timeout: std::time::Duration,
    job: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("probe".into()).spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|_| Err("probe crashed".into()));
        let _ = tx.send(r);
    });
    if spawned.is_err() {
        return Err("couldn't start a probe thread".into());
    }
    match rx.recv_timeout(timeout) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err("took too long to read; skipped".into()),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("probe crashed".into()),
    }
}

/// Probe `files` (placeholder asset id + path) on a worker. Returns at once; poll the receiver.
pub fn probe_async(files: Vec<(Id, String)>, backend: Backend) -> Receiver<Probed> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Ok(mut q) = PROBING.lock() {
        q.extend(files.iter().map(|(_, path)| path.clone()));
    }
    std::thread::spawn(move || {
        for (id, path) in files {
            // a panicking or hung probe fails alone: the rest of the batch never stays "Loading…"
            let asset = guarded_probe(&path, backend, PROBE_TIMEOUT);
            if let Ok(mut q) = PROBING.lock() {
                if let Some(i) = q.iter().position(|p| *p == path) {
                    q.remove(i);
                }
            }
            if tx.send(Probed { id, path, asset }).is_err() {
                break; // nobody is listening any more
            }
        }
    });
    rx
}

/// Fold a finished probe into `project`. The asset is seconds old, so every clip on it was placed
/// against the placeholder (one MIN_CLIP-long clip, wrong audio streams): those are laid down again
/// at the same starts now that the real duration is known. False when the asset is already gone.
pub fn adopt(project: &mut Project, id: Id, probed: Asset) -> bool {
    // the path has to still match: a project closed while its probes were out would otherwise let a
    // stale result land on whatever asset inherited the id
    let Some(a) = project.asset_mut(id).filter(|a| a.path == probed.path) else { return false };
    // whatever the user filed the asset under while it loaded survives; the probe wins on everything else
    let keep =
        (std::mem::take(&mut a.folder), std::mem::take(&mut a.tags), a.label, std::mem::take(&mut a.description));
    *a = Asset { id, folder: keep.0, tags: keep.1, label: keep.2, description: keep.3, ..probed };

    let mut spots: Vec<(f64, Option<usize>)> = Vec::new();
    for (ti, t) in project.tracks.iter_mut().enumerate() {
        let video = t.kind == TrackKind::Video;
        let before = t.clips.len();
        t.clips.retain(|c| {
            let mine = c.uses_asset() && c.asset == id;
            if mine {
                spots.push((c.start, video.then_some(ti)));
            }
            !mine
        });
        if t.clips.len() != before {
            t.prune_transitions();
        }
    }
    // one placement made one clip, but re-placing it can make three (video + its audio streams), so
    // collapse the spots by start or a second adopt would multiply them.
    // ponytail: two placements of the same asset at the same start collapse into one - they would have
    // to have been dropped in the sub-second the probe was out.
    spots.sort_by(|x, y| x.0.total_cmp(&y.0).then(y.1.is_some().cmp(&x.1.is_some())));
    spots.dedup_by(|x, y| x.0 == y.0);
    for (start, vt) in spots {
        project.insert_asset_clips(id, start, vt);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::xmeml::export_xmeml;

    fn asset(path: &str, streams: usize) -> Asset {
        Asset {
            id: 0,
            path: path.into(),
            kind: ClipKind::Video,
            duration: 10.0,
            width: 1280,
            height: 720,
            fps: 30.0,
            audio_streams: (0..streams)
                .map(|i| AudioStreamInfo { index: i, channels: 2, sample_rate: 48000, ..Default::default() })
                .collect(),
            codec: "h264".into(),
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

    fn import_bytes(bytes: &[u8], name: &str) -> ImportReport {
        let dir = std::env::temp_dir().join("simple-editor-import-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{}-{}", std::process::id(), name));
        std::fs::write(&path, bytes).expect("write test file");
        let r = import_file(&path).expect("import");
        let _ = std::fs::remove_file(&path);
        r
    }

    fn import_text(text: &str, name: &str) -> ImportReport {
        import_bytes(text.as_bytes(), name)
    }

    /// What engine::xmeml writes comes back: the same clips, at the same times, on the same track kinds.
    #[test]
    fn xmeml_round_trip() {
        let mut p = Project::from_media(asset(r"C:\media\clip & co.mp4", 2));
        p.split_at(4.0, None);
        p.tracks[0].clips[0].opacity.value = 0.5;
        p.tracks[0].clips[1].scale.value = 1.5;
        let want: Vec<(TrackKind, f64, f64, f64)> = p
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.kind, c.start, c.duration, c.src_in)))
            .collect();

        let r = import_text(&export_xmeml(&p), "roundtrip.xml");
        assert_eq!(r.clips, want.len(), "{}", r.to_markdown());
        assert_eq!(r.project.tracks.len(), p.tracks.len());
        let frame = 1.0 / p.fps;
        let got: Vec<(TrackKind, f64, f64, f64)> = r
            .project
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.kind, c.start, c.duration, c.src_in)))
            .collect();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.0, w.0, "track kind");
            assert!((g.1 - w.1).abs() < frame, "start {} vs {}", g.1, w.1);
            assert!((g.2 - w.2).abs() < frame, "duration {} vs {}", g.2, w.2);
            assert!((g.3 - w.3).abs() < frame, "src_in {} vs {}", g.3, w.3);
        }
        // size / fps / one asset with its escaped path back
        assert_eq!((r.project.width, r.project.height), (1280, 720));
        assert!((r.project.fps - 30.0).abs() < 0.05, "{}", r.project.fps);
        assert_eq!(r.project.assets.len(), 1);
        assert_eq!(r.project.assets[0].path, r"C:\media\clip & co.mp4");
        // properties the exporter writes as filters
        assert!((r.project.tracks[0].clips[0].opacity.value - 0.5).abs() < 1e-6);
        assert!((r.project.tracks[0].clips[1].scale.value - 1.5).abs() < 1e-6);
        // video + its two audio clips are one linked group again
        let v = r.project.tracks[0].clips[0].id;
        assert_eq!(r.project.linked(v).len(), 3, "video + 2 audio clips link together");
        // the file was never there: counted once, not once per clip
        assert_eq!(r.missing_media, 1);
        assert_eq!(r.issues.iter().filter(|i| i.detail.contains("media not found")).count(), 1);
    }

    /// Sequence and clip markers written by engine::xmeml come back with their name, note and times.
    #[test]
    fn xmeml_markers_round_trip() {
        let mut p = Project::from_media(asset(r"C:\media\m.mp4", 1));
        let id = p.add_marker(2.0, "Seq & one");
        if let Some(m) = p.marker_mut(id) {
            m.note = "a <note>".into();
            m.duration = 1.0;
        }
        let cid = p.tracks[0].clips[0].id;
        assert!(p.add_clip_marker(cid, 1.5, "clip m").is_some());
        let r = import_text(&export_xmeml(&p), "markers.xml");
        assert_eq!(r.project.markers.len(), 1, "{}", r.to_markdown());
        let m = &r.project.markers[0];
        assert_eq!((m.name.as_str(), m.note.as_str()), ("Seq & one", "a <note>"));
        assert!((m.t - 2.0).abs() < 1e-6 && (m.duration - 1.0).abs() < 1e-6, "{m:?}");
        let cm = &r.project.tracks[0].clips[0].markers;
        assert_eq!(cm.len(), 1, "{}", r.to_markdown());
        assert_eq!(cm[0].name, "clip m");
        assert!((cm[0].t - 1.5).abs() < 1e-6 && cm[0].duration == 0.0, "{:?}", cm[0]);
        assert!(r.issues.iter().any(|i| i.subject == "marker 'Seq & one'"));
    }

    /// What engine::edl writes, the EDL reader reads back: same clips, times, tracks and the dissolve.
    #[test]
    fn edl_round_trip() {
        let mut p = Project::from_media(asset(r"C:\media\red clip.mp4", 2));
        p.split_at(4.0, None);
        let right = p.tracks[0].clips[1].id;
        assert!(p.add_transition(right, TransitionKind::CrossFade, 0.5).is_some());
        let want: Vec<(TrackKind, f64, f64, f64)> = p
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.kind, c.start, c.duration, c.src_in)))
            .collect();
        let edls = crate::engine::edl::export_edl(&p);
        assert_eq!(edls.len(), 1, "one video track → one EDL");
        let text = &edls[0].1;
        assert!(text.contains("FCM: NON-DROP FRAME") && text.contains("* FROM CLIP NAME: red clip.mp4"), "{text}");
        let r = import_text(text, "rt.edl");
        let got: Vec<(TrackKind, f64, f64, f64)> = r
            .project
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t.kind, c.start, c.duration, c.src_in)))
            .collect();
        assert_eq!(got.len(), want.len(), "{}\n{text}", r.to_markdown());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.0, w.0, "track kind");
            assert!((g.1 - w.1).abs() < 1e-6 && (g.2 - w.2).abs() < 1e-6 && (g.3 - w.3).abs() < 1e-6, "{g:?} vs {w:?}");
        }
        assert_eq!(r.project.assets.len(), 1);
        assert_eq!(r.project.assets[0].path, r"C:\media\red clip.mp4");
        let v = r.project.video_tracks()[0];
        let tr = &r.project.tracks[v].transitions;
        assert_eq!(tr.len(), 1, "{}", r.to_markdown());
        assert!((tr[0].duration - 0.5).abs() < 1e-6);
        assert!(!r.issues.iter().any(|i| i.detail.contains("record out")), "the from-half of a dissolve is silent");
        // 29.97 drop-frame timecode survives the trip too
        let df = 30000.0 / 1001.0;
        for f in [0, 1799, 1800, 17982, 107892] {
            let back = timecode(&crate::engine::edl::tc(f, df), df).unwrap();
            assert_eq!((back * df).round() as i64, f);
        }
        // 25 fps: the `* FPS:` comment brings the rate back, so the times land exactly
        p.fps = 25.0;
        let text = &crate::engine::edl::export_edl(&p)[0].1;
        assert!(text.contains("* FPS: 25\n"), "{text}");
        let r = import_text(text, "rt25.edl");
        assert!((r.project.fps - 25.0).abs() < 1e-9, "{}", r.project.fps);
        let got: Vec<(f64, f64, f64)> =
            r.project.all_clips().map(|(_, c)| (c.start, c.duration, c.src_in)).collect();
        assert_eq!(got.len(), want.len(), "{}\n{text}", r.to_markdown());
        for w in &want {
            assert!(
                got.iter().any(|g| (g.0 - w.1).abs() < 1e-6 && (g.1 - w.2).abs() < 1e-6 && (g.2 - w.3).abs() < 1e-6),
                "{w:?} not in {got:?}"
            );
        }
    }

    /// A text clip is a comment in the export (no clipitem), so it simply does not come back.
    #[test]
    fn xmeml_text_clip_is_not_invented() {
        let mut p = Project::from_media(asset(r"C:\media\a.mp4", 0));
        p.add_text_clip(1.0, 2.0);
        let r = import_text(&export_xmeml(&p), "text.xml");
        assert_eq!(r.clips, 1);
        assert!(r.project.all_clips().all(|(_, c)| c.kind != ClipKind::Text));
    }

    const EDL: &str = "TITLE: Cut 03\nFCM: NON-DROP FRAME\n\n\
001  AX       V     C        00:00:05:00 00:00:07:00 00:00:00:00 00:00:02:00\n\
* FROM CLIP NAME: red.mp4\n\
002  AX       AA    C        00:00:05:00 00:00:07:00 00:00:00:00 00:00:02:00\n\
* FROM CLIP NAME: red.mp4\n\
003  BX       V     D    015 00:00:00:00 00:00:03:00 00:00:02:00 00:00:05:00\n\
* FROM CLIP NAME: green.mp4\n";

    #[test]
    fn edl_parses() {
        let r = import_text(EDL, "cut.edl");
        assert_eq!(r.project.name, "Cut 03");
        assert_eq!(r.clips, 4, "2 video + 2 audio: {}", r.to_markdown());
        assert_eq!(r.project.assets.len(), 2);
        assert_eq!(r.missing_media, 2);
        let v = r.project.video_tracks();
        let a = r.project.audio_tracks();
        assert_eq!((v.len(), a.len()), (1, 2), "AA fills A1 and A2");
        let vclips = &r.project.tracks[v[0]].clips;
        assert_eq!(vclips.len(), 2);
        assert!((vclips[0].start - 0.0).abs() < 1e-9 && (vclips[0].duration - 2.0).abs() < 1e-9);
        assert!((vclips[0].src_in - 5.0).abs() < 1e-9, "source in is kept");
        assert!((vclips[1].start - 2.0).abs() < 1e-9 && (vclips[1].duration - 3.0).abs() < 1e-9);
        // the dissolve became a transition on the cut at 2 s (15 frames @ 30 = 0.5 s)
        let tr = &r.project.tracks[v[0]].transitions;
        assert_eq!(tr.len(), 1, "{}", r.to_markdown());
        assert_eq!(tr[0].kind, TransitionKind::CrossFade);
        assert!((tr[0].duration - 0.5).abs() < 1e-9);
        // source length is the furthest source-out
        assert!(r.project.assets.iter().any(|a| a.path.ends_with("red.mp4") && (a.duration - 7.0).abs() < 1e-9));
        // no frame rate in an EDL → one honest warning
        assert!(r.issues.iter().any(|i| i.detail.contains("stores no frame rate")));
    }

    /// A broken event line is one Issue, the rest of the EDL still imports.
    #[test]
    fn edl_malformed_block_is_an_issue() {
        let bad = format!("{EDL}004  CX  V  C  00:00:0 nonsense here\n005  DX  V  C  ??:??:??:?? 1 2 3\n");
        let r = import_text(&bad, "bad.edl");
        assert_eq!(r.clips, 4, "the good events survived");
        let skipped: Vec<&Issue> = r.issues.iter().filter(|i| i.level == Level::Skipped).collect();
        assert_eq!(skipped.len(), 2, "{}", r.to_markdown());
        assert!(skipped.iter().all(|i| i.subject.starts_with("line ")), "{:?}", skipped);
    }

    #[test]
    fn report_markdown_has_a_row_per_issue() {
        let r = import_text(EDL, "md.edl");
        let md = r.to_markdown();
        let rows = md.lines().filter(|l| l.starts_with('|')).count();
        assert_eq!(rows, r.issues.len() + 2, "header + separator + one row per issue:\n{md}");
        assert!(md.starts_with("# Import: Cut 03"));
        assert!(md.contains(&format!("{} clips on {} tracks", r.clips, r.tracks)));
        // a detail containing a pipe never breaks the table
        let mut r2 = r;
        r2.issues.push(Issue { level: Level::Ok, subject: "a|b".into(), detail: "c|d\ne".into() });
        let md = r2.to_markdown();
        assert!(md.contains(r"| Ok | a\|b | c\|d e |"), "{md}");
        assert_eq!(md.lines().filter(|l| l.starts_with('|')).count(), r2.issues.len() + 2);
    }

    #[test]
    fn gzip_prproj_reports_how_to_export() {
        let r = import_bytes(b"\x1f\x8b\x08\x00binary junk", "seq.prproj");
        assert_eq!(r.clips, 0);
        assert_eq!(r.issues.len(), 1);
        assert_eq!(r.issues[0].level, Level::Skipped);
        assert!(r.issues[0].detail.contains("Final Cut Pro XML"));
    }

    #[test]
    fn unknown_effects_and_bad_clipitems_become_issues() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE xmeml><xmeml version="5">
<sequence><name>S</name><rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
<media><video><format><samplecharacteristics><width>640</width><height>360</height></samplecharacteristics></format>
<track>
 <clipitem id="c1"><name>a.mp4</name><start>0</start><end>25</end><in>0</in><out>25</out>
  <file id="f1"><name>a.mp4</name><pathurl>file://localhost/C:/nope/a.mp4</pathurl>
   <rate><timebase>25</timebase></rate><duration>250</duration>
   <media><video><samplecharacteristics><width>640</width><height>360</height></samplecharacteristics></video></media></file>
  <filter><effect><name>Gaussian Blur</name><effectid>blur</effectid>
   <parameter><parameterid>radius</parameterid><value>4</value></parameter></effect></filter>
 </clipitem>
 <clipitem id="c2"><name>inside-transition</name><start>-1</start><end>-1</end><file id="f1"/></clipitem>
 <clipitem id="c3"><name>orphan</name><start>50</start><end>75</end><file id="nope"/></clipitem>
 <transitionitem><start>20</start><end>30</end><alignment>center</alignment>
  <effect><name>Cross Dissolve</name><effectid>Cross Dissolve</effectid></effect></transitionitem>
</track></video></media></sequence></xmeml>"#;
        let r = import_text(xml, "eff.xml");
        assert_eq!(r.clips, 1, "{}", r.to_markdown());
        assert!((r.project.fps - 25.0).abs() < 1e-9);
        assert_eq!((r.project.width, r.project.height), (640, 360));
        assert_eq!(r.project.assets[0].path, r"C:\nope\a.mp4");
        assert!((r.project.assets[0].duration - 10.0).abs() < 1e-9, "250 frames @ 25");
        let d: Vec<&str> = r.issues.iter().map(|i| i.detail.as_str()).collect();
        assert!(r.issues.iter().any(|i| i.subject == "effect 'Gaussian Blur'"), "{d:?}");
        assert!(r.issues.iter().any(|i| i.detail.contains("not placed on the timeline")), "{d:?}");
        assert!(r.issues.iter().any(|i| i.detail.contains("never defined")), "{d:?}");
        // a transition with only one clip beside it cannot be placed
        assert!(r.issues.iter().any(|i| i.detail.contains("does not sit on a cut")), "{d:?}");
        assert_eq!(r.missing_media, 1);
    }

    #[test]
    fn xml_reader_survives_junk() {
        // unclosed <b>, stray </z>, CDATA, entities, attribute with a '>' inside
        let x = parse_xml(r#"<a t="x>y"><b><c>1 &amp; 2</c><d><![CDATA[<raw>]]></d></z></a>"#).unwrap();
        assert_eq!(x.name, "a");
        assert_eq!(x.attr("t"), "x>y");
        assert_eq!(x.path(&["b", "c"]).map(|e| e.text.as_str()), Some("1 & 2"));
        assert_eq!(x.path(&["b", "d"]).map(|e| e.text.as_str()), Some("<raw>"));
        assert!(parse_xml("no elements here").is_err());
        // deep nesting is rejected, not stack-overflowed (El drops recursively)
        let deep = "<a>".repeat(MAX_XML_DEPTH + 10);
        assert!(parse_xml(&deep).unwrap_err().contains("nested"));
        assert!(parse_xml(&"<a>".repeat(MAX_XML_DEPTH - 1)).is_ok());
    }

    #[test]
    fn pathurl_and_timecode() {
        assert_eq!(from_pathurl("file://localhost/C:/My%20Videos/a%20&%20b.mp4"), r"C:\My Videos\a & b.mp4");
        assert_eq!(from_pathurl("file:///C:/x/y.mp4"), r"C:\x\y.mp4");
        assert_eq!(from_pathurl("file://nas/share/v.mp4"), r"\\nas\share\v.mp4");
        assert_eq!(from_pathurl("C:/plain/v.mp4"), r"C:\plain\v.mp4");
        assert_eq!(timecode("00:01:02:15", 30.0), Some(62.5));
        assert_eq!(timecode("00;01;02;15", 30.0), Some(62.5));
        assert_eq!(timecode("garbage", 30.0), None);
        assert_eq!(channels("AA/V"), (true, vec![0, 1]));
        assert_eq!(channels("A2"), (false, vec![1]));
        assert_eq!(channels("B"), (true, vec![0]));
        assert_eq!(channels("V"), (true, vec![]));
    }

    /// The paths Premiere, Resolve and Final Cut write on a Mac.
    #[cfg(target_os = "macos")]
    #[test]
    fn pathurls_of_a_mac() {
        assert_eq!(from_pathurl("file://localhost/Users/k/My%20Movies/a%20%26%20b.mp4"), "/Users/k/My Movies/a & b.mp4");
        assert_eq!(from_pathurl("file:///Volumes/T7%20Disk/v.mov"), "/Volumes/T7 Disk/v.mov");
        assert_eq!(from_pathurl("file:///Users/k/Cafe%CC%81.mov"), "/Users/k/Cafe\u{301}.mov", "as the disk spells it");
        assert_eq!(from_pathurl("file:///Users/k/AC%5CDC.mov"), r"/Users/k/AC\DC.mov");
        assert_eq!(from_pathurl("/Users/k/plain.mov"), "/Users/k/plain.mov");
        assert_eq!(from_pathurl("file:///C%3A/x/y.mp4"), r"C:\x\y.mp4", "Premiere on Windows encodes the colon");
        assert_eq!(from_pathurl("plain.mov"), "plain.mov");
    }

    /// Timelines whose media moved: found by the sub-folders it had, then by name, whatever the system and
    /// however the accent is written; what is written back opens again.
    #[cfg(target_os = "macos")]
    #[test]
    fn xml_edl_and_mlt_cross_between_the_systems() {
        let dir = std::env::temp_dir().join(format!("se-cross-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("media/day 1")).unwrap();
        let clip = dir.join("media/day 1/Caf\u{e9} \u{26}.mp4");
        std::fs::write(&clip, b"x").unwrap();
        let item = |url: &str| {
            format!(
                r#"<?xml version="1.0"?><!DOCTYPE xmeml><xmeml version="5"><sequence><name>S</name><rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate>
<media><video><track><clipitem id="c1"><name>x</name><start>0</start><end>25</end><in>0</in><out>25</out><file id="f1"><name>x</name><pathurl>{url}</pathurl>
<rate><timebase>25</timebase></rate><duration>250</duration><media><video><samplecharacteristics><width>640</width><height>360</height></samplecharacteristics></video></media></file>
</clipitem></track></video></media></sequence></xmeml>"#
            )
        };
        let here = clip.to_string_lossy().replace(' ', "%20").replace('&', "%26").replace('\u{e9}', "e%CC%81"); // NFD, as Final Cut writes it
        for (url, how) in [
            (format!("file://localhost{here}"), "where it is"),
            ("file://localhost/C%3a/Shoot/media/day%201/Caf%C3%A9%20%26.mp4".into(), "from Windows"),
            ("file:///Volumes/Gone/media/day%201/Cafe%CC%81%20%26.mp4".into(), "from another Mac"),
            ("file://nas/shoot/media/day%201/Caf%C3%A9%20%26.mp4".into(), "from a server"),
        ] {
            let f = dir.join("in.xml");
            std::fs::write(&f, item(&url)).unwrap();
            let r = import_file(&f).unwrap();
            assert_eq!((r.clips, r.missing_media), (1, 0), "{how}: {}", r.to_markdown());
            let p = &r.project.assets[0].path;
            assert!(p.starts_with('/') && crate::paths::same(p, &clip.to_string_lossy()), "{how}: {p}");
            assert_eq!(r.project.assets[0].name(), "Caf\u{e9} &.mp4", "{how}");
            // and out again: the file it names is there
            let out = crate::engine::xmeml::export_xmeml(&r.project);
            let url = out.split("<pathurl>").nth(1).unwrap().split("</pathurl>").next().unwrap();
            assert!(url.starts_with("file://localhost/") && url.is_ascii() && Path::new(&from_pathurl(url)).is_file(), "{url}");
        }
        // EDL: a bare name and a Windows path both land on the file in the sub-folder
        std::fs::write(dir.join("media/b.mov"), b"x").unwrap();
        for name in ["b.mov", r"E:\Shoot\media\b.mov"] {
            let f = dir.join("in.edl");
            std::fs::write(&f, format!("TITLE: Cafe\u{301}\nFCM: NON-DROP FRAME\n\n001  B V C 01:00:00:00 01:00:02:00 00:00:00:00 00:00:02:00\n* FROM CLIP NAME: {name}\n")).unwrap();
            let r = import_file(&f).unwrap();
            assert_eq!(r.project.assets[0].path, dir.join("media/b.mov").to_string_lossy(), "{name}: {}", r.to_markdown());
            assert_eq!(r.project.name, "Caf\u{e9}");
        }
        // Shotcut on Windows: drive paths are absolute, whatever root the file names
        let f = dir.join("in.mlt");
        std::fs::write(
            &f,
            r#"<?xml version="1.0"?><mlt root="C:/Shoot"><profile width="640" height="360" frame_rate_num="25" frame_rate_den="1"/>
<producer id="a" in="0" out="49"><property name="mlt_service">avformat</property><property name="resource">C:/Shoot/media/b.mov</property><property name="length">50</property></producer>
<playlist id="p0"><entry producer="a" in="0" out="49"/></playlist><tractor id="t"><track producer="p0"/></tractor></mlt>"#,
        )
        .unwrap();
        let r = import_file(&f).unwrap();
        assert_eq!(r.project.assets[0].path, dir.join("media/b.mov").to_string_lossy(), "{}", r.to_markdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A placeholder holds the library row until the probe lands; adopting it rebuilds the clip that
    /// was dropped on the timeline in the meantime (real duration, real audio streams, same start).
    #[test]
    fn placeholder_is_adopted_without_losing_the_clip() {
        let mut p = Project::new();
        let id = p.add_asset(placeholder(r"C:\media\late.mp4"));
        assert_eq!(p.asset(id).unwrap().duration, 0.0);
        p.insert_asset_clips(id, 3.0, None);
        let placed = p.all_clips().count();
        assert_eq!(placed, 1, "one MIN_CLIP stand-in while the duration is unknown");

        assert!(adopt(&mut p, id, asset(r"C:\media\late.mp4", 2)));
        assert_eq!(p.asset(id).unwrap().duration, 10.0);
        let clips: Vec<(f64, f64)> = p.all_clips().map(|(_, c)| (c.start, c.duration)).collect();
        assert_eq!(clips.len(), 3, "video + its two audio streams: {clips:?}");
        assert!(clips.iter().all(|(s, d)| (*s - 3.0).abs() < 1e-9 && (*d - 10.0).abs() < 1e-9), "{clips:?}");
        // adopting again (a re-probe of the same file) must not multiply the clips
        assert!(adopt(&mut p, id, asset(r"C:\media\late.mp4", 2)));
        assert_eq!(p.all_clips().count(), 3);
        assert!(!adopt(&mut p, 999, asset(r"C:\media\gone.mp4", 0)), "unknown asset id");
    }

    /// The UI-thread half of an import is only the placeholders: ten files must hand back a receiver
    /// immediately, long before any probe could have run. Backend::Mf keeps the check from spawning
    /// ten ffprobe children and skewing the timing-sensitive tests beside it.
    /// forum-crash: a bad file fails alone, whether its probe panics or hangs.
    #[test]
    fn a_panicking_or_hung_probe_fails_alone() {
        let ms = std::time::Duration::from_millis;
        let r: Result<u8, String> = guarded(ms(2000), || panic!("decoder blew up"));
        assert_eq!(r.unwrap_err(), "probe crashed");
        let t0 = std::time::Instant::now();
        let r: Result<u8, String> = guarded(ms(100), || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            Ok(1)
        });
        assert!(r.unwrap_err().contains("too long"));
        assert!(t0.elapsed() < ms(1500), "the caller moved on at the timeout");
        assert_eq!(guarded(ms(2000), || Ok::<u8, String>(7)), Ok(7));
    }

    #[test]
    fn probe_async_does_not_block_the_caller() {
        let files: Vec<(Id, String)> = (1..=10).map(|i| (i as Id, format!(r"C:\nope\{i}.mp4"))).collect();
        let paths: Vec<String> = files.iter().map(|(_, p)| p.clone()).collect();
        let t = std::time::Instant::now();
        let rx = probe_async(files, Backend::Mf);
        let spent = t.elapsed();
        assert!(spent < std::time::Duration::from_millis(50), "import blocked the UI thread for {spent:?}");
        assert!(paths.iter().any(|p| is_probing(p)), "the library needs to know these are still loading");
        // drain, so the worker is done and PROBING is clean again before anything else looks
        for _ in 0..paths.len() {
            assert!(rx.recv().unwrap().asset.is_err(), "nothing is at those paths");
        }
        assert!(paths.iter().all(|p| !is_probing(p)));
    }

    // ---- ws:media-library ----

    #[test]
    fn detect_sequence_finds_a_numbered_run_and_ignores_a_lone_still() {
        let dir = std::env::temp_dir().join(format!("se-seq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // a run with a gap (0003 missing) and a decoy with a different extension
        for n in [1, 2, 4, 10] {
            std::fs::write(dir.join(format!("shot_{n:04}.png")), b"x").unwrap();
        }
        std::fs::write(dir.join("shot_0005.tif"), b"x").unwrap();
        std::fs::write(dir.join("lone_0001.png"), b"x").unwrap();
        std::fs::write(dir.join("pair_01.png"), b"x").unwrap();
        std::fs::write(dir.join("pair_02.png"), b"x").unwrap();
        std::fs::write(dir.join("poster.png"), b"x").unwrap();
        for n in 1..=3 {
            std::fs::write(dir.join(format!("IMG_{n:04}.jpg")), b"x").unwrap();
        }

        let seq = detect_sequence(&dir.join("shot_0002.png")).expect("a 4-frame run");
        assert_eq!(seq.pattern, "shot_*.png");
        assert_eq!(seq.ext, "png");
        assert_eq!(seq.dir, dir);
        let names: Vec<String> = seq.frames.iter().map(|p| p.file_name().unwrap().to_string_lossy().into()).collect();
        assert_eq!(
            names,
            ["shot_0001.png", "shot_0002.png", "shot_0004.png", "shot_0010.png"],
            "numeric order, gaps ok"
        );
        assert!(detect_sequence(&dir.join("lone_0001.png")).is_none(), "one still is a still");
        assert!(detect_sequence(&dir.join("pair_01.png")).is_none(), "two is not a run");
        assert!(detect_sequence(&dir.join("poster.png")).is_none(), "no trailing number");
        assert!(detect_sequence(&dir.join("IMG_0001.jpg")).is_none(), "camera-roll jpgs never count");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relink_by_duration_matches_within_one_frame() {
        let src = crate::media::ffpipe::tests::test_mp4(); // 4 s
        let dir = std::env::temp_dir().join(format!("se-relink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // renamed AND moved one level down: only the duration can find it
        std::fs::copy(&src, dir.join("sub").join("renamed.mp4")).unwrap();
        let hit = relink_by_duration(&dir, "original.mp4", 4.0 + 0.5 / 30.0, 30.0);
        assert_eq!(hit, Some(dir.join("sub").join("renamed.mp4")), "half a frame off still matches");
        assert!(relink_by_duration(&dir, "original.mp4", 6.0, 30.0).is_none(), "two seconds off does not");
        assert!(relink_by_duration(&dir, "original.mp4", 0.0, 30.0).is_none(), "an unprobed asset never guesses");
        assert!(relink_by_duration(&dir, "original.wav", 4.0, 30.0).is_none(), "extension must match");
        // by name wins without probing anything
        std::fs::write(dir.join("original.mp4"), b"x").unwrap();
        assert_eq!(relink_by_duration(&dir, "original.mp4", 99.0, 30.0), Some(dir.join("original.mp4")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relocate_report_updates_issues_and_missing_count() {
        let dir = std::env::temp_dir().join(format!("se-relocate-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.mp4"), b"x").unwrap();
        let mut p = Project::new();
        p.add_asset(asset(r"Z:\gone\a.mp4", 0));
        p.add_asset(asset(r"Z:\gone\b.mp4", 0));
        let mut r = ImportReport {
            project: p,
            issues: vec![
                Issue {
                    level: Level::Warning,
                    subject: "clip 'a.mp4'".into(),
                    detail: r"media not found: Z:\gone\a.mp4 (relink it in the library)".into(),
                },
                Issue {
                    level: Level::Warning,
                    subject: "clip 'b.mp4'".into(),
                    detail: r"media not found: Z:\gone\b.mp4 (relink it in the library)".into(),
                },
            ],
            clips: 2,
            tracks: 1,
            missing_media: 2,
        };
        assert_eq!(relocate_report(&mut r, &dir), 1);
        assert_eq!(r.missing_media, 1);
        assert_eq!(r.project.assets[0].path, dir.join("a.mp4").to_string_lossy());
        assert_eq!(r.issues[0].level, Level::Ok, "the found file's warning is downgraded in place");
        assert!(r.issues[0].detail.starts_with("relinked to "));
        assert_eq!(r.issues[1].level, Level::Warning, "the still-missing one keeps its warning");
        assert_eq!(r.project.assets[1].path, r"Z:\gone\b.mp4");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

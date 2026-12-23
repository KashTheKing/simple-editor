//! ---- ws:transcript-captions ----
//! App-level glue for transcripts: the ACT_HANDLERS arm for the six unbound Actions (clip menu
//! "Transcript ▸ Transcribe… / View transcript / Export transcript…", Get captions, Remove fillers,
//! Toggle transcript), the FRAME_HOOK that runs whisper / tracking / TTS jobs - the Subtitles pane's
//! Transcribe button included, so its result lands whether or not the pane is still drawn (progress
//! toasts via `feedback::Toast`, results applied on the UI thread as ONE labeled undo step). View
//! transcript / Get captions open the Transcript pane (`transcript_pane`, ws:panels-multiscreen).
//!
//! Every job started here carries an OUTER `Progress` that only completes once its result is in the
//! project - so an MCP `transcribe.run`/`media.transcribe`/`tracking.run`/`tts.speak` reply
//! (`poll_mcp` replies when the job's `Progress` is done) never lands before `media.transcript` /
//! `clip.get` can see the words / keyframes.

use super::feedback::{Toast, ToastKind};
use super::*;
use crate::engine::fast_whisper::{self, Engine};
use crate::engine::tracking::TrackJob;
use crate::engine::transcribe::{self, Options};
use crate::engine::tts;
use crate::ui::{confirm, transcript_ui};

/// A whisper run (clip menu, Subtitles pane, MCP tool): the raw job, the source → timeline map,
/// whether to also generate cues.
struct TranscribeRun {
    clip: Id,
    map: (f64, f64),
    job: transcribe::Job,
    outer: Arc<Progress>,
    gen_cues: bool,
    label: String,
    /// ws:addon-faster-whisper: why the engine asked for did not run (it was not installed).
    note: Option<&'static str>,
}

/// `tracking.run`: `TrackJob` polled on a worker (see `App::start_tracking`); the points land in
/// `points` and, with `apply`, onto the clip's X/Y when done.
struct TrackingRun {
    clip: Id,
    inner: Arc<Progress>,
    points: Arc<Mutex<Vec<(f32, f32, f32)>>>,
    apply: bool,
    outer: Arc<Progress>,
}

/// A `tts::speak_to_wav` job; on success the WAV is imported onto the Voiceover track at its `Place`,
/// linked to `link_to`.
struct TtsRun {
    inner: Arc<Progress>,
    /// The WAV, probed on the TTS worker - `finish_tts` adopts it instead of running ffprobe here.
    probed: tts::ProbedWav,
    out: PathBuf,
    link_to: Option<Id>,
    place: Place,
    outer: Arc<Progress>,
}

// ---- ws:addon-voice ----
/// Where a spoken clip lands: at a time, or right after the previous clip of its group (a script's
/// untimed lines, one after another from where the group started).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    At(f64),
    After(u64),
}

/// A request waiting for the one speech job at a time (a neural engine loads its model per job: two at
/// once would double the memory and both run slower).
struct QueuedSpeech {
    speech: tts::Speech,
    link_to: Option<Id>,
    place: Place,
    outer: Arc<Progress>,
}

/// Seconds between the clips of a spoken script.
const LINE_GAP: f64 = 0.3;

#[derive(Default)]
pub(super) struct TranscriptState {
    runs: Vec<TranscribeRun>,
    tracking: Vec<TrackingRun>,
    tts: Vec<TtsRun>,
    // ---- ws:addon-voice ----
    tts_queue: std::collections::VecDeque<QueuedSpeech>,
    /// Group -> where its next clip goes (`Place::After`).
    tts_cursors: std::collections::HashMap<u64, f64>,
    tts_groups: u64,
    /// A model download started from the clip menu / palette; `Some(clip)` = transcribe it when done.
    download: Option<(Arc<Progress>, Option<Id>)>,
    /// Last finished whisper run per clip: None = ok, Some(error). What `transcribe.status` reports
    /// once a run has left `runs` (an `async:true` caller has no other way to see a failure).
    finished: Vec<(Id, Option<String>)>,
    /// ws:addon-faster-whisper: what the last finished run per clip used (engine, words pinned, fallback).
    run_info: Vec<(Id, Value)>,
}

/// `transcribe.status`: "running" (+ fraction/status), "done", "failed" (+ error) or "none".
pub(super) fn status_json(app: &App, clip: Id) -> Value {
    let mut v = if let Some(r) = app.transcript.runs.iter().find(|r| r.clip == clip) {
        json!({"clip_id": clip, "state": "running", "fraction": r.job.progress.fraction(), "status": r.job.progress.status(), "engine": r.job.engine.id(), "fallback": r.note})
    } else {
        match app.transcript.finished.iter().find(|f| f.0 == clip) {
            Some((_, None)) => json!({"clip_id": clip, "state": "done"}),
            Some((_, Some(e))) => json!({"clip_id": clip, "state": "failed", "error": e}),
            None => json!({"clip_id": clip, "state": "none"}),
        }
    };
    // ws:addon-faster-whisper: the last run's engine and the add-on itself
    if v["state"] != "running" {
        if let Some((_, info)) = app.transcript.run_info.iter().find(|f| f.0 == clip) {
            v["run"] = info.clone();
        }
    }
    let (engine, align, _) = app.pick_engine(None, None);
    v["engine_default"] = json!(engine.id());
    v["align_default"] = json!(align);
    v["addon"] = fast_whisper::status_json();
    v
}

fn record_finished(app: &mut App, clip: Id, err: Option<String>) {
    app.transcript.finished.retain(|f| f.0 != clip);
    app.transcript.finished.push((clip, err));
}

// ---- ws:jobs-panel ----
impl TranscriptState {
    /// Every running job here as (kind, label, progress) rows for the Jobs pane (read-only).
    pub(super) fn jobs(&self) -> Vec<super::jobs_pane::ProgJob> {
        use crate::ui::jobs_ui::JobKind;
        let mut v = Vec::new();
        v.extend(self.runs.iter().map(|r| (JobKind::Transcribe, r.label.clone(), r.job.progress.clone())));
        v.extend(self.tracking.iter().map(|r| (JobKind::Tracking, "Tracking".to_string(), r.inner.clone())));
        v.extend(self.tts.iter().map(|r| (JobKind::Tts, "Speech".to_string(), r.inner.clone())));
        v.extend(self.download.iter().map(|(p, _)| (JobKind::ModelDownload, "whisper model".to_string(), p.clone())));
        v
    }
}

/// The clip the menu/palette actions target: the first selected clip with footage, else the first
/// selected clip at all (a right-click selects the clip under the pointer first - timeline/mod.rs).
fn first_clip(app: &App) -> Option<Id> {
    app.selection
        .iter()
        .find(|&&id| app.project.clip(id).is_some_and(|c| c.uses_asset()))
        .or(app.selection.first())
        .copied()
}

/// "tiny.en" out of "tiny.en - fastest".
fn short_model(name: &str) -> &str {
    name.split(" - ").next().unwrap_or(name)
}

fn progress_toast(app: &mut App, msg: impl Into<String>, p: &Arc<Progress>) {
    let mut t = Toast::new(msg);
    t.progress = Some(p.clone());
    app.push_toast(t);
}

/// Ask to install faster-whisper with the model Settings names (no transcriber on this Mac).
#[cfg(target_os = "macos")]
pub(super) fn offer_faster_whisper(app: &mut App) {
    use crate::engine::fast_whisper;
    if fast_whisper::installing().is_some() {
        return app.toast("faster-whisper is still installing - see Jobs");
    }
    let file = transcribe::MODELS[transcribe::default_model()].1;
    crate::ui::confirm::ask_app(
        "Install faster-whisper?",
        format!(
            "Turning speech into text runs on faster-whisper, an optional add-on (about {} MB with its model, on this Mac's \
             processor).\nDownload and install it now? Nothing else is sent anywhere. Remove it any time in Settings ▸ Add-ons.",
            fast_whisper::install_mb(file)
        ),
        move |app| {
            let p = fast_whisper::start_install(file);
            progress_toast(app, "Installing faster-whisper - try again when it is done", &p);
        },
    );
}

/// Transcribe `clip` now, or - with no model yet - offer the download first (a non-blocking confirm
/// naming the exact size; the clip is transcribed as soon as the model lands). Never silently fetches.
fn transcribe_or_offer(app: &mut App, clip: Id) {
    let (engine, _, _) = app.pick_engine(None, None);
    if engine == Engine::WhisperCpp && transcribe::exe().is_none() {
        #[cfg(target_os = "macos")]
        offer_faster_whisper(app);
        #[cfg(windows)]
        app.toast(transcribe::install_hint());
        return;
    }
    if let Err(e) = transcribe::target_for(&app.project, clip) {
        app.toast(e);
        return;
    }
    let (name, file, mb) = app.subtitles_ui.transcribe.model();
    // ws:addon-faster-whisper: faster-whisper has its own copy of each model
    if engine == Engine::Faster && !fast_whisper::have_model(file) {
        if app.transcript.download.as_ref().is_some_and(|(p, _)| !p.is_done()) {
            app.toast("The faster-whisper model is still downloading - the clip is transcribed when it lands");
            return;
        }
        let mb = fast_whisper::model_mb(file);
        confirm::ask_app(
            "Get captions",
            format!(
                "Transcribing needs the faster-whisper model {} - download {mb} MB once from huggingface.co into {}?\n\
                 The clip is transcribed as soon as it lands.",
                short_model(name),
                transcribe::models_dir().display()
            ),
            move |app| app.transcript.download = Some((fast_whisper::download_model(file), Some(clip))),
        );
        return;
    }
    if engine == Engine::WhisperCpp && !transcribe::have_model(file) {
        if app.transcript.download.as_ref().is_some_and(|(p, _)| !p.is_done()) {
            app.toast("The whisper model is still downloading - the clip is transcribed when it lands");
            return;
        }
        confirm::ask_app(
            "Get captions",
            format!(
                "Transcribing needs the whisper model {} - download {mb} MB once from huggingface.co into {}?\n\
                 The clip is transcribed as soon as it lands.",
                short_model(name),
                transcribe::models_dir().display()
            ),
            move |app| app.transcript.download = Some((transcribe::download_model(file), Some(clip))),
        );
        return;
    }
    if let Err(e) = app.transcribe_clip(clip, None, None, true, false, None, None) {
        app.toast(e);
    }
}

/// Write `words` as `format` (or by `path`'s extension, default txt). Shared by the menu's
/// "Export transcript…" and the `transcript.export` tool.
pub(super) fn write_transcript(
    clip: Id,
    words: &[(f64, f64, String)],
    path: &Path,
    format: Option<&str>,
) -> Result<&'static str, String> {
    let fmt = match format {
        Some(f) => transcribe::export_format(f).ok_or_else(|| format!("unknown format '{f}' (txt, srt or json)"))?,
        None => path.extension().and_then(|e| e.to_str()).and_then(transcribe::export_format).unwrap_or("txt"),
    };
    std::fs::write(path, transcribe::export_transcript(fmt, clip, words))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(fmt)
}

/// "Export transcript…": an rfd SAVE dialog (a file picker, not a blocking Yes/No), format by the
/// chosen extension.
fn export_dialog(app: &mut App) {
    let Some(clip) = first_clip(app) else {
        app.toast("Select a transcribed clip first");
        return;
    };
    let Some(words) = app.project.transcript(clip).map(|t| t.words.clone()) else {
        app.toast("No transcript yet - right-click the clip ▸ Transcript ▸ Transcribe… first");
        return;
    };
    let name = transcript_ui::clip_label(&app.project, clip);
    let Some(path) = rfd::FileDialog::new()
        .add_filter("Plain text", &["txt"])
        .add_filter("SubRip subtitles", &["srt"])
        .add_filter("JSON", &["json"])
        .set_file_name(format!("{name}.txt"))
        .save_file()
    else {
        return;
    };
    match write_transcript(clip, &words, &path, None) {
        Ok(fmt) => app.toast_with_folder(format!("Transcript exported as .{fmt}"), path),
        Err(e) => app.toast(e),
    }
}

/// `Action::RemoveFillers`, Mark-instead first: the first press drops a range marker per filler (so
/// the hits can be looked over), the next press cuts them and takes the marks away.
fn remove_fillers_action(app: &mut App) {
    let clip =
        app.subtitles_ui.transcript.clip.or_else(|| first_clip(app)).filter(|&c| app.project.transcript(c).is_some());
    let Some(clip) = clip else {
        app.toast("No transcript to clean - transcribe a clip first");
        return;
    };
    let words = app.project.transcript(clip).map(|t| t.words.clone()).unwrap_or_default();
    let ranges = {
        let fillers: Vec<&str> = app.settings.filler_words.iter().map(String::as_str).collect();
        transcribe::filler_ranges(&words, &fillers, app.settings.filler_pad_ms)
    };
    if ranges.is_empty() {
        app.toast("No filler words found");
        return;
    }
    let before = app.project.to_json();
    let marks = std::mem::take(&mut app.subtitles_ui.transcript.filler_marks);
    if marks.is_empty() {
        let ids = transcript_ui::mark_ranges(&mut app.project, &words, &ranges);
        app.subtitles_ui.transcript.filler_marks.clone_from(&ids);
        app.push_undo_labeled(before, "Mark Fillers");
        app.fire_markers_added(&ids);
        app.after_edit();
        app.toast(format!("Marked {} filler(s) - Remove Filler Words again to cut them", ids.len()));
        return;
    }
    for id in marks {
        app.project.remove_marker(id);
    }
    let n = app.project.cut_word_ranges(clip, &ranges);
    if n == 0 {
        app.run_rollback(before);
        app.toast("Nothing cut - the track is locked, or the clip has a speed ramp");
        return;
    }
    app.push_undo_labeled(before, "Remove Fillers");
    app.after_edit();
    app.toast_undo(format!("Removed {} filler(s)", ranges.len()), Action::Undo);
}

pub(super) fn act(app: &mut App, a: Action) -> bool {
    match a {
        Action::TranscribeClip => {
            match first_clip(app) {
                Some(c) => transcribe_or_offer(app, c),
                None => app.toast("Select a video or audio clip to transcribe"),
            }
            true
        }
        Action::ViewTranscript => {
            // ws:panels-multiscreen: the Transcript pane, on this clip's words (was a window)
            let c = first_clip(app);
            transcript_pane::open(app, c, c.is_some_and(|c| app.project.transcript(c).is_none()));
            true
        }
        Action::ExportTranscript => {
            export_dialog(app);
            true
        }
        Action::ToggleTranscript => {
            app.toggle_pane(Pane::Transcript); // ws:panels-multiscreen
            true
        }
        Action::GetCaptions => {
            // the button itself lives in the Subtitles pane and names the size - surface it there
            // rather than fetching from a palette row that can't show the MB before the click
            transcript_pane::open(app, None, true); // ws:panels-multiscreen: the Transcribe section's pane
            let (name, file, mb) = app.subtitles_ui.transcribe.model();
            if transcribe::have_model(file) {
                app.toast(format!(
                    "whisper {} is already downloaded - select a clip and Transcribe",
                    short_model(name)
                ));
            } else {
                app.toast(format!(
                    "Subtitles ▸ Transcribe… ▸ \"Get captions\" downloads whisper {} ({mb} MB) once",
                    short_model(name)
                ));
            }
            true
        }
        Action::RemoveFillers => {
            remove_fillers_action(app);
            true
        }
        _ => false,
    }
}

impl App {
    /// Start whisper on `clip` as a background job (word timings always on): the words are written
    /// to `Project.transcripts` when it finishes (`finish_transcribe`), with cues generated too when
    /// `gen_cues`. `model` = a `transcribe::MODELS` name/file (default: the pane's pick). The returned
    /// `Progress` is the OUTER one (done only once the project holds the result). `islands` = split
    /// the audio at long silences (`autocut::loud_segments` over the cached waveform, the same detector
    /// as `autocut.detect`) and run whisper per island so word timings can't drift across pauses.
    pub(super) fn transcribe_clip(
        &mut self,
        clip: Id,
        model: Option<&str>,
        language: Option<&str>,
        gen_cues: bool,
        islands: bool,
        engine: Option<Engine>,
        align: Option<bool>,
    ) -> Result<Arc<Progress>, String> {
        let (engine, align, note) = self.pick_engine(engine, align);
        if engine == Engine::WhisperCpp && transcribe::exe().is_none() {
            return Err(transcribe::install_hint());
        }
        let t = transcribe::target_for(&self.project, clip)?;
        let file: &'static str = match model.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => transcribe::MODELS
                .iter()
                .find(|(n, f, _)| *f == m || n.starts_with(m) || short_model(n) == m)
                .map(|m| m.1)
                .ok_or_else(|| {
                    let names: Vec<&str> = transcribe::MODELS.iter().map(|m| short_model(m.0)).collect();
                    format!("unknown model '{m}' (one of: {})", names.join(", "))
                })?,
            None => self.subtitles_ui.transcribe.model().1,
        };
        if engine == Engine::Faster && !fast_whisper::have_model(file) {
            return Err(format!(
                "faster-whisper model {} is not downloaded (transcribe.install with engine=faster-whisper, or the Transcript pane's Get captions)",
                fast_whisper::model_key(file)
            ));
        }
        if engine == Engine::WhisperCpp && !transcribe::have_model(file) {
            return Err(format!("model {file} is not downloaded (transcribe.install, or Subtitles ▸ Get captions)"));
        }
        if self.transcript.runs.iter().any(|r| r.clip == clip) {
            return Err("that clip is already being transcribed".into());
        }
        let islands = if islands {
            let c = self.project.clip(clip).ok_or("no such clip")?;
            let stream = c.audio_stream;
            let peaks = self
                .waveforms
                .get(&t.path, stream)
                .ok_or("waveform still computing - try again in a moment (islands need it)")?;
            let loud = crate::engine::autocut::loud_segments(
                &peaks,
                t.src_start,
                t.src_dur,
                &crate::engine::autocut::AutoCutParams::default(),
            );
            let isl = transcribe::islands_from_ranges(&loud, transcribe::ISLAND_GAP);
            if isl.is_empty() {
                return Err("no speech found in that clip (silence detection found nothing loud)".into());
            }
            isl
        } else {
            Vec::new()
        };
        let st = &self.subtitles_ui.transcribe;
        let job = transcribe::start(Options {
            path: t.path,
            src_start: t.src_start,
            src_duration: t.src_dur,
            model: file.to_string(),
            language: language.map(str::to_string).unwrap_or_else(|| st.language.clone()),
            words: true,
            prompt: st.prompt.clone(),
            islands,
            engine,
            align,
        });
        let outer = Progress::new();
        let label = format!("Transcribing {}…", transcript_ui::clip_label(&self.project, clip));
        self.transcript.runs.push(TranscribeRun {
            clip,
            map: (t.offset, t.scale),
            job,
            outer: outer.clone(),
            gen_cues,
            label,
            note,
        });
        Ok(outer)
    }

    /// ws:addon-faster-whisper: the engine and "Precise word timing" a run uses - `asked` / `align`
    /// (tool arguments) over `Settings.transcribe_engine` / `transcribe_align`, faster-whisper falling
    /// back to whisper.cpp when the add-on is not installed (the note says so).
    pub(super) fn pick_engine(&self, asked: Option<Engine>, align: Option<bool>) -> (Engine, bool, Option<&'static str>) {
        let (engine, note) = fast_whisper::resolve(asked, &self.settings.transcribe_engine, fast_whisper::available());
        (engine, engine == Engine::Faster && align.unwrap_or(self.settings.transcribe_align), note)
    }

    /// `tracking.run`: NCC point-track `clip` on a worker (`TrackJob` polled there, its progress
    /// forwarded), the path applied as X/Y keyframes when done if `apply`.
    pub(super) fn start_tracking(
        &mut self,
        clip: Id,
        rect: (f32, f32, f32, f32),
        search: f32,
        backward: bool,
        apply: bool,
    ) -> Result<Arc<Progress>, String> {
        let mut job = TrackJob::start(&self.project, clip, rect, search, 0, backward, self.backend())?;
        let points: Arc<Mutex<Vec<(f32, f32, f32)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = points.clone();
        // ponytail: busy-poll the channel-based TrackJob at a short interval instead of restructuring
        // it around Progress - smallest diff that presents the uniform Job contract.
        let inner = export::spawn_job("tracking", move |prog| {
            loop {
                if prog.is_cancelled() {
                    return Err(export::CANCELLED.into());
                }
                let running = job.poll();
                prog.set(job.progress.clamp(0.0, 0.99), "Tracking…");
                if !running {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            if job.points.len() < 2 {
                return Err("nothing was tracked (no frames decoded)".into());
            }
            *sink.lock().unwrap_or_else(|e| e.into_inner()) = std::mem::take(&mut job.points);
            prog.set(1.0, "Done");
            Ok(())
        });
        let outer = Progress::new();
        self.transcript.tracking.push(TrackingRun { clip, inner, points, apply, outer: outer.clone() });
        Ok(outer)
    }

    /// `tts.speak`: synthesize `speech` into a cached WAV, placed on the Voiceover track at `at` (linked
    /// to `link_to`, a text clip) once it is written.
    pub(super) fn speak(&mut self, speech: tts::Speech, link_to: Option<Id>, at: f64) -> Result<Arc<Progress>, String> {
        if speech.text.trim().is_empty() {
            return Err("nothing to say".into());
        }
        Ok(self.queue_speech(speech, link_to, Place::At(at.max(0.0))))
    }

    /// Queue one spoken clip (the Speech panel, `tts.speak`). The returned progress completes once the
    /// clip is on the timeline.
    pub(super) fn queue_speech(&mut self, speech: tts::Speech, link_to: Option<Id>, place: Place) -> Arc<Progress> {
        let outer = Progress::new();
        self.transcript.tts_queue.push_back(QueuedSpeech { speech, link_to, place, outer: outer.clone() });
        outer
    }

    /// A new group of one-after-another clips starting at `start` (`Place::After`).
    pub(super) fn transcript_new_group(&mut self, start: f64) -> u64 {
        self.transcript.tts_groups += 1;
        let g = self.transcript.tts_groups;
        self.transcript.tts_cursors.insert(g, start.max(0.0));
        g
    }
}

fn finish_transcribe(app: &mut App, run: TranscribeRun) {
    // ws:addon-faster-whisper: what ran, for transcribe.status
    let info = run.job.info();
    let detail = json!({"engine": run.job.engine.id(), "aligned": info.aligned, "language": info.language, "device": info.device, "secs": (info.secs * 100.0).round() / 100.0, "fallback": run.note});
    app.transcript.run_info.retain(|f| f.0 != run.clip);
    app.transcript.run_info.push((run.clip, detail));
    if let Some(e) = run.job.progress.error() {
        app.push_toast(Toast::new(format!("Transcribe failed: {e}")).kind(ToastKind::Error));
        record_finished(app, run.clip, Some(e.clone()));
        run.outer.finish(Some(e));
        return;
    }
    if app.project.clip(run.clip).is_none() {
        let e = "the clip was deleted while it was being transcribed".to_string();
        record_finished(app, run.clip, Some(e.clone()));
        run.outer.finish(Some(e));
        return;
    }
    record_finished(app, run.clip, None);
    let mut segs = run.job.segments();
    transcribe::retime(&mut segs, run.map.0, run.map.1);
    let words: Vec<(f64, f64, String)> = segs.iter().map(|s| (s.start, s.end, s.text.clone())).collect();
    let before = app.project.to_json();
    app.project.set_transcript(run.clip, words.clone());
    let mut generated = Vec::new();
    if run.gen_cues {
        let (group, max_chars, lines, min_dur) = {
            let st = &app.subtitles_ui.transcribe;
            (st.group.clone(), st.max_chars, st.lines, st.min_dur)
        };
        let sentences = transcribe::group_words(&words, &group);
        let cont = (app.project.subtitle_cont_prefix.clone(), app.project.subtitle_cont_suffix.clone());
        let cues = transcribe::to_cues(&sentences, max_chars, lines, min_dur, (&cont.0, &cont.1));
        generated = cues.iter().map(|(s, e, t)| app.project.add_cue(*s, *e, t.clone())).collect();
    }
    app.subtitles_ui.transcribe.adopt(run.clip, run.map, words.clone(), generated.clone());
    app.push_undo_labeled(before, "Transcribe");
    app.after_edit();
    let name = transcript_ui::clip_label(&app.project, run.clip);
    let cues = if generated.is_empty() { String::new() } else { format!(", {} caption(s)", generated.len()) };
    let how = match (run.job.engine, info.aligned) {
        (Engine::Faster, 0) => " (faster-whisper)".to_string(),
        (Engine::Faster, n) => format!(" (faster-whisper, {n} pinned to the audio)"),
        (Engine::WhisperCpp, _) => String::new(),
    };
    app.push_toast(Toast::new(format!("Transcribed {name}: {} words{cues}{how}", words.len())).kind(ToastKind::Success));
    run.outer.finish(None);
}

fn finish_tracking(app: &mut App, run: TrackingRun) {
    if let Some(e) = run.inner.error() {
        app.push_toast(Toast::new(format!("Tracking failed: {e}")).kind(ToastKind::Error));
        run.outer.finish(Some(e));
        return;
    }
    let points = std::mem::take(&mut *run.points.lock().unwrap_or_else(|e| e.into_inner()));
    if run.apply {
        let before = app.project.to_json();
        if app.project.apply_path(run.clip, &points) {
            app.push_undo_labeled(before, "Track");
            app.after_edit();
            app.push_toast(
                Toast::new(format!("Tracked {} frames onto the clip's X/Y", points.len())).kind(ToastKind::Success),
            );
        } else {
            app.toast("Tracking found too few points to write a path");
        }
    }
    run.outer.finish(None);
}

fn finish_tts(app: &mut App, run: TtsRun) {
    if let Some(e) = run.inner.error() {
        if run.inner.is_cancelled() {
            // cancelling one line of a script cancels the lines still waiting behind it
            if let Place::After(g) = run.place {
                let (gone, keep): (Vec<_>, Vec<_>) =
                    app.transcript.tts_queue.drain(..).partition(|q| q.place == Place::After(g));
                app.transcript.tts_queue = keep.into();
                for q in gone {
                    q.outer.finish(Some(export::CANCELLED.into()));
                }
            }
        } else {
            app.push_toast(Toast::new(format!("Speech failed: {e}")).kind(ToastKind::Error));
        }
        run.outer.finish(Some(e));
        return;
    }
    let note = Some(run.inner.status()).filter(|s| s.contains("not installed"));
    // ws:job-completion-hitches: the WAV was probed on the TTS worker; the add/insert/link below still
    // runs synchronously right here, so the clip ids are final and the link survives - an async import
    // whose later `adopt` re-creates the clips would break it (`tts_finish_keeps_link_ids_final`)
    let asset = match super::tools_export::take_probed(&run.probed) {
        Ok(a) => a,
        Err(e) => {
            app.push_toast(Toast::new(format!("Speech WAV unreadable: {e}")).kind(ToastKind::Error));
            run.outer.finish(Some(e));
            return;
        }
    };
    let len = asset.duration;
    let at = match run.place {
        Place::At(t) => t,
        Place::After(g) => app.transcript.tts_cursors.get(&g).copied().unwrap_or(app.playhead),
    };
    if let Place::After(g) = run.place {
        app.transcript.tts_cursors.insert(g, at + len + LINE_GAP);
    }
    let before = app.project.to_json();
    place_tts(&mut app.project, asset, at, run.link_to);
    app.push_undo_labeled(before, "Speak");
    app.after_edit();
    match note {
        Some(n) => app.push_toast(Toast::new(n).kind(ToastKind::Error)),
        None => app.toast_with_folder("Speech placed on the Voiceover track", run.out.clone()),
    }
    run.outer.finish(None);
}

/// The audio track named "Voiceover" (made at the bottom when there is none).
fn voiceover_track(project: &mut Project) -> usize {
    if let Some(i) = project.tracks.iter().position(|t| t.kind == TrackKind::Audio && t.name == "Voiceover") {
        return i;
    }
    let i = project.add_track(TrackKind::Audio);
    project.tracks[i].name = "Voiceover".into();
    i
}

/// Add the probed WAV, lay its clips down at `at` and link them to `link_to` (when it still exists) -
/// all in one synchronous pass so the ids being linked are the ones that stay. Returns the new clips.
fn place_tts(project: &mut Project, asset: crate::model::Asset, at: f64, link_to: Option<Id>) -> Vec<Id> {
    let aid = project.add_asset(asset);
    let track = voiceover_track(project);
    let new = project.insert_asset_clips_ranged(aid, at, None, Some(track), None);
    if let Some(tc) = link_to.filter(|&tc| project.clip(tc).is_some()) {
        let link = match project.clip(tc).map(|c| c.link) {
            Some(l) if l != 0 => l,
            _ => project.new_id(),
        };
        for id in new.iter().copied().chain(std::iter::once(tc)) {
            if let Some(c) = project.clip_mut(id) {
                c.link = link;
            }
        }
    }
    new
}

/// FRAME_HOOK: settings ↔ section sync, the section's app-level requests, and every running job.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    // Settings.filler_words <-> the section's chip list (this module owns both ends; the section has
    // no Settings)
    {
        let st = &mut app.subtitles_ui.transcript;
        if st.fillers_dirty {
            app.settings.filler_words.clone_from(&st.fillers);
            app.settings.filler_pad_ms = st.filler_pad_ms;
            app.settings.save();
            st.fillers_dirty = false;
        } else if st.fillers != app.settings.filler_words || st.filler_pad_ms != app.settings.filler_pad_ms {
            st.fillers.clone_from(&app.settings.filler_words);
            st.filler_pad_ms = app.settings.filler_pad_ms;
        }
    }
    // ws:addon-faster-whisper: Settings.transcribe_engine / transcribe_align <-> the Transcribe section
    {
        let st = &mut app.subtitles_ui.transcribe;
        let mut save = false;
        if let Some(e) = st.engine_pick.take() {
            app.settings.transcribe_engine = e.id().to_string();
            save = true;
        }
        if let Some(a) = st.align_pick.take() {
            app.settings.transcribe_align = a;
            save = true;
        }
        if save {
            app.settings.save();
        }
        let (engine, _, _) = app.pick_engine(None, None);
        let st = &mut app.subtitles_ui.transcribe;
        st.engine = engine;
        st.engine_setting = Engine::parse(&app.settings.transcribe_engine);
        st.align = app.settings.transcribe_align;
    }
    // the Transcript section's "Transcribe selected clip" and the Transcribe section's button
    let wants = [app.subtitles_ui.transcript.want_transcribe.take(), app.subtitles_ui.transcribe.want.take()];
    for clip in wants.into_iter().flatten() {
        transcribe_or_offer(app, clip);
    }
    // ws:addon-voice: the menu's Speak text... opens the Speech section of the Voiceover pane
    if std::mem::take(&mut app.subtitles_ui.transcript.want_speech) {
        app.surface(Pane::Voiceover);
    }
    if let Some((p, clip)) = app.transcript.download.clone() {
        if p.is_done() {
            app.transcript.download = None;
            match p.error() {
                Some(e) => app.push_toast(Toast::new(format!("Model download failed: {e}")).kind(ToastKind::Error)),
                None => {
                    app.push_toast(Toast::new("whisper model downloaded").kind(ToastKind::Success));
                    if let Some(c) = clip {
                        transcribe_or_offer(app, c);
                    }
                }
            }
        } else {
            progress_toast(app, "Downloading the whisper model…", &p);
        }
    }
    let mut i = 0;
    while i < app.transcript.runs.len() {
        let r = &app.transcript.runs[i];
        if r.job.progress.is_done() {
            let run = app.transcript.runs.remove(i);
            finish_transcribe(app, run);
        } else {
            let (label, p) = (r.label.clone(), r.job.progress.clone());
            progress_toast(app, label, &p);
            i += 1;
        }
    }
    let mut i = 0;
    while i < app.transcript.tracking.len() {
        if app.transcript.tracking[i].inner.is_done() {
            let run = app.transcript.tracking.remove(i);
            finish_tracking(app, run);
        } else {
            let p = app.transcript.tracking[i].inner.clone();
            progress_toast(app, "Tracking…", &p);
            i += 1;
        }
    }
    let mut i = 0;
    while i < app.transcript.tts.len() {
        if app.transcript.tts[i].inner.is_done() {
            let run = app.transcript.tts.remove(i);
            finish_tts(app, run);
        } else {
            i += 1;
        }
    }
    // ws:addon-voice: one speech job at a time, in order (so a script's lines land one after another)
    if app.transcript.tts.is_empty() {
        if let Some(q) = app.transcript.tts_queue.pop_front() {
            let out = Settings::cache_dir().join("tts").join(q.speech.cache_name());
            let (inner, probed) = tts::speak_to_wav(&q.speech, &out, app.backend());
            app.transcript.tts.push(TtsRun { inner, probed, out, link_to: q.link_to, place: q.place, outer: q.outer });
        }
    }
    let t = &app.transcript;
    let busy = t.download.is_some()
        || !t.runs.is_empty()
        || !t.tracking.is_empty()
        || !t.tts.is_empty()
        || !t.tts_queue.is_empty();
    if busy {
        ctx.request_repaint_after(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- ws:addon-faster-whisper ----
    fn scratch_app() -> App {
        let scratch = std::env::temp_dir().join(format!("se-fw-ctl-test-{}", std::process::id()));
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(scratch);
        let app = App::build(&egui::Context::default(), None, None);
        *crate::settings::TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()) = None;
        app
    }

    /// The faster-whisper engine asked for (by the setting or a tool argument) without the add-on runs
    /// whisper.cpp instead, says so, and never turns Precise word timing on for it; transcribe.status
    /// always reports the add-on.
    #[test]
    fn faster_whisper_falls_back_to_whisper_cpp_when_not_installed() {
        let mut app = scratch_app();
        let installed = fast_whisper::available();
        app.settings.transcribe_engine = "faster-whisper".into();
        app.settings.transcribe_align = true;
        let (engine, align, note) = app.pick_engine(None, None);
        if installed {
            assert_eq!((engine, align, note), (Engine::Faster, true, None));
        } else {
            assert_eq!((engine, align), (Engine::WhisperCpp, false));
            assert!(note.is_some_and(|n| n.contains("whisper.cpp ran")), "{note:?}");
        }
        // a tool argument wins over the setting
        let (engine, align, note) = app.pick_engine(Some(Engine::WhisperCpp), Some(true));
        assert_eq!((engine, align, note), (Engine::WhisperCpp, false, None));
        app.settings.transcribe_align = false;
        if installed {
            assert_eq!(app.pick_engine(None, None).1, false);
            assert_eq!(app.pick_engine(None, Some(true)).1, true);
        }
        let v = status_json(&app, 12345);
        assert_eq!(v["state"], "none");
        assert_eq!(v["addon"]["name"], "faster-whisper");
        assert_eq!(v["addon"]["installed"], installed);
        assert_eq!(v["engine_default"], if installed { "faster-whisper" } else { "whisper.cpp" });
    }

    /// `transcribe.run` / `media.transcribe` refuse an engine they do not know, before anything starts.
    #[test]
    fn transcribe_tools_take_engine_and_align() {
        let mut app = scratch_app();
        for name in ["transcribe.run", "media.transcribe"] {
            let def = super::super::tools_transcript::TOOLS.iter().find(|t| t.name == name).unwrap();
            assert!(def.args.iter().any(|a| a.starts_with("engine:")) && def.args.iter().any(|a| a.starts_with("align:")), "{name}");
        }
        let clip = 1; // the engine is checked before the clip is looked up
        let def = super::super::tools_transcript::TOOLS.iter().find(|t| t.name == "transcribe.run").unwrap();
        let r = (def.run)(&mut app, &json!({"clip_id": clip, "engine": "nope"}));
        assert!(r.is_err_and(|e| e.contains("unknown engine")));
    }

    #[test]
    fn write_transcript_picks_the_format_by_extension_or_name() {
        let dir = std::env::temp_dir().join(format!("se-transcript-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let words = vec![(0.0, 0.4, "Hello".to_string()), (0.5, 0.9, "there.".to_string())];
        let srt = dir.join("t.srt");
        assert_eq!(write_transcript(3, &words, &srt, None), Ok("srt"));
        assert!(std::fs::read_to_string(&srt).unwrap().starts_with("1\n00:00:00,000 --> "));
        let json = dir.join("t.json");
        assert_eq!(write_transcript(3, &words, &json, None), Ok("json"));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert_eq!(v["clip_id"], 3);
        // an explicit format wins over the extension; an unknown extension means plain text
        let odd = dir.join("t.transcript");
        assert_eq!(write_transcript(3, &words, &odd, Some("srt")), Ok("srt"));
        assert_eq!(write_transcript(3, &words, &odd, None), Ok("txt"));
        assert_eq!(std::fs::read_to_string(&odd).unwrap(), "Hello there.");
        assert!(write_transcript(3, &words, &odd, Some("docx")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- ws:job-completion-hitches ----
    /// The ids `finish_tts` links are exactly the ones `insert_asset_clips` returned - the whole
    /// add/insert/link runs in one synchronous pass, so no later `adopt` can re-create them.
    #[test]
    fn tts_finish_keeps_link_ids_final() {
        let mut p = Project::new();
        p.add_track(TrackKind::Video);
        let target = Clip::new(p.new_id(), ClipKind::Video, "v", 1.0, 5.0);
        let tc = target.id;
        p.tracks[0].clips.push(target);
        let wav = crate::model::Asset {
            id: 0,
            path: "C:/tts.wav".into(),
            kind: ClipKind::Audio,
            duration: 2.0,
            width: 0,
            height: 0,
            fps: 0.0,
            audio_streams: vec![crate::model::AudioStreamInfo::default()],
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
        let new = place_tts(&mut p, wav, 1.0, Some(tc));
        assert!(!new.is_empty(), "the WAV landed as at least one clip");
        let link = p.clip(tc).unwrap().link;
        assert_ne!(link, 0, "the target got a fresh link id");
        for id in &new {
            let c = p.clip(*id).expect("the returned id is a real clip, not one a later adopt rebuilt");
            assert_eq!(c.link, link);
            assert_eq!(c.asset, p.assets.last().unwrap().id);
        }
        // a target that vanished meanwhile: the clips still land, just unlinked
        let mut q = Project::new();
        q.add_track(TrackKind::Video);
        let wav2 = crate::model::Asset {
            path: "C:/tts2.wav".into(),
            ..q.assets.first().cloned().unwrap_or_else(|| p.assets.last().unwrap().clone())
        };
        let new2 = place_tts(&mut q, wav2, 0.0, Some(999));
        assert!(new2.iter().all(|id| q.clip(*id).unwrap().link == 0));
    }

    #[test]
    fn short_model_name() {
        assert_eq!(short_model("tiny.en - fastest"), "tiny.en");
        assert_eq!(short_model("base"), "base");
    }
}

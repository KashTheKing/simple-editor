use super::*;

impl App {
    pub(super) fn poll_probes(&mut self, ctx: &egui::Context) {
        if self.probes.is_empty() {
            return;
        }
        let mut landed: Vec<crate::engine::import::Probed> = Vec::new();
        self.probes.retain(|rx| loop {
            match rx.try_recv() {
                Ok(p) => landed.push(p),
                Err(std::sync::mpsc::TryRecvError::Empty) => break true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break false,
            }
        });
        let mut any = false;
        let mut videos: Vec<crate::model::Asset> = Vec::new(); // ws:mixed-footage: the whole batch counts
        for p in landed {
            match p.asset {
                Ok(a) => {
                    if a.kind == crate::model::ClipKind::Video {
                        let mut v = a.clone();
                        v.id = p.id;
                        videos.push(v);
                    }
                    any |= crate::engine::import::adopt(&mut self.project, p.id, a);
                    self.settings.touch_recent(&p.path);
                }
                Err(e) => {
                    self.project.remove_asset(p.id);
                    self.toast(format!("Can't import {}: {e}", p.path));
                    any = true;
                }
            }
        }
        if any {
            // ws:project-color-fps: a video whose format differs (or the first into an empty project)
            // asks "Match project to this video?" - ws:mixed-footage: every video of the batch counts
            self.offer_match_batch(&videos);
            self.footage_landed(&videos);
            self.settings.save();
            self.after_edit();
        }
        if !self.probes.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    /// Start / stop the screen recorder with the options the window built (also driven by focus when
    /// `capture_on_blur` is on, which rebuilds them from settings + the window's region).
    pub(super) fn start_screen_capture(&mut self, opts: crate::engine::capture::ScreenCaptureOptions) {
        if self.screen_rec.is_some() || self.ffmpeg_missing() {
            return;
        }
        #[cfg(target_os = "macos")]
        if !self.capture_allowed(&opts) {
            return;
        }
        let out = opts.out.clone();
        if let Some(dir) = out.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // the meter taps and the idle preview let go of the devices / the screen before the recording
        self.capture_ui.meter_taps.clear();
        self.capture_ui.meter_slots.clear();
        self.capture_ui.meter_key.clear();
        self.capture_ui.preview = None;
        // the stop hotkey always; with Hide on Record also the Stop pill, and our windows go away first
        let hide = if self.settings.capture_hide { crate::engine::rec_pill::our_windows() } else { Vec::new() };
        let wake = self.capture_ui.ctx.clone();
        let hotkey = crate::engine::rec_pill::parse_hotkey(&self.settings.capture_stop_hotkey);
        let hiding = !hide.is_empty();
        let pill = guarded(move || {
            crate::engine::rec_pill::Pill::start(move || if let Some(c) = &wake { c.request_repaint() }, hotkey, hide)
        });
        self.capture_ui.hotkey_error = pill.as_ref().and_then(|p| p.hotkey_error.clone());
        if hiding {
            // ponytail: one short wait on the UI thread (it is being hidden anyway) so the minimise
            // animation is over before the first frame; a timer would need frames a minimised window may not get
            std::thread::sleep(Duration::from_millis(400));
        }
        match guarded(|| crate::engine::capture::start_screen(opts)) {
            Some(Ok(c)) => {
                #[cfg(target_os = "macos")]
                if let Some(p) = &pill {
                    p.attach(&c);
                }
                self.screen_rec = Some((c, out));
                self.capture_ui.pill = pill;
            }
            Some(Err(e)) => {
                drop(pill); // brings the windows back
                self.toast(format!("Screen recording failed: {e}"));
            }
            None => self.toast("Screen recording is not available in this build"),
        }
    }

    pub(super) fn stop_screen_capture(&mut self) {
        let Some((c, out)) = self.screen_rec.take() else { return };
        self.capture_ui.pill = None; // restores what Hide on Record hid
        #[cfg(target_os = "macos")]
        {
            self.capture_ui.paused = false;
        }
        let done = c.progress();
        if guarded(move || c.stop()).is_none() {
            return;
        }
        // imported once ffmpeg has finished, the pieces are muxed and the mp4 probes - not on "exists"
        self.import_recording(out, None, Some(done));
    }

    /// Record a voiceover take at the playhead. `from_playhead` rolls the timeline under it (from the
    /// playhead, never rewinding to 0 at the end), so what you say lines up with what you hear.
    pub(super) fn start_voiceover(&mut self, opts: crate::engine::capture::VoiceoverOptions, from_playhead: bool) {
        if self.voice_rec.is_some() {
            return;
        }
        #[cfg(windows)] // (a Mac records it without ffmpeg)
        if self.ffmpeg_missing() {
            return;
        }
        #[cfg(target_os = "macos")]
        if crate::mac::access::of(crate::mac::access::Kind::Mic) == crate::mac::access::Access::Denied {
            return self.push_toast(feedback::Toast::new(crate::mac::access::MIC_OFF).kind(feedback::ToastKind::Error));
        }
        let out = opts.out.clone();
        if let Some(dir) = out.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match guarded(|| crate::engine::capture::start_voiceover(opts)) {
            Some(Ok(c)) => {
                if from_playhead {
                    self.seek(self.playhead);
                    self.player.roll();
                }
                self.voice_rec = Some((c, out, (self.playhead, self.player.is_playing())));
            }
            Some(Err(e)) => self.toast(format!("Voiceover failed: {e}")),
            None => self.toast("Voiceover recording is not available in this build"),
        }
    }

    /// Per frame: a take that ended by itself (the microphone is off or was unplugged, the disk is full) stops here,
    /// as with the Stop button. Its error is said when `poll_recordings` looks at it.
    pub(super) fn poll_voiceover(&mut self) {
        let done = self.voice_rec.as_ref().map(|(c, _, _)| c.progress()).filter(|p| p.is_done());
        let Some(p) = done else { return };
        if p.error().is_none() {
            #[cfg(windows)]
            let why = "The voiceover ended by itself";
            #[cfg(target_os = "macos")] // `mac::voiceover` leaves the reason there
            let why = p.status();
            self.toast(why);
        }
        self.stop_voiceover();
    }

    pub(super) fn stop_voiceover(&mut self) {
        let Some((c, out, (at, rolling))) = self.voice_rec.take() else { return };
        let lead = c.lead_in();
        let done = c.progress();
        self.player.pause();
        if guarded(move || c.stop()).is_none() {
            return;
        }
        self.capture_ui.last_take = Some((at, out.clone()));
        self.import_recording(out, Some(take_placement(at, rolling, lead)), Some(done));
    }

    /// Retake: throw the last voiceover take away (its clips in one undo step; one still being finalised
    /// is never placed) and park the playhead where it started, so the next take records from there.
    pub(super) fn drop_last_take(&mut self) {
        let Some((at, out)) = self.capture_ui.last_take.take() else { return };
        self.pending_recordings.retain(|r| r.out != out);
        let ids = take_clips(&self.project, &out);
        if !ids.is_empty() {
            self.push_undo();
            self.project.delete_clips(&ids, false);
            self.after_edit();
        }
        self.seek(at);
    }

    /// A finished recording: import it and (for a voiceover) drop it on the timeline at `at`. ffmpeg
    /// finalises the container a moment after it is asked to stop, so the file is waited for by
    /// `poll_recordings` (per frame, up to 3 s) - never with a sleep on this thread.
    pub(super) fn import_recording(&mut self, out: PathBuf, at: Option<f64>, done: Option<Arc<Progress>>) {
        self.pending_recordings.push(PendingRecording {
            out,
            at,
            deadline: Instant::now() + Duration::from_secs(3),
            done,
            recovered: false,
            snapshot: false,
        });
    }

    /// parity-webcam: Screen Snapshot of the pane's source on a background thread (with Hide on Record
    /// our windows step aside first; a webcam never needs that), imported like a recording. False when it
    /// can't start (no ffmpeg, a snapshot already running).
    pub(super) fn take_snapshot(&mut self) -> bool {
        if self.pending_recordings.iter().any(|r| r.snapshot && r.done.as_ref().is_some_and(|p| !p.is_done())) {
            return false;
        }
        #[cfg(windows)] // (a Mac takes it without ffmpeg)
        if self.ffmpeg_missing() {
            return false;
        }
        let src = capture_ui::source_of(&self.capture_ui, &self.screens.monitors);
        let webcam = matches!(src, crate::engine::capture::CaptureSource::Webcam(_));
        #[cfg(target_os = "macos")]
        if !self.snapshot_allowed(webcam) {
            return false;
        }
        if webcam {
            self.capture_ui.preview = None; // lets go of the camera now; `feed_preview` keeps it closed
            self.capture_ui.snapping = true;
        }
        let hide = if self.settings.capture_hide && !webcam { crate::engine::rec_pill::our_windows() } else { Vec::new() };
        let out = capture_ui::snapshot_path(&self.settings, &self.capture_ui);
        let delay = self.settings.snapshot_delay.min(60) as f64;
        let p = crate::engine::capture::snapshot(src, self.settings.capture_cursor, out.clone(), delay, hide);
        self.pending_recordings.push(PendingRecording {
            out,
            at: None,
            deadline: Instant::now() + Duration::from_secs(3),
            done: Some(p),
            recovered: false,
            snapshot: true,
        });
        true
    }

    /// Screen recordings a crash or power cut left as pieces in the capture folder: finish each on a
    /// background thread; `poll_recordings` imports the result (or says why it couldn't).
    pub(super) fn recover_recordings(&mut self) {
        let dir = capture_ui::capture_dir(&self.settings);
        for json in guarded(|| crate::engine::capture::unfinished(&dir)).unwrap_or_default() {
            let Some(parts) = crate::engine::capture::read_parts(&json) else { continue };
            let p = Progress::new();
            let q = p.clone();
            std::thread::spawn(move || q.finish(crate::engine::capture::finalize(&json).err()));
            self.pending_recordings.push(PendingRecording {
                out: parts.out,
                at: None,
                deadline: Instant::now(),
                done: Some(p),
                recovered: true,
                snapshot: false,
            });
        }
    }

    // ---- ws:job-completion-hitches ----
    /// Per frame: import every recording whose file has landed; give up on those past their deadline.
    pub(super) fn poll_recordings(&mut self, ctx: &egui::Context) {
        if self.pending_recordings.is_empty() {
            return;
        }
        let now = Instant::now();
        let pending = std::mem::take(&mut self.pending_recordings);
        for r in pending {
            // a capture with a progress is ready when it finished cleanly; its error is already plain words
            let step = match &r.done {
                Some(p) if !p.is_done() => RecordingStep::Wait,
                Some(p) => match p.error() {
                    Some(e) if e == crate::engine::export::CANCELLED => continue,
                    Some(e) => {
                        let dir = r.out.parent().map(PathBuf::from).unwrap_or_default();
                        self.push_toast(feedback::Toast::with_folder(e, dir).kind(feedback::ToastKind::Error));
                        continue;
                    }
                    None => recording_step(r.out.exists(), now, now + Duration::from_secs(1)),
                },
                None => recording_step(r.out.exists(), now, r.deadline),
            };
            match step {
                RecordingStep::Wait => self.pending_recordings.push(r),
                RecordingStep::Import => {
                    let recovered = r.recovered;
                    let name = r.out.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.place_recording(r.out, r.at);
                    if recovered {
                        self.toast(format!("Recovered an unfinished screen recording: {name}"));
                    }
                }
                RecordingStep::GiveUp => self.toast(format!("Recording not written: {}", r.out.display())),
            }
        }
        if !self.pending_recordings.is_empty() {
            self.animate_until(ctx, Instant::now() + Duration::from_millis(50));
        }
    }

    /// Per frame: apply a finished `timeline.import` job's report (the MCP reply follows in
    /// `poll_mcp`, later this same frame, so a caller's next read sees the project already swapped).
    pub(super) fn poll_timeline_imports(&mut self, ctx: &egui::Context) {
        if self.pending_timeline_imports.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_timeline_imports);
        for (prog, holder, replace) in pending {
            if !prog.is_done() {
                self.pending_timeline_imports.push((prog, holder, replace));
                continue;
            }
            let Some(report) = holder.lock().unwrap_or_else(|e| e.into_inner()).take() else { continue };
            if replace {
                self.set_project(report.project, None);
            } else {
                self.import_ui.report = Some(report);
                self.import_ui.open = true;
                self.import_ui.taken = false;
            }
        }
        self.animate_until(ctx, Instant::now() + Duration::from_millis(200));
    }

    fn place_recording(&mut self, out: PathBuf, at: Option<f64>) {
        let name = out.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if at.is_none() && !self.settings.capture_auto_import {
            let dir = out.parent().map(PathBuf::from).unwrap_or_default();
            self.toast_with_folder(format!("Recording saved: {name}"), dir);
            return;
        }
        let ids = self.import_files(&[out.clone()]);
        if at.is_none() {
            if put_in_bin(&mut self.project, &ids, &self.settings.capture_bin) {
                self.after_edit();
            }
        }
        match at {
            Some(t) => {
                self.push_undo();
                self.place_assets(&ids, t, None, DropMode::Place);
                self.after_edit();
                self.toast("Voiceover placed on the timeline");
            }
            None => {
                self.library.tab = 0;
                self.library.selected = ids.last().copied();
                let what = if out.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) { "Snapshot" } else { "Recording" };
                self.toast(format!("{what} imported: {}", out.file_name().unwrap_or_default().to_string_lossy()));
            }
        }
    }

    /// dshow audio inputs, asked for once (the ffmpeg device probe takes ~a second).
    pub(super) fn audio_inputs(&mut self) -> Vec<(String, bool)> {
        // ws:page-switch-freeze: probed in the background (5-16 s of ffmpeg on some machines); empty until then
        if self.audio_inputs.is_none() {
            self.audio_inputs = crate::engine::capture::audio_devices_nonblocking(wake_ui);
        }
        self.audio_inputs.clone().unwrap_or_default()
    }

    /// The input list is still being probed (`audio_inputs` answers empty meanwhile).
    pub(super) fn audio_inputs_pending(&self) -> bool {
        self.audio_inputs.is_none()
    }

    /// Screen-capture options for the record-on-blur path: what the pane's Record button would use.
    pub(super) fn blur_capture_options(&self) -> crate::engine::capture::ScreenCaptureOptions {
        capture_ui::new_screen_options(&self.settings, &self.capture_ui, &self.screens.monitors)
    }

    // ---------------- UI pieces ----------------

    /// `--screenshot <out.ppm>`: save the first rendered frame and exit.
    pub(super) fn screenshot_tick(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        // save when the screenshot event arrives
        let img = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                // untagged only: a tagged one is an MCP `ui.screenshot` (tools_uikit.rs), not ours
                egui::Event::Screenshot { image, user_data, .. } if user_data.data.is_none() => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = img {
            let [w, h] = img.size;
            let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in &img.pixels {
                data.extend_from_slice(&[p.r(), p.g(), p.b()]);
            }
            let _ = std::fs::write(&path, data);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.screenshot = None;
            return;
        }
        // shoot as soon as the first rendered frame is on screen (or after the timeout when nothing renders).
        // SE_SCREENSHOT_DELAY=<seconds> waits instead, for checks that need caches (thumbnails) warmed up;
        // SE_SCREENSHOT_WHEN=<file> waits until that file exists, so a script can drive the UI over MCP first
        // (scripts/docs-shots.ps1 - unlike a live ui.screenshot, this path still captures while Windows is locked).
        let elapsed = self.started.elapsed().as_secs_f32();
        let delay: Option<f32> = std::env::var("SE_SCREENSHOT_DELAY").ok().and_then(|v| v.parse().ok());
        let ready = match (std::env::var_os("SE_SCREENSHOT_WHEN"), delay) {
            (Some(f), _) => std::path::Path::new(&f).exists(),
            (None, Some(d)) => elapsed > d,
            (None, None) => self.first_frame_at.is_some() || elapsed > 2.5,
        };
        if !self.screenshot_requested && ready {
            self.screenshot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Proxy media: keep an all-intra low-res proxy built for every video asset and hand the map to
    /// the player. Rescans every 2 s (a handful of stat calls); one ffmpeg transcode at a time.
    /// ponytail: no per-asset badge yet - the preview shows one aggregate "Building proxy" line.
    pub(super) fn sync_proxies(&mut self) {
        // background workers (proxy, HTML, thumbnails, transcribe) step aside while anything plays
        let playing = self.player.is_playing() || self.source.as_ref().is_some_and(|s| s.player.is_playing());
        crate::media::bg::set_playing(playing);
        if let Some((src, _, p)) = &self.proxy_job {
            if !p.is_done() {
                return;
            }
            if let Some(e) = p.error() {
                eprintln!("proxy for {src}: {e}");
                if e != crate::engine::export::CANCELLED {
                    crate::media::proxy::set_failed(src);
                    let name = std::path::Path::new(src).file_name().unwrap_or_default().to_string_lossy();
                    let t = feedback::Toast::new(format!("No proxy for {name}: the build failed. The original plays instead"));
                    self.push_toast(t.kind(feedback::ToastKind::Error));
                }
            }
            self.proxy_job = None;
            self.proxy_scan_at = None; // pick up the finished file (and start the next) right away
        }
        if self.proxy_scan_at.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.proxy_scan_at = Some(Instant::now() + Duration::from_secs(2));
        let h = self.settings.proxy_height.max(120);
        let mut map = std::collections::HashMap::new();
        let mut want: Option<(String, std::path::PathBuf)> = None;
        // HTML assets are mapped / built even with "Use proxies" off (that is about footage); their renders
        // are H.264 since html-v5, so only one bigger than 1080p still wants one (`proxy::wants`)
        let all = self.settings.use_proxies;
        {
            for a in &self.project.assets {
                // an existing proxy is used whatever the classification says (`proxy::usable`)
                if !(all || a.html.is_some()) || !crate::media::proxy::usable(a) {
                    continue;
                }
                let dst = crate::media::proxy::proxy_path(&a.path, crate::media::proxy::height_for(a, h));
                if dst.exists() {
                    map.insert(a.path.clone(), dst.to_string_lossy().into_owned());
                }
            }
            // ---- ws:jobs-panel ----
            let mut cands = proxy_candidates(&self.project.assets, h);
            if !all {
                cands.retain(|(src, _)| self.project.assets.iter().any(|a| a.path == *src && a.html.is_some()));
            }
            if !playing {
                order_by_playhead(&mut cands, &self.project, self.playhead);
                want = pick_next_proxy(&cands, self.proxy_next.as_deref());
            }
            if want.is_some() {
                self.proxy_next = None;
            }
        }
        if map != self.proxy_map {
            crate::media::proxy::set_ready(map.keys().cloned().collect()); // badges track the same push
            self.proxy_map = map.clone();
            if let Some(s) = self.source.as_mut() {
                s.player.set_proxies(map.clone()); // ws:play-source-monitor
            }
            self.player.set_proxies(map);
        }
        if let Some((src, dst)) = want {
            let found = crate::media::ffpipe::ffmpeg_exe().is_some();
            if crate::media::proxy::set_no_ffmpeg(!found) {
                let t = feedback::Toast::new("FFmpeg not found, so no proxies are built").kind(feedback::ToastKind::Warn);
                self.push_toast(t.action("Settings", Action::Settings));
            }
            if found {
                // ws:html-layer: an alpha source below the proxy height is built at its own height
                let ph = self.project.assets.iter().find(|a| a.path == src).map_or(h, |a| crate::media::proxy::height_for(a, h));
                let job = crate::media::proxy::generate(src.clone(), dst.clone(), ph);
                self.proxy_job = Some((src, dst, job));
            }
        }
    }
}

// ---- ws:jobs-panel ----
/// Only real video that out-sizes the proxy: images/audio gain nothing, and neither does footage
/// already at or below proxy resolution. Nor, yet, a file still being probed for an alpha channel:
/// that decides which proxy it gets (`proxy::has_alpha`), and the next scan asks again.
/// ws:html-layer: a source WITH alpha is eligible at any height (`proxy::eligible`).
fn proxy_eligible(a: &crate::model::Asset, h: u32) -> bool {
    crate::media::proxy::eligible(a, h)
}

/// Eligible assets whose proxy is not built yet (and whose source is on disk), in library order, but none
/// whose build failed this session -
/// the Jobs pane's "queued proxies" and `pick_next_proxy`'s input.
pub(super) fn proxy_candidates(assets: &[crate::model::Asset], h: u32) -> Vec<(String, std::path::PathBuf)> {
    assets
        .iter()
        .filter(|a| proxy_eligible(a, h) && !crate::media::proxy::failed(&a.path))
        .filter_map(|a| {
            let dst = crate::media::proxy::proxy_path(&a.path, crate::media::proxy::height_for(a, h));
            (!dst.exists() && std::path::Path::new(&a.path).exists()).then(|| (a.path.clone(), dst))
        })
        .collect()
}

/// Nearest to the playhead first: the distance from `at` to the closest timeline clip using the asset
/// (0 when the playhead is inside one). Sources no clip uses keep library order, after the rest.
pub(super) fn order_by_playhead(cands: &mut [(String, std::path::PathBuf)], p: &crate::model::Project, at: f64) {
    let dist = |path: &str| {
        let Some(id) = p.asset_by_path(path).map(|a| a.id) else { return f64::MAX };
        p.all_clips()
            .filter(|(_, c)| c.asset == id)
            .map(|(_, c)| (c.start - at).max(at - (c.start + c.duration)).max(0.0))
            .fold(f64::MAX, f64::min)
    };
    cands.sort_by(|a, b| dist(&a.0).total_cmp(&dist(&b.0))); // stable
}

/// Which proxy builds next: `want_next` (the Jobs pane's "Build next") when it is still a candidate,
/// else the first candidate in library order (the pre-pane behaviour).
pub(crate) fn pick_next_proxy(
    cands: &[(String, std::path::PathBuf)],
    want_next: Option<&str>,
) -> Option<(String, std::path::PathBuf)> {
    want_next.and_then(|w| cands.iter().find(|(p, _)| p == w)).or(cands.first()).cloned()
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn proxy_queue_is_nearest_to_playhead_first() {
        use crate::model::{Asset, Clip, ClipKind, Project};
        let mut p = Project::new();
        let mut add = |path: &str, start: f64| {
            let id = p.add_asset(Asset { path: path.into(), kind: ClipKind::Video, duration: 10.0, ..crate::engine::import::placeholder(path) });
            let cid = p.new_id();
            let mut c = Clip::new(cid, ClipKind::Video, "c", start, 10.0);
            c.asset = id;
            p.tracks[0].clips.push(c);
        };
        add("far", 100.0);
        add("near", 12.0);
        add("here", 0.0);
        let c = |s: &str| (s.to_string(), PathBuf::from(s));
        let mut cands = vec![c("unused"), c("far"), c("near"), c("here")];
        order_by_playhead(&mut cands, &p, 5.0);
        let names: Vec<_> = cands.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(names, ["here", "near", "far", "unused"]);
    }

    // ---- usability ----
    /// A source whose build failed is not a candidate again (it read "queued" for ever and was rebuilt every
    /// scan), until somebody asks for it or the file changes; its badge says so.
    #[test]
    fn a_failed_proxy_is_not_tried_again_until_asked() {
        use crate::media::proxy::{self, ProxyStatus};
        use crate::model::{Asset, ClipKind};
        let path = std::env::temp_dir().join(format!("se-failed-proxy-{}.mp4", std::process::id()));
        std::fs::write(&path, b"not a video").unwrap();
        let src = path.to_string_lossy().into_owned();
        let a = Asset { kind: ClipKind::Video, duration: 10.0, height: 2160, proxy: Some(true), ..crate::engine::import::placeholder(&src) };
        let assets = [a];
        let next = || pick_next_proxy(&proxy_candidates(&assets, 540), Some(&src)).map(|c| c.0);
        // (eligible once the background probe has looked at the file)
        let end = Instant::now() + Duration::from_secs(10);
        while next().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(next().as_deref(), Some(&*src));
        assert_eq!(proxy::status(&assets[0], true, 540), ProxyStatus::Queued);
        proxy::set_failed(&src);
        assert_eq!(next(), None);
        assert_eq!(proxy::status(&assets[0], true, 540), ProxyStatus::Failed);
        proxy::retry(&src);
        assert_eq!(next().as_deref(), Some(&*src));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn proxy_next_wins_over_library_order() {
        let c = |p: &str| (p.to_string(), PathBuf::from(format!("{p}.proxy")));
        let cands = vec![c("a"), c("b")];
        assert_eq!(pick_next_proxy(&cands, None).unwrap().0, "a", "library order by default");
        assert_eq!(pick_next_proxy(&cands, Some("b")).unwrap().0, "b", "Build next wins");
        // b already has a proxy / is missing on disk: `proxy_candidates` never lists it, so the
        // request falls back to library order instead of building something ineligible
        assert_eq!(pick_next_proxy(&cands[..1], Some("b")).unwrap().0, "a");
        assert!(pick_next_proxy(&[], Some("b")).is_none());
    }
}

// ---- ws:job-completion-hitches ----
/// A stopped recording whose container ffmpeg is still finalising - see `App::poll_recordings`.
pub(super) struct PendingRecording {
    pub(super) out: PathBuf,
    /// Voiceover: place it on the timeline here. Screen recording: library only.
    pub(super) at: Option<f64>,
    /// Only for a recording without `done`: how long to wait for the file to appear.
    pub(super) deadline: Instant,
    /// The capture's progress: the file is imported once it is done without an error.
    pub(super) done: Option<Arc<Progress>>,
    /// Finished from a crash's leftover pieces (`recover_recordings`).
    pub(super) recovered: bool,
    /// parity-webcam: a Screen Snapshot (a PNG), not a recording.
    pub(super) snapshot: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordingStep {
    Wait,
    Import,
    GiveUp,
}

/// Where a voiceover take lands: the playhead it started from, plus ffmpeg's device-open lead-in when
/// the timeline was rolling under it (sample 0 was captured that much later). A still timeline has no
/// lead-in to make up for.
pub(crate) fn take_placement(at: f64, rolling: bool, lead_in: f64) -> f64 {
    if rolling {
        at + lead_in
    } else {
        at
    }
}

/// The timeline clips cut from the recording at `out` (a voiceover take, for Retake).
pub(crate) fn take_clips(project: &Project, out: &std::path::Path) -> Vec<Id> {
    let Some(aid) = project.asset_by_path(&out.to_string_lossy()).map(|a| a.id) else { return Vec::new() };
    project.all_clips().filter(|(_, c)| c.asset == aid).map(|(_, c)| c.id).collect()
}

/// A finished screen recording's assets go into the chosen Library bin (made if it isn't there yet);
/// "" leaves them at the top level. True when something moved.
pub(crate) fn put_in_bin(project: &mut Project, ids: &[Id], bin: &str) -> bool {
    let bin = bin.trim().trim_matches('/');
    if bin.is_empty() || ids.is_empty() {
        return false;
    }
    project.add_folder(bin);
    for id in ids {
        if let Some(a) = project.asset_mut(*id) {
            a.folder = bin.to_string();
        }
    }
    true
}

/// The per-frame decision for one pending recording, pure so it is testable without a live `App`.
pub(crate) fn recording_step(exists: bool, now: Instant, deadline: Instant) -> RecordingStep {
    if exists {
        RecordingStep::Import
    } else if now < deadline {
        RecordingStep::Wait
    } else {
        RecordingStep::GiveUp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recording lands in the chosen bin, which is made when it's new ("Recordings" by default).
    #[test]
    fn recording_goes_into_the_chosen_bin() {
        let mut p = Project::default();
        let id = p.add_asset(crate::model::Asset {
            id: 0,
            path: "C:/rec/screen-1.mp4".into(),
            kind: crate::model::ClipKind::Video,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            audio_streams: Vec::new(),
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
        });
        assert!(put_in_bin(&mut p, &[id], " Recordings/ "));
        assert_eq!(p.asset(id).map(|a| a.folder.as_str()), Some("Recordings"));
        assert!(p.folder_names().contains(&"Recordings".to_string()), "the bin exists in the Library");
        assert!(!put_in_bin(&mut p, &[id], ""), "top level: nothing moves");
        assert_eq!(crate::settings::Settings::default().capture_bin, "Recordings");
    }

    #[test]
    fn recording_step_waits_imports_then_gives_up() {
        let now = Instant::now();
        let later = now + Duration::from_secs(3);
        assert_eq!(recording_step(false, now, later), RecordingStep::Wait);
        assert_eq!(recording_step(true, now, later), RecordingStep::Import);
        assert_eq!(recording_step(true, later, now), RecordingStep::Import, "a late file still imports");
        assert_eq!(recording_step(false, later, later), RecordingStep::GiveUp);
        assert_eq!(recording_step(false, later + Duration::from_secs(1), later), RecordingStep::GiveUp);
    }

    #[test]
    fn a_take_lands_after_the_lead_in_only_under_rolling_playback() {
        assert_eq!(take_placement(4.0, true, 0.8), 4.8, "from the playhead: sample 0 was heard 0.8 s in");
        assert_eq!(take_placement(4.0, false, 0.8), 4.0, "a still timeline: the take starts at the playhead");
    }

    #[test]
    fn retake_removes_only_the_last_takes_clips() {
        let mut p = Project::new();
        let take = PathBuf::from("C:/rec/voice-2.wav");
        let earlier = p.add_asset(crate::engine::import::placeholder("C:/rec/voice-1.wav"));
        let last = p.add_asset(crate::engine::import::placeholder(&take.to_string_lossy()));
        let ti = p.add_track(TrackKind::Audio);
        let ids: Vec<Id> = [earlier, last]
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                let id = p.new_id();
                let mut c = Clip::new(id, ClipKind::Audio, "vo", i as f64 * 5.0, 3.0);
                c.asset = a;
                p.tracks[ti].clips.push(c);
                id
            })
            .collect();
        assert_eq!(take_clips(&p, &take), vec![ids[1]]);
        p.delete_clips(&take_clips(&p, &take), false);
        assert!(take_clips(&p, &take).is_empty() && p.clip(ids[0]).is_some(), "the earlier take stays");
        assert!(take_clips(&p, Path::new("C:/rec/gone.wav")).is_empty());
    }

    #[test]
    fn import_recording_never_sleeps_on_the_caller() {
        let src = include_str!("jobs.rs");
        let start = src.find("fn import_recording(").expect("import_recording");
        let end = start + src[start..].find("\n    }\n").expect("end of fn");
        let body = &src[start..end];
        assert!(!body.contains("thread::sleep"), "import_recording must not block the UI thread:\n{body}");
        assert!(!body.contains("exists()"), "the file wait belongs to poll_recordings, per frame:\n{body}");
    }
}

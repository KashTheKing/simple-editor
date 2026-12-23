
Area: capture (screen, window, app, camera, microphone, system audio, pill). Branch mac/capture, 9 commits, tree clean.
Full suite (`--skip bench`): 2787 passed, 31 failed. The 31 are exactly the baseline failures (test0.txt), none from this area. Two unrelated tests are flaky under load: `linked_bins::a_missing_root_reads_offline...`, `library_ctl::connecting_loads_the_index_once`.

## Done
- Screen, region, window, app: `src/engine/sck.rs` (same API as wgc.rs, one pump thread) on `src/mac/capturekit.rs` (SCStream, 420v, BT.709, sRGB values). fps, cursor, scale, live preview. A resized window keeps its scale and is cropped or padded with black, as on Windows. "All screens" and a region across displays are one stream per display, placed side by side (not the main display only).
- Excluded from display captures: only what Windows excludes, i.e. the pill and the windows Hide on Record hides. Our editor window stays recordable otherwise.
- Camera: native AVCaptureSession (`src/mac/camera.rs`), not ffmpeg avfoundation. Formats, rates and names listed as in the dshow path; mirror; unplug ends the recording; photo snapshot. The round bubble is composited by us, not ffmpeg.
- Audio: system and per-app sound through SCStream (`audio_tap/process_tap.rs`), macOS 13+, no extra permission. Our own sound is in the system track, as on Windows. Microphones through cpal. Voiceover takes are native too (`src/mac/voiceover.rs`; ffmpeg's avfoundation keeps one buffer and can drop sound).
- Pause / resume (`src/engine/rec_pause.rs`), Mac only: Windows has none. The gap is closed at finalize (video still copied, sound cut to match); the sidecar has the pauses, so a crash keeps them.
- Encoder: h264_videotoolbox is the Mac default ("gpu"); over 4096 px a side it uses hevc_videotoolbox (tagged hvc1), because the hardware's H.264 fails there. x264 if neither works.
- Pill (`src/engine/rec_pill/panel.rs`): non-activating NSPanel on every Space: timer, Pause / Resume, Stop. Global stop hotkey through Carbon, no permission. "Ctrl" in the hotkey means Command or Control; Cmd / Option are accepted; Mac default Cmd+Shift+9.
- Permissions (`src/mac/access.rs`, `src/ui/capture_access.rs`, `src/ui/app/capture_access_ctl.rs`): rows with state and Allow / System Settings / Restart. Opening the pane never asks. Record asks, then starts by itself once camera / microphone are answered; the screen needs a restart.
- Small window pictures in the application list (macOS 14+), ~/Movies as default folder, Finder wording, `capture.screen` actions pause / resume.
- MAC-TODOs for screen-capture, rec-pill, system-audio, app-audio: gone. `src/mac/main_test.rs` runs AppKit tests on a real main thread (other areas can use it).

## Verified on this Mac (Screen Recording and Microphone were already allowed for the host app)
- Real ScreenCaptureKit: screen region recordings, preview fps, multi-track, kill mid-recording; a real helper window at 100 % and 50 % through bigger / smaller / back / closed, with exact colours; a kept-out window is absent from a display capture; thumbnail.
- Real sound: a quiet tone from another app was in App audio and system audio, 13 ms from its on-screen flash, and absent from Finder's App audio.
- Bench: 3024x1964 at 60 fps asked, 58.6 recorded; we use 18 % of a core, ffmpeg 19 % (dev build, loaded machine).
- Real microphone voiceover take: length and lead-in right.
- Pill: photographed; Stop, Pause, timer and minimise / restore of a real window, without taking focus. Hotkey: registration, "taken" and the handler, with a synthetic Carbon event.
- In the running app (background, scratch profile, through MCP): preview 30 fps, record / pause / resume / stop / import with 3 tracks, Hide on Record, a recording that ends by itself, snapshot. Looked at PNGs of the pane idle, paused, camera not allowed, and an application list row.
- Synthetic samples through the code after the callback: pictures, sound with gaps, bubble, mirrored camera, 5K HEVC, pause cut (sound checked to 20 ms), sharing stopped from the menu bar.

## NOT verified
- A real camera (source, bubble, photo): permission is "not asked" here. Run `cargo test a_camera_sends_pictures -- --ignored` once allowed.
- macOS's permission prompts, the screen row's not-allowed states on screen (tested headless only), System Settings links, auto-start after an answer.
- The hotkey pressed on a real keyboard, and clicks on the pill with a real mouse (clicks were `performClick`).
- The pill over full-screen apps and on other Spaces. Two or more displays (only synthetic). macOS 13-26 and Intel.
- Restart from inside a bundle: only the wait-then-reopen part ran, unbundled.
- The Windows build: not compiled.

## Merge
- Windows lines changed beyond an attribute, same behaviour, please review: capture.rs (`Ok(Capture {..})` spread over lines for a Mac field; `cmd.args(video_args(..))` split in two), capture_ui.rs (two tooltips through a `tip` variable), recorder_pane.rs (`"recording"` through a variable). In rec_pill.rs, `Pill` and its impls are now cfg(windows).
- Cargo.toml / Cargo.lock lines are copied from mac/decode, so they should merge without a conflict.
- Likely small conflicts: src/mac/mod.rs, src/settings.rs defaults, src/ui/app/mod.rs (one FRAME_HOOKS and one WINDOW_DRAWERS row), and mac/paths if it also fixes capture_dir and the `explorer` start.
- bundle: Info.plist needs NSCameraUsageDescription and NSMicrophoneUsageDescription (without them macOS kills the app when it asks), and NSCameraUseContinuityCameraDeviceType for iPhone cameras. Hardened runtime: the camera and audio-input entitlements. NSAudioCaptureUsageDescription is not needed by the recorder.
- input: the hotkey text field shows the raw "Cmd+Shift+9", not ⌘⇧9.

## Changelog (user-visible, Mac)
Screen recording of a screen, region, window or app, with system, microphone and per-app sound; webcam source and bubble; Pause / Resume; a Stop pill and Cmd+Shift+9 to stop from any app; hardware encoding; voiceover. macOS asks once for Screen Recording, Microphone and Camera.

## Follow-up ideas
- ScreenCaptureKit cannot tell two running copies of the same program apart for App audio; Core Audio process taps (14.4+) could.
- Hotkey letters go by a US keyboard's positions.
- A drag-to-pick region.

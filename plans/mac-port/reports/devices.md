
Area: devices and leftovers. Branch mac/devices, 6 commits on 6b5eba8 (feat/mac-port has moved on; not rebased), tree clean. No dependency added, no MAC-TODO of this area left.

## Done
- **Discs** (`src/engine/disc/discrec.rs`, replaces `drutil.rs`): DiscRecording.framework through objc2, loaded on first use (no start-up cost). Drives and the disc in them (type, blank, rewritable, free space, speeds), quick erase, eject, data disc, audio CD, speed, verify, progress with time left, Cancel. A data disc is written straight from the files (ISO 9660 + Joliet + UDF, no image on the Mac's disk first). An audio CD gets the exact gaps, gapless included (Windows always leaves 2 s). "Test only" checks everything and writes nothing, as on Windows. The image target stays `hdiutil`. With no burner the dialog says "No disc burner" beside "Burn to"; image files work.
- **ShuttlePRO / ShuttleXpress** (`src/mac/hid.rs`, `src/engine/shuttle.rs`): IOKit HID manager on the reader's own thread and run loop, plug in / unplug, a device another program holds is tried again. Only Contour's vendor id is opened, so no Input Monitoring prompt. Same `parse` / `Decoder` as Windows.
- **Audio output** (`src/mac/audio_out.rs`, for the editor and the player): cpal set the output device itself to 48 kHz for every program, and refuses a device that can't do it (AirPods with their microphone on, 24 kHz), which means silence. Now the system's default output unit converts, follows the default device, restarts when the device's rate changes, and leaves the user's sample rate alone. It reports the device's whole delay, so the player's picture follows Bluetooth by itself; the editor keeps the "Headphone delay" setting. `use crate::mac::audio_out as cpal` is the only change in the two callers. Automation runs (SE_BACKGROUND) and tests make no sound.
- **Awake** (`src/mac/power.rs`, `src/ui/app/awake_ctl.rs`): no App Nap, no idle sleep and the display stays on while playing or recording; every job of `export::spawn_job` (export, burn, stems, ...) keeps the Mac awake until it ends, the display may go dark. Background work (proxies, transcripts, HTML renders) holds nothing.
- **Memory**: the automatic cache counts two thirds of the RAM (graphics memory is the same chips): 2.7 GB on 16 GB, was 4. Under memory pressure the caches drop to a half, then an eighth, and come back.
- **Priorities**: `bg.rs` was right already (QoS classes); the player's audio thread now runs in the top class too.
- **Leftovers**: gated `exe_from_command` and `ids_of`. The other dead-code warnings exist on Windows too or belong to other areas. History's local time was right already.

## Verified, and how
- Trial merge of all nine branches (feat/mac-port, decode, input, fonts, window, addons, capture, bundle, paths) with this one: compiles; **`--selftest` passes completely**; whole suite 2969 passed, 1 failed (a timing test, see below); no MAC-TODO left in `src`. That merge was thrown away, not committed.
- This branch alone: whole suite 2761 passed, 31 failed, exactly the 31 of the baseline. Selftest: only the three `mf` steps fail (the AVFoundation stub, done in mac/decode).
- Idle CPU, 30 s, app in the background: 0.0 % windowed; 0.4 % in the 30 s right after hiding (empty project); 0.1 % hidden with a project open, a minute after playing.
- Playback 1080p60, 0 dropped, worst gap 19-26 ms: three windowed runs (one with builds running, load average 20-35) and two hidden. A third hidden run, on the busy machine, dropped 13 frames at a 250 ms ffmpeg decode stall. `pmset -g assertions` shows both holds while playing and none after.
- Audio out, on the real device with silence: opens in 10-18 ms, first buffer 37 ms after start, heard 28 ms later; a 37123 Hz stream plays at its rate while the device keeps its own; goes on after a forced restart; a paused stream stays paused.
- Discs: the framework reads our cue sheet back with the right track lengths and gaps (0, 1.5, 3 s) and can produce its data; the data track's size matches the image's; status, errors and Cancel against a fake burn object; drive and disc info against made-up dictionaries; `.iso` and `.bin` + `.cue` written from the running app over MCP; the dialog looked at as PNG.
- Shuttle: decoding, plug in / unplug and switch-off with reports in the device's 5-byte format (taken from the report layout, not captured from a device); waiting without a device sleeps.
- File drops: a fake AppKit drag into winit's own delegate in the running app: onto the timeline (lands at the pointer, 0.433 s), the Library (import only) and the viewer (at the playhead).

## NOT verified
- A real burn, erase or eject, and a real ShuttlePRO: no hardware here.
- Really unplugging headphones, picking another output or changing its rate while playing, and any Bluetooth device: that needs the user's hands or their settings. Only the code that handles it was run.
- Real memory pressure (needs root to simulate); the reaction to each level is tested.
- App Nap itself was not provoked; the holds are what was checked.
- Windows: cannot be compiled here. Re-read: Windows code is untouched but for attributes, one tooltip behind `cfg!(windows)` with the same text, and `disc.drives`' description split by cfg.

## For the merge
- Conflicts, all "keep both sides": `src/mac/mod.rs` (with fonts, window, addons, capture). Between the others: `src/player/mod.rs` (input / fonts, `PlayerApp::new`) and `src/ui/app/mod.rs` (a `#[cfg]` + `mod` pair beside mac/paths' `replaced_ctl`: each `mod` needs its own `#[cfg(target_os = "macos")]`).
- `awake_ctl::tick` reads `screen_rec` and `voice_rec`; if a recorder keeps its state elsewhere, add it there.
- The fake drag proves winit's file-list drops only. What a drag's modifiers do is in mac/input.
- Timing tests that fail now and then on a loaded Mac and pass alone: `player::engine::no_audio_tracks_decode_and_output_nothing` (the one failure above; it looks at the ring just after the device started taking from it), `playback::seek_while_playing_does_not_inflate_dropped_frames`, `player::engine::audio_only_decodes_no_video`.

## Not there on Windows, so not added
- CPU / GPU / memory-of-the-PC readings: the Performance pane shows only the app's own numbers (frames, decode, caches, disk), and those are right on a Mac.
- Dragging files out of the app; locale number formats.

## For the changelog
- macOS: burn audio CDs (with exact gaps, or none) and data discs, erase and eject with a USB burner; without one, disc images.
- macOS: Contour ShuttlePRO / ShuttleXpress.
- macOS: playing never changes the sound device's sample rate, works with every device, and follows headphones and a newly picked output.
- macOS: the Mac stays awake while playing, recording and exporting; the frame caches shrink when memory runs short.
- Docs: `website/docs/music-and-discs.mdx` and `streams-and-devices.mdx` should say USB burner / macOS.

## Ideas
- CD-Text on a real burn: the framework takes it from the cue sheet; `burn_audio` would need the titles.
- Fill in "Headphone delay" from the delay the device reports.
- File promises (dragging from Photos, or a screenshot's floating thumbnail): winit takes only real files.
- `perf.bench` ends early when playback stalls to buffer (all systems).
- cpal still opens microphones (`engine/voice.rs`, `audio_tap.rs`) at their default format, so it changes nothing there.

# macOS port

Simple Editor on macOS with the same features as on Windows, from one source tree. Built on `develop` (1.4.0)
with PR #178 (`claude/bold-meitner-jm7yz7`: the Aero look, the Navigator, the four-page bar and the rest of its 22 commits)
merged in, so this is the newest version of the app on both systems.

**Status 2026-12-23: built, on `feat/mac-port`, not released.** The native areas, Stage 3 and the fixes of two reviews are
merged and pass here (one M1 Pro, macOS 27). Left before a release:

1. Skydive's run of `skydive-tests.md` on a real desktop, on the release build: real mouse and keyboard, the system's file panels.
2. A run of the Windows build. Here it is type-checked only (`scripts/check-windows.sh`); `ci.yml` builds and tests both but has
   never run on GitHub.
3. The owner's part: sign and notarise (`SIGN_ID`, `NOTARY_PROFILE`), upload the Mac add-on programs, then commit their
   manifests (agents.md, "Releasing", steps 6 and 7).
4. Never tried for lack of hardware or permission: an Intel Mac, macOS 13 to 26, several displays, a webcam, a disc
   burner, a ShuttlePRO, the permission prompts, real full screen. Each report has its own "Not verified" list.

How it is built is in ARCHITECTURE.md ("Platforms"), how to work on it in agents.md ("Working on macOS").

## Rules

- The Windows build does not change: `#[cfg(windows)]` / `#[cfg(target_os = "macos")]` twins side by side, or a mac
  sibling file picked in the parent `mod` (`media/avf.rs` is `media::mf` on a Mac). Callers never know the platform.
- Apple helpers live in `src/mac/<subsystem>.rs`. Apple frameworks come through objc2 (already in the tree through
  eframe / cpal / rfd); no other new dependency.
- What cannot work fails soft, with a sentence that says what to do.

## Decisions

| Topic | Decision |
|---|---|
| Minimum | macOS 13.0, Apple silicon and Intel (one universal `.app`). An add-on that needs 13.4 says so. |
| Bundle | `Simple Editor.app`, id `com.kashtheking.simple-editor`, binary `simple-editor`, a DMG. Ad-hoc signed by default; `SIGN_ID` / `NOTARY_PROFILE` sign and notarise. |
| Decode | AVFoundation (hardware, zero-copy through IOSurface); ffmpeg for everything else. |
| ffmpeg | Found in Settings' folder, beside the app, in Homebrew / MacPorts; else a one-click in-app download with a checksum. Not bundled (small binary). A build without `zscale` is said so where HDR needs it. |
| Encoders | VideoToolbox (H.264, HEVC, ProRes), then x264 / x265. |
| Add-ons | `library/bin/<name>-mac-arm64.json` / `-mac-x64.json`, picked by `target_arch`. |
| Shortcuts | Command does what Ctrl does on Windows; real Control keeps working. Command+M minimises, Command+H hides, Command+Q quits (after the unsaved-changes prompt), Command+W closes the tab / player. Shown as ⌃⌥⇧⌘. The delete key deletes. Control+click is a right click. |
| Look | Aero, as #178 has it on Windows. The window's own appearance is light with it, so the lights and file panels match. |
| Scrolling | A mouse wheel zooms the timeline; two fingers pan it, a pinch or ⌘ with two fingers zooms. |
| Navigator | Hold Option alone. Not while a text box has the keyboard: Option types letters there. |
| Window | Native traffic lights over the app's own title row (full-size content view), native full screen. |
| Menu bar | App, Window and Help natively; the editor's own menu row stays. |
| Icons | A subset of Fluent UI System Icons (MIT) remapped to the Segoe codepoints, embedded in the Mac build only. |
| UI font | The system font (SF), Menlo / SF Mono for monospace. |
| Finder opens | A project opens in the running editor (after the unsaved prompt); a media file opens in a player process, as on Windows. |
| HTML layers | se-html, else any installed Chromium browser. |

## Stage 3: usable by Skydive (asked 2026-12-22)

Starts after the native backends are merged. Skydive operates the visible UI from screenshots, with mouse, keyboard and
scrolling; it does not call the app's tools or MCP server. What helps it helps people too. Existing workflows,
shortcuts and drags stay as they are; this adds to them.

- **Labels and state:** every control reads from a still screenshot: a name (not only an icon) or a clear glyph, and
  visible selected / on / disabled / busy / done states. Which clip, tool, page and field is active is on screen.
- **No essential hover-only controls:** whatever appears only on hover also has an always-visible or right-click,
  menu or keyboard way. Tooltips add detail, never the only name.
- **Keyboard and undo:** the main flows work without a drag: focus order, arrows, Enter / Esc, the palette. Each edit is
  one undo step, and what undo would do is visible.
- **Exact entry:** typed timecode or number for playhead, In / Out, clip start / end / duration / source in, trims,
  fades, transition length, keyframe time and value, zoom. Fields take plain typing, commit on Enter and show the result.
- **Targets:** big enough to hit from a downscaled screenshot; menus and popups stay open and on screen.
- **Test without touching the desktop (decided 2026-12-22):** never move the user's mouse, type into their session or
  ask for Screen Recording / Accessibility. Here: headless egui tests that send real pointer and key events to the real
  panes, `--screenshot` renders, and ffprobe on exported files. The desktop run is Skydive's, with its own controls:
  leave a runnable `dist/Simple Editor.app`, sample media, and step-by-step tests with expected results in
  `plans/mac-port/skydive-tests.md`. Report what still blocks, and what was not exercised on a real desktop.

Follow the UI-label rules in agents.md (names only, no explanations in labels).

Done 2026-12-23: `usability/plan.md` is merged; `scripts/skydive-walk.sh` does the main flows in the real app from inside
(found by the words on screen, `src/mac/walk.rs`) and checks the files; `skydive-tests.md` is the same cases for the desktop.

## Background runs never take focus

`SE_BACKGROUND=1` (every automation run) neither activates the app, takes keys nor covers the user's windows
(`mac::launch`, `mac::window`). Always set it for a test run on somebody's desktop.

## Verification

`cargo test`, `cargo run -- --selftest`, `--screenshot`, and the perf bench, as in agents.md, with the `.sh` twins of the
scripts; `scripts/check-windows.sh` for the Windows side (0 errors, tests included). First run on an M1 Pro, before the native backends: 2747 passed, 31 failed.
After the native areas were merged: 2968 passed, 2 timing tests failed under load (both pass alone), `--selftest` OK. What each
area did, checked and could not check is in `reports/`.
After Stage 3: 3071 passed, 0 failed, `--selftest` OK, `scripts/skydive-walk.sh` 16 of 16 cases.
After the reviews (49 findings: memory and hangs in the decoder, data, security, UI, then 14 in what those fixes and the
unread half held): 3127 passed, 0 failed, twice in a row; `--selftest` OK; Windows type-check 0 errors, tests included; the
walk 16 of 16; `scripts/perf-bench.sh --synthetic` 4501 frames shown, 0 dropped, worst gap 21 ms; idle 0.03 % of one core over
30 s. Traced from the code and Apple's documentation only: displays that
sleep during an export, a microphone unplugged during a take, Restart beside an open player window, and an Intel build of
ffmpeg on Apple silicon.

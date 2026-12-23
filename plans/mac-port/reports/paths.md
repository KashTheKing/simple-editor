
# paths: paths, interchange, Finder, browser features (branch mac/paths, on top of feat/mac-port a651b74a, all committed)

No dependency added, no MAC-TODO in this area left.

## Done
- **src/paths.rs**, one helper for stored paths. On Windows every function is what std does. On a Mac `of / name / stem / parent / join / slashes` split `\` only in a drive or network path, or a relative path that is no file here; a Mac path keeps a `\` in its names. `same / key` compare without case and with accents in either form (NFC / NFD). `beside` finds moved media by its sub-folders, then by name. `folder` gives a dialog only a folder that exists. `per_os!("Windows text", "Mac text")` for texts.
- **Projects between systems:** opening a project from the other system finds media, LUTs, wipe pictures, linked pages, decode overrides and linked bins that moved with it (`paths::adopt_project`, from `relocate_assets`). Mac to Windows as well (only for `/...` paths there; Windows' own paths keep their old rule).
- **Interchange:** `pathurl` reads `file:///`, `file://localhost/`, /Volumes, percent encoding, `C%3A`, and a server share as its mounted volume. XML / EDL / MLT relink by sub-folder, then name. MLT drive paths no longer get the Mac's root in front.
- **Shared templates:** no /Users, /Volumes, /private or `file:` path stays. The home folder inside page source becomes `~`. File names Windows refuses are replaced, so the package unpacks there.
- **Folders:** Movies / Pictures / Music for device screenshots, template sounds and hints. (The recorder's folder is in mac/capture, the keymap folders in mac/input.)
- **Finder:** every explorer / Notepad / Code.exe start in this area has a twin (`recorder_pane.rs` has its twin in mac/capture). HTML opens in VS Code, else TextEdit; `html_editor` takes an app or a program. Texts say Finder, Trash, keychain. The Explorer menu checkbox is hidden (Open With needs none).
- **Finder tags:** Save Tags and Overwrite keep the tags, other extended attributes, access list and creation date (they were lost with the new file).
- **Folder import, linked bins, folder browser, player list:** skip `.DS_Store`, `._*`, hidden files and packages (Photos library, .fcpbundle, .app). Plugin zips made in Finder ignore `__MACOSX`.
- **File replaced while open** (`ui/app/replaced_ctl.rs`, a look every 2 s off the UI thread): decoders, thumbnails, waveforms and proxies are read again, length and size updated, a toast. The app's own Overwrite is not reported.
- **Cache:** eviction, Clear Caches and "delete old folder" leave files a child is writing.
- **Crash record / lock:** a process number now used by another program no longer hides a crash.
- **HTML layers:** drawn by the browser picked in Settings when it is Chromium, else Edge, Chrome, Chromium, Brave or Vivaldi, wherever installed (never Arc or Opera). sRGB forced; the system's Dark Mode, Reduce Motion and contrast don't reach the page. Errors name the browser in use.
- **Keychain:** Settings asks only whether a key exists, so macOS never prompts there. Tests and scratch profiles (APPDATA set) use service names of their own.
- **Scripts:** `package.cpath` removed on a Mac, so the API is the same everywhere.
- `every_edit_op_has_a_tool` was failing on develop for every platform: `transform_clip` now has its reason.

## Verified
- **Whole suite:** 2782 passed, 14 failed. All 14 belong to other areas: deepfilter x2, enhance, two HDR exports (no zscale), sam2, tts_addon x2, webp (addons); glitch shader, library index (bundle); icon fonts x2 (fonts); reverse playback (decode). I left their tests alone.
- **Unit tests:** both separators, NFC / NFD, moved projects, XML / EDL / MLT from Windows, another Mac and a server and back out, templates, packages, Finder tags and dates, busy cache files, keychain (own service, deleted; checked gone), Trash (ignored test, run once, file removed again), renderer choice.
- **Dev build over MCP, scratch profile, looked at PNGs:**
  - a project rewritten to `D:\Trip\...` and moved opened with all its media
  - the HTML card's background was exactly #c83c1e in the rendered frame
  - snapshot of example.com imported, and the live preview played in the Inspector
  - beach.mp4 replaced by ffmpeg: the preview went from orange to blue by itself, and 4 s / 1280 px became 5 s / 640 px
  - XML and EDL written and read back with 0 missing
  - a second copy warned that the project is open elsewhere
- **No orphans:** kill -9 and SIGSEGV of the app each left 0 of its 8 to 11 browser processes (also a test). SIGSEGV during start-up kept the crash record and the next start took it.

## NOT verified
- **The Windows build:** not compiled. I re-read the diff; shared lines now call helpers whose Windows half is std.
- **Open, Reveal and Open With clicks, the code-editor button:** they would bring windows to the front. Only app lookup and error paths are tested.
- **Real files from Premiere, Resolve or Final Cut:** the XML / EDL / MLT were hand-written. The mounted server share branch was not run (no share here).
- **"Sign in to import pages as me"** (opens a visible window) and any keychain question for that profile. Rendering through Brave, Edge or Vivaldi: only the lookup is tested, Chrome drew everything.
- **Fast HTML renderer (se-html):** not installed here, its tests skipped (helper is in mac/bundle).
- **Keychain question after an update:** a new ad-hoc signature may make macOS ask once before a key is read.
- **Media on a case-sensitive or network disk:** names still compare without case, as on Windows.

## For the merge
- Trial merges with feat/mac-port and all eight branches as they are now (mac/devices is still moving): two small conflicts, both "keep both sides".
  - `src/ui/app/mod.rs` against mac/devices: neighbouring macOS-only lines (`replaced_ctl` here).
  - `src/mac/mod.rs` against mac/fonts: this branch does not touch that file; fonts started before `launch` was added.
- `agent.rs`, `files.rs`, `general.rs`, `onboarding.rs` and `html.rs` are also edited elsewhere; they merge as text but were not compiled together.
- Choosing an `.app` in Settings / `settings.set web_browser` needs mac/window: here `settings.set` still wants `.exe`.
- After the merge run `html`, `blitz`, `browsers`, `templates`, `library::`.

## Changelog
- Projects, XML, EDL and Shotcut files move between Windows and macOS and find their media by folder and name.
- A media file replaced on disk is shown at once (macOS).
- HTML layers use Chrome, Edge, Brave, Chromium or Vivaldi on a Mac.
- Save Tags and Overwrite keep Finder's tags and dates. Photos libraries and other packages are not imported as folders.
- API keys are kept in the login keychain.
- README / docs: a Mac needs a Chromium browser (or the fast renderer) for HTML layers.

## Ideas
- Final Cut Pro X XML (.fcpxml) and CapCut projects are not read or written on either system; fcpxml matters more on a Mac.
- The page watcher lists Downloads on the UI thread: macOS's first permission question blocks the window until it is answered.
- The Preview names an HTML layer by its cache file (95398628355f13c0.png), on Windows too.

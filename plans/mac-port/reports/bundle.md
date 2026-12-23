
Area: bundle (app bundle, icons, release scripts, CI, helper programs). Branch mac/bundle. mac/addons is merged into it (its manifest macros were needed), so merge addons first or together.

## Done
- **Bundle**: `scripts/bundle-mac.sh` (`--debug|--release`, `--arch arm64|x64|universal`, `--bin`, `--dmg`, `--hardened`, `--out`; `SIGN_ID`, `NOTARY_PROFILE`, `BUNDLE_ID`). `assets/mac/`: Info.plist template, entitlements (camera, microphone, nothing else), helper entitlements (library validation off, for ONNX Runtime). `.sedit` and `.setemplate` are owned; video, audio and images are Viewer / Alternate; theme, layout and text style types are named only. No speech string: the app uses `say`, not speech recognition.
- **Icon**: the logo (white "e" on #335fff) redrawn as SVG on Apple's grid, a document icon for projects, `scripts/mac-icon.sh`. The .icns files are committed.
- **Script twins**: release, size, perf-bench, launch-bench, docs-shots, library-index. Rows in the shared CSVs start with `macos-`; `size.ps1` got one filter so it skips them. docs-shots reads its shot list out of docs-shots.ps1. `worktree.sh` clones on macOS.
- **Helpers**: se-html, se-matte, se-sam2, demucs build for arm64 and x64 with `scripts/build-helpers-mac.sh`, which also writes the 8 manifests. se-html could not link before (psapi) and drew no emoji. Results are in `dist/helpers-mac` (git-ignored), ad-hoc signed.
- **CI**: `.github/workflows/ci.yml`: check + test on Windows and macOS, disk image on tags or by hand. docs.yml untouched.
- **se-setup**: README says what replaces it on a Mac. No update check added: the Windows app has none either (only `update.exe`).
- **Fixed on the way**: `library/index.json` was stale since ab1af7d edited the sync-to-beat skill; the Glitch transition did not compile on a Mac (`gl_` is a reserved prefix); the saved UI scale now applies at start (macOS only: Windows has the same bug, left alone).

## Verified on this Mac (M1 Pro, 16 GB, macOS 27.3, busy with other builds)
- `scripts/release.sh` end to end, 25 min: universal app, 21.6 MB DMG. Both slices started (x64 through Rosetta), answered MCP and quit on a quit event; front app unchanged. plutil OK, codesign strict OK, **spctl: rejected** (expected, ad hoc). The app from a mounted arm64 DMG verifies. An arm64 release with the hardened runtime starts and quits.
- Finder: with the bundle registered, Launch Services offers it for all 45 extensions; it is the default only for .sedit, .setemplate and .asf (nothing else claims it). Unregistered afterwards.
- perf-bench synthetic: 4502 frames, 0 dropped, gate OK (not logged). launch-bench: median 410 ms to picture (player), 771 ms (editor), 3 and 2 runs of the dev build. docs-shots: 13 of 69 shots taken, 6 looked at. size.sh: arm64 19,952,496 B, x64 22,120,448 B (rows not kept). worktree.sh: clones, dependencies Fresh.
- library-index: the one stale size was the only change in the rewritten file, so the rest is byte-identical to the Windows output.
- Helpers installed through the app's own code from a folder library made of the real manifests (`cargo test mac::helpers_real -- --ignored`), then used by the existing real tests:
  - se-html: all 12 tests, every library template within the limit against Chrome; x64 pixel-identical.
  - se-matte: MODNet 25 ms on CoreML against 150 ms on the CPU, identical matte. BiRefNet found the shape (IoU 1.000) but took 8 to 20 s a frame.
  - se-sam2: click IoU 0.96, worst tracked frame 0.93.
  - demucs: 10 s of audio in 81 s on a loaded machine. Accelerate saves about a fifth of the processor time.
- Whole suite: 2781 passed, 21 failed, all 21 in the baseline list; the Glitch fix has since removed one (rerun alone, passes).

## NOT verified
- Real signing, notarisation, stapling: need the owner's identity. The code path has never run.
- ci.yml has never run on GitHub (YAML parsed only). Tests may fail there for runner reasons (GPU, audio device, Edge), on Windows above all. The macOS test job stays red until the 20 remaining failures are fixed.
- The document icon in Finder: registered, but macOS shows a generic page for an app it does not trust yet.
- Camera, microphone and screen prompts from the bundle. A real Intel Mac, and macOS 13.
- `launch-bench.sh --quicktime`, `library-index.sh --thumbs`, the other 56 shots. `size.ps1`'s new line was not run (no PowerShell here).
- The app launched by a double-click in Finder.

## Decide / know
- **Background removal "Best" is slow on Macs**: BiRefNet only runs on the CPU. On CoreML a frame took 166 s and 17 GB of swap. Fast (MODNet) is quick but made for people: it missed the app's test shape (IoU 0.40). A smaller general model is the real fix.
- **Object masks stay on the CPU below 32 GB of memory**: CoreML used 9 to 11 GB against 3.7 GB, for at best about twice the speed. `SE_SAM2_GPU=1` forces it.
- ONNX Runtime 1.23.2 needs macOS 13.4 (`min_macos` says so).
- `MACOSX_DEPLOYMENT_TARGET` must stay 11.0 in release builds: at 12 or more, stripped macro crates do not load on macOS 27. Info.plist still demands 13.0.
- I added the x86_64 target to the 1.89 toolchain (`rustup target add`).

## For the merge
- `src/mac/mod.rs`: two test modules added; window and fonts conflict there trivially (keep all lines).
- `src/mac/dock_icon.rs` (window) draws a dark tile for unbundled runs; the logo is blue (#4a72ff to #2450f0).
- Do **not** commit the helper manifests before their files are uploaded: until then the app says "not available for macOS yet", after that a missing file is a bare 404. Steps are at the top of build-helpers-mac.sh, `BUNDLED_MAC` rows included.
- Rebuild `dist/Simple Editor.app` after merging: `scripts/bundle-mac.sh`. Mine predates the other areas.
- agents.md "Releasing" needs: `scripts/release.sh` with SIGN_ID and NOTARY_PROFILE, DMG on the same release as simple-editor.exe, helper releases with `--latest=false`. The verification list needs the .sh names. library/README.md needs a line on `-mac-<arch>.json`.
- docs-shots: the `home` crop misses the project tiles; probably stale on Windows too.

## Changelog
- macOS: one app for Apple silicon and Intel in a disk image; projects and templates open from Finder, media from Open With.
- macOS: background removal, object masks, stem separation and the fast HTML renderer (once their files are published).
- The Glitch transition works on Macs. macOS: the UI scale is kept between launches.

## Follow-up
- Apply the saved UI scale at start on Windows. An in-app "new version" notice for both systems. A DMG background picture (needs Finder automation).

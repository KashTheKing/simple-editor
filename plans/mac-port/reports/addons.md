
# addons: downloads, add-ons, external programs (branch mac/addons)

## Done
- **Shared primitives** (`src/mac/addons.rs`): SHA-256 (`/usr/bin/shasum -a 256`, clears `com.apple.quarantine` on the checked file), `unpack` (`/usr/bin/tar`), `ready` (exec bit + quarantine), `"min_macos"` in a manifest refuses before downloading, `mac_manifest!` / `mac_manifest_text!` = `library/bin/<name>-mac-arm64.json` / `-mac-x64.json`.
- **Manifests** (16 files, both kinds of Mac): deepfilter, enhancer, ffmpeg, yt-dlp, vlm (13.3+), kokoro, chatterbox (13.4+), faster-whisper (13.4+). `library::manifest` on a Mac: online, else the copy compiled in (`BUNDLED_MAC`), else "This add-on is not available for macOS yet" (a 404 or a missing file; no network keeps curl's own error).
- **Python add-ons** on python-build-standalone 3.12.16, onnxruntime 1.23.2, `python -I`, stubs in site-packages, no `._pth`.
- **FFmpeg and yt-dlp in one click** (`src/mac/programs.rs`, `src/ui/app/programs_ctl.rs`): rows at the top of Settings > Add-ons (yt-dlp also has Update = `yt-dlp -U`), a "Download FFmpeg?" question wherever `ffmpeg_missing()` refused, Install on the welcome card, "Get FFmpeg" / "Get yt-dlp" beside "not found" in General. Lands in `<data>/bin/ffmpeg` and `/yt-dlp`.
- **ffmpeg search order**: Settings' folder, beside the app, our download, `ffmpeg-full` (Homebrew keg), PATH, the login shell's PATH, Homebrew / MacPorts / `~/.local/bin` and friends. Ours comes before Homebrew's because it is the complete one.
- **Incomplete ffmpeg** (`programs::with("zscale" | "libwebp", ..)`): takes the first ffmpeg on the Mac that has the part, else a sentence naming the program, the missing part and where to get it. HDR *footage* never fails for this: without zscale it is tone-mapped by swscale. The Add-ons row says "yours has no HDR export, WebP".
- **Encoders**: h264 / hevc / prores_videotoolbox probed; `-q:v` when the encoder takes it, else a bitrate fitted to size and frame rate (asked of the ffmpeg in use, so an Intel ffmpeg on Apple silicon is right too); HEVC 10-bit; hvc1; ProRes 422 HQ in MOV / MKV; transparent MOV uses the system's ProRes 4444, plus a new codec "HEVC with alpha"; target size works; any failure finishes in software. Names in the lists: "H.264 (VideoToolbox)" etc., first in the list. HTML renders and proxies use VideoToolbox; proxies decode with `-hwaccel videotoolbox` (Windows has no d3d11va command to mirror).
- **Login-shell PATH** (`src/mac/shellpath.rs`): asked once on a thread at start-up, only when PATH is the bare Finder one. Used by agent CLIs, yt-dlp (deno / node), plugins' `programs.run` (also `.app` through `open -a`), and every `find_exe`.
- **Speech**: `say` was there already; texts say macOS. Captions, dictation, references and "learn a style" use faster-whisper when there is no `whisper-cli`, and offer to install it when there is neither. A `whisper` on PATH (OpenAI's Python program) is no longer taken for whisper.cpp.
- `ffmpeg.exe not found` and friends are reworded for a Mac in one place (`programs::reword`: job errors and toasts).

## Verified on this Mac (M1 Pro)
- Whole suite, profile with our FFmpeg: 2778 passed, 22 failed. All 22 were in the first run's 31; the 9 fixed are this area's. With only Homebrew's ffmpeg: export, media, mac, plugins, agent, WebP groups pass (196), HDR / WebP cases skip.
- Real installs through the app's own code, then used (`cargo test mac::addons_real -- --ignored`, `real_install_ffmpeg_and_ytdlp`): DeepFilterNet (room noise -38.7 to -54.1 dB), Real-ESRGAN (320x180 to 640x360, PSNR 33.7), describer 256M (named the picture right), Kokoro (faster-whisper heard at least 3 of 4 key words back) and Chatterbox (heard back word for word), faster-whisper tiny.en with and without Precise timing (22 of 22 words pinned) and dictation, ffmpeg + ffprobe, yt-dlp (`local_http_download` with Homebrew's hidden).
- Intel files: every x64 download fetched, checksum matched, and started through Rosetta (deep-filter, llama, sherpa, Python importing faster-whisper + onnxruntime, ffprobe). The Intel encoder path ran with the x64 ffmpeg under Rosetta: `-q:v` is refused there, H.264 at a bitrate, HEVC missing, alpha HEVC finished in software.
- HEVC with alpha: colour and alpha read back exactly by ffmpeg and by AVFoundation.
- Finder's environment (`env -i`, bare PATH): the shell answered in 0.15 s; claude, codex, node, git, ffmpeg, yt-dlp found.
- PNGs of the running app: Add-ons rows (installed / Homebrew's / nothing installed), "Download FFmpeg?", the welcome card before, during and after a real install, "Install faster-whisper?" from dictation, the "Get FFmpeg" / "Get yt-dlp" buttons, the encoder list with the three VideoToolbox names first.
- `audio.stems install` against the live library: "This add-on is not available for macOS yet".

## Not verified, and why
- whisper.cpp run: no `whisper-cli` here and I did not install Homebrew packages (`whisper_cpp` test skips itself).
- The 2.2B describer (1.7 GB) and base / small Whisper models: unchanged pinned entries of the Windows manifests, not downloaded.
- A real Intel Mac; macOS 13. The minimums come from the files' own build versions.
- A YouTube download, a microphone take, a Claude / Codex run from a Finder launch: only the lookup and the parts around them.
- Not looked at on screen: the "Download yt-dlp?" question (same dialog code as FFmpeg's) and the transparent MOV codec list on the Export page. The "Update" button for yt-dlp was not clicked; its command (`yt-dlp -U`) was run by hand and answered "up to date".
- The Windows build: cannot be compiled here; the diff was re-read.

## For the merge
- **bundle**: helper assets `<name>-macos-<arm64|x64>`; add `library/bin/{se-html,bgremove,sam2,demucs}-mac-{arm64,x64}.json` and one row each in `BUNDLED_MAC` (library.rs). Test `mac_manifests_are_pinned_and_paired` checks them. ONNX Runtime's versioned dylib is renamed for bgremove by `mac_name`; sam2 uses `take`. Demucs' program file must be `demucs_mt.cpp.main`. Do not set `LSFileQuarantineEnabled`.
- **decode**: the proxy builder and the ffmpeg pipe pick their ffmpeg through `programs::for_tonemap`.
- **paths**: `agent.rs::search_path` is gone (use `mac::shellpath`). Shared lines touched: `main.rs` (one call), `files.rs`, `general.rs`, `onboarding.rs`, `library_pane.rs`.
- `library_index_matches_files` is not a macOS problem as far as I can tell: `library/index.json` has the old size of `skills/sync-to-beat`; run `scripts/library-index.ps1`.
- FFmpeg comes from one person's site (martin-riedl.de), a GPL build; re-host the pinned zips before a release.

## Changelog
- macOS: hardware H.264, HEVC and ProRes export, and HEVC with alpha for transparent MOVs.
- macOS: Settings > Add-ons downloads FFmpeg and yt-dlp; exports ask when FFmpeg is missing.
- macOS: AI enhancer, speech denoise, faster-whisper, Kokoro, Chatterbox and the video describer install and run. Stem separation, object masks, background removal and the fast HTML renderer say they are not available for macOS yet.

## Follow-up ideas
- Chatterbox is slow on the processor: 4.7 s of speech took 104 s while three builds ran (25 to 60 s of it loading the decoder).
- An MCP tool for the FFmpeg / yt-dlp install; HDR ProRes; a Homebrew-free whisper.cpp of our own.

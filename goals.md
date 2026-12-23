# Goals — Simple Editor

Root priorities for the project, a running log of what's already achieved, and UX principles to
design against. Agents append here via `/se-goal` (record only) or `/goal` (record + implement).
Users can also just edit this file or tell an agent to. Read this before proposing anything that
trades size/deps/speed for a feature, or before designing a UI panel.

## Core goals (the non-negotiables)

- **Small binary.** Target ~10 MB release exe. Measured pre-size-diet baseline: **15.23 MB**
  (15,970,816 B, sha `aaa3fdc`, measured fresh on main — supersedes any older, smaller reading from
  before `egui_commonmark` landed). Post-size-diet (issue #18, corrected once the main-crate
  `opt-level="s"` gate was confirmed kept, not reverted): **9.65 MB** (10,121,728 B, sha `bc4c19e`),
  a measured delta of **-5.58 MB**. Wave 1-3 feature work (19 workstreams) then added size back: the
  final measured exe at wave-3-complete is **11.60 MB** (12,167,168 B, sha `86c1793`); the Pro plan and
  Creator Kit (1.2.0) took it to **12.84 MB** (13,458,944 B, see `size_log.csv`'s last row and ARCHITECTURE.md's header). Any change that grows the binary should
  say by how much.
- **Few dependencies.** Every new crate is a liability (compile time, binary size, supply chain,
  MSRV drift). Prefer stdlib, the `windows` crate, or shelling out to `ffmpeg.exe` over a new
  dependency. mlua (Luau scripting) is the one deliberately-approved exception so far.
- **Instant open.** No splash screens, no blocking network calls on startup, no visible white
  flash (already fixed — window created hidden, shown after first frame). Idle CPU should be
  ~0%.
- **Smooth, intuitive UI.** See "UX principles" below — this is a first-class goal, not
  secondary to features.
- **Deep user customizability.** Themes, icon overrides, layout presets, keybindings, Luau
  scripting hooks — customization should be a first-class extension point, not bolted on.

## Achieved (don't re-litigate these)

Pulled forward from CHANGELOG.md — mark new completions here as they land.

- [x] MF hardware/software decode with ffmpeg.exe fallback for playback/export/images
- [x] Deep read-ahead + buffering state (clock/audio pause together, spinner, no desync)
- [x] Background proxy media (all-intra 720p) so scrub/reverse playback is cheap
- [x] Selective cache invalidation (edits only evict the frame ranges they can change)
- [x] Edge transitions, transition position selector, video opacity fades
- [x] Live keyframe links (After Effects–style, Luau-expression driven)
- [x] One-click aspect ratio/format presets, project templates, social-guide overlay
- [x] Subtitle lane on timeline (trim/split/resize like a clip), cue regen without re-transcribe
- [x] Cozy/Sharp theme toggle, 25 built-in themes, exportable `.sedit-theme`, per-clip-kind colors
- [x] No white flash on startup
- [x] Live co-editing MCP server (Streamable HTTP, toggled in Settings)
- [x] RAM-scaled playback cache (`cache_mb`, auto = ¼ RAM) + read-ahead costed from real entry sizes
- [x] Proxy swaps evict only their source's spans (decoders + frames); decoded-source-frame cache
- [x] Per-asset proxy status (queued / building N% / ready) in library, inspector and preview badge
- [x] Luau scripting embedded (the `tool()` global bridges into the MCP tool catalogue)
- [x] **God-file split + registry protocol** (issues #16, #17): `app.rs`/`model.rs`/`timeline.rs`
  split into `src/ui/app/*.rs` (58 files) / `src/model/*.rs` + `src/model/ops/*.rs` / `src/ui/timeline/*.rs`
  (9 files), zero behaviour change; five dispatch registries (`TOOL_TABLES`/`ACT_HANDLERS`/
  `FRAME_HOOKS`/`WINDOW_DRAWERS`/`PANE_DRAWERS`) + marker-section protocol let 23 workstreams add
  files without ever sharing a merge hunk. See ARCHITECTURE.md's "Registries" section.
- [x] **Binary size diet** (issue #18, size-diet): release exe cut from 15.23 MB to 9.65 MB
  (-5.58 MB measured) — an in-house Markdown renderer (`src/ui/markdown.rs`) replacing
  `egui_commonmark`, main-crate `opt-level="s"` kept and validated against
  `bench_4k_preview`/`headless_1000_clips_stays_fast`. See "Core goals" above and `size_log.csv`.
- [x] **Command palette & scripting** (issue #20, command-palette): `Ctrl+K` palette over every
  Action/Pane/arg-free ToolDef/script/workspace, `F1` cheat sheet, Avid/Premiere/Resolve keymap
  presets, Luau `-- @on <event>` script-hook headers.
- [x] **Forgiveness** (issue #21, forgiveness): non-blocking toasts with Undo actions replace every
  blocking Yes/No dialog, debounced off-thread autosave + crash recovery offer, cache-clear/size in
  Settings, History panel restore.
- [x] **Trim & gesture primitives** (issues #22, #23, #30, snap-engine/trim-model/timeline-trim-gestures):
  tiered `snap_target` with a pre-release guide line; ripple/roll/slip/slide/segment/multi-roller
  trim primitives and per-track locked/ripple/magnetic flags; the frozen `arm()` modifier table
  wired live for Edge and Drop gestures. See ARCHITECTURE.md's "Gesture model" section.
- [x] **Color engine** (issue #24, color-engine): `Lut`/`Primaries`/`Qualifier`/`FrameBlend` effect
  kinds, a stdlib `.cube` parser, builtin Looks, master/source-clip effect chains via `Asset.effects`.
- [x] **Player rate/loop** (issue #25, player-rate-loop): `Clock.rate`/`loop_range` parameterise the
  playback clock — JKL shuttle, Loop In→Out, Play In→Out, ±10-frame trims.
- [x] **Audio analysis & DSP** (issues #19, #26, audio-analysis/audio-dsp-automation): beat/onset/BPM
  detection, peak/RMS/LUFS analysis, cross-correlation sync offset, AutoDuck/Normalize/one-click
  repair chains, `AudioRole` tagging, DeHum/Limiter/DeEsser filters, K-weighted LUFS metering,
  per-bus volume automation.
- [x] **Canvas handles & alt-render monitor** (issue #27, canvas-handles-monitor): on-canvas
  transform/crop/rotate handles, canvas snap guides, the shared async `AltRenderState`/`AltRequest`
  alt-render channel every hover-preview/trim-view/Scopes/multicam consumer now uses.
- [x] **Export & delivery** (issue #28, export-deliver): platform export-preset tiles, a render
  queue with ETA, Export In/Out range + letterbox, loudness normalisation, a render-in-place bake
  pipeline (stabilize/denoise/slow-mo), markers CSV/YouTube-chapters export+import.
- [x] **Layout modes & onboarding** (issue #31, layout-modes-onboarding): `Settings.layout_mode`
  (Dynamic contextual vs. Granular explicit), named workspaces (Alt+1..6), per-panel pin/lock, a
  first-run welcome wizard/home screen, an adaptive tool strip.
- [x] **Source monitor** (issue #32, source-monitor): `Pane::Source` is real — a dockable two-up
  monitor with its own Player, in/out marks, three-point/smart-edit editing, Subclip-from-marks,
  Source Tape.
- [x] **Inspector & Gallery** (issue #33, inspector-gallery): collapsible, primary-first inspector
  sections with fold state in `Settings.inspector_folds`; a Color section; the re-purposed
  `Pane::Presets` now draws a tabbed Gallery (effects/node-graphs/LUTs/Looks/Titles/Captions).
- [x] **Media library** (issue #34, media-library): offline detection/badge, Relink/Consolidate,
  subclips + Smart Bins, sortable list columns, thumbnail-viewport culling, image-sequence import.
- [x] **Transcript & captions** (issue #29, transcript-captions): a persisted per-clip transcript
  survives save/reopen, click-to-seek/drag-select-and-cut, filler-word removal, karaoke-style caption
  animation, Windows-voices text-to-speech.
- [x] **Pro monitor, pro timeline & titles** (issues #35, #36, #37, pro-monitor/pro-timeline/text-titles):
  trim view + dynamic trim, Scopes, wipe compare, stills, multicam angle grid; asymmetric
  multi-roller trims, track header rename/colour/reorder, view presets, an overview strip, a Find
  window; Gallery ▸ Titles templates with keyframeable reveal/wave text animation.
- [x] **MCP tool catalogue growth**: 236 tools at wave-3-complete (up from ~50 pre-overhaul), every
  one traceable to a `ToolDef` row via `every_edit_op_has_a_tool`; see `docs/customizing.md`.

## In progress / open

- [ ] **macOS port, and a UI that reads and types well from a screenshot** (asked 2026-12-22, on `feat/mac-port`, not
  released): one source tree, the Windows build unchanged, every Windows feature on a Mac
  ([plans/mac-port/README.md](plans/mac-port/README.md); what each area did, checked and could not check is in its
  `reports/`). The second half serves "Skydive", an agent with only screenshots, mouse and keyboard, and with it
  anybody who prefers typing a value to dragging.
  - Done: the native backends, the bundle, the scripts' `.sh` twins, CI for both systems (written, never run on GitHub);
    `cargo test` 3167 passed on an M1 Pro, `--selftest` OK, `scripts/skydive-walk.sh` 16 of 16 cases.
  - Open: Skydive's own run on a real desktop (`plans/mac-port/skydive-tests.md`); a run of the Windows build, which is only
    type-checked here (`scripts/check-windows.sh`); signing and notarising with the owner's identity; publishing the Mac
    files of se-html, se-matte, se-sam2 and demucs and committing their manifests; re-hosting the pinned FFmpeg
    (one person's site); an Intel Mac and macOS 13 to 26.
  - Open, quality: background removal "Best" is unusably slow on a Mac (BiRefNet runs on the CPU, 8 to 20 s a frame;
    a smaller general model is the fix); the frame cache on 8 GB Macs; `.fcpxml`; an "a new version is out" notice.
  - **Size (arm64 / x64, before the last merges): 19,952,496 / 22,120,448 B; arm64 with #178 (the Aero look): 22,234,304 B.** Mac rows in `size_log.csv` start with
    `macos-` and are only compared with each other. No new third-party library in the Windows exe.

- [ ] **Creator Kit** (shipped in 1.2.0, 2026-11-12; the web-snapshot / fake-mouse follow-up too) - HTML + CSS layers, assistant skills, shader effects / transitions from files, the
  online library with its first content set; planned and built 2026-11-11 on `feat/pro`
  ([plans/creator-kit/README.md](plans/creator-kit/README.md), formats in `library/README.md`). Built,
  tested and live-checked (notes.md, "creator-kit build"). Open: `.mogrt` limited import (needs sample
  files), `library/` reaching `main` (the catalogue URL points there), per-item looks review from the
  contact sheet. **Size: the kit added 740,864 B (0.71 MB) of release exe (12,326,400 -> 13,067,264 B, `size_log.csv`),
  above the plan's 0.2-0.4 MB estimate and over the +300 KB gate: a size decision for the maintainer,
  recorded here, not yet offset.**

- [ ] **Pro plan** (shipped in 1.2.0, 2026-11-12) — fast playback, fast export, separate audio tracks, live co-editing; planned
  2026-11-10 in [plans/pro/README.md](plans/pro/README.md) (issues #140-#153, one issue-ready file
  per workstream under `plans/pro/issues/`). Size budget, decided once for the whole plan:
  **pro plan: up to +0.5 MB over the pre-plan exe, each PR still held to the size gate.**
  Performance budgets: see "Performance budgets" at the end of this section.
  **First coding pass (2026-11-10) on `feat/pro`: coded, not compiled, run or measured** - nothing here
  moves to "Achieved" until `cargo test`, `--selftest`, a viewed screenshot, the benches and
  `scripts/size.ps1` have run (order in notes.md).
  - Coded: perf HUD + `playback.hud` + bench tests (perf-baseline); shared/BGRX frames and parallel
    layer decode (play-decode-path steps 1-2, 4); render-thread work in `playback.rs`
    (play-render-thread, partial); Source monitor on the GPU path; export request window, PBO readback,
    NV12 readback, writer thread, audio over loopback sockets (export-pipeline); hardware-encoder probe,
    Speed/Balanced/Smallest, `smart_spans` planning + an off-by-default checkbox (export-encoders);
    Mix / separate tracks / WAV stems by track, bus or role (export-audio-tracks); XML additions, EDL
    export/import, Avid marker file (interchange); `editor.context`, undo groups, image results,
    `assistant.wait`, comments (mcp-context); speech islands + async transcription
    (transcribe-islands); Assistant pane, backends, guard, Settings ▸ Assistant (assistant-pane);
    dictation + Push to Talk (voice-input); docs (docs-release, this entry).
  - Left out on purpose: NV12 **decode** (play-decode-path step 3) and the `se-engine` crate at
    `opt-level=3` (step 5) - both gated on measurements not taken yet; the smart-render **runner**
    (only the planning function exists, nothing calls it); in play-render-thread, the nested-sequence
    clone and the `set_project` shortcut.
  - Still to do after it builds: regenerate the docs screenshots (`scripts/docs-shots.ps1`) and the
    generated shortcuts page (`--dump-hotkeys`); a checkbox for `voice_autosend`.
- [x] wave-0c size-diet (issue #18) landed: release exe 15.23 MB -> 9.65 MB (-5.58 MB measured,
  correcting an earlier PR-body report that mistakenly said the main-crate `opt-level="s"` gate was
  skipped — `size_log.csv`'s `bc4c19e` row confirms it was kept, validated against
  `bench_4k_preview`/`headless_1000_clips_stays_fast`). Wave 1-3 feature work added back 2,045,440 B
  (+1.95 MB) across 19 workstreams, landing at 11.60 MB — still over the ~10 MB target. No
  `chore/se-engine-split` follow-up was needed since the opt-level gate held; getting back under
  ~10 MB stays an open goal, to be traded off against future feature work, not addressed by
  docs-refresh (docs-only, Δ exe ≈ 0 KB).
- [x] **UI/UX overhaul** — 23 workstreams in 5 waves, planned 2026-09-04 in
  [plans/ui-overhaul/README.md](plans/ui-overhaul/README.md) (one issue-ready file per workstream
  under `plans/ui-overhaul/issues/`; GitHub issues #16–#38, labels `ui-overhaul` + `wave-N`). Waves
  0-3 (all 22 non-docs workstreams) are merged into main; wave 4 (docs-refresh, #38, this PR) is the
  serial closer documenting what actually shipped. All six originally-planned Luau `-- @on` hook
  events (`selection_changed`, `import`, `export_done`, `project_open`, `project_save`,
  `marker_added`) landed real `fire_hook` call sites — verified by grep against the merged tree, not
  assumed from the plan; see ARCHITECTURE.md's "Registries" section and `docs/customizing.md` for
  the owning file:line of each.
- [x] **UI simplification + docs site** — planned 2026-09-27 in
  [plans/simplify/README.md](plans/simplify/README.md): Resolve-style pages (Media/Cut/Edit/Color/Audio/Export),
  one visible home per function with right-click menus everywhere, native Windows icon font, niche
  panels hidden (not deleted), reported bugs fixed first, then a Docusaurus tutorial site on GitHub Pages.
  Wave 0: bugfixes (0a), ui-kit (0b) and pages (0c, issue #78: the pages, the `+` pane chrome, sequence
  tabs in the Timeline's tab, the Scopes / Export panes, the rebuilt menu bar; #98 added Media and Cut,
  the Inspector top right on every page, and unlocked, saveable panels). Wave 1: timeline, viewer, library, keys-actions, inspector and side-panel surfaces. Wave 2: the docs
  site (issue #85): `website/`, published to https://kashtheking.com/simple-editor/guide/ by
  `.github/workflows/docs.yml` once Pages is switched on (Settings ▸ Pages ▸ Source: GitHub Actions), with
  every screenshot generated by `scripts/docs-shots.ps1` and the shortcuts page by `--dump-hotkeys`.
  Keep it true: re-run both after any UI or keymap change.
- [ ] **Visual HTML builder** (asked 2026-11-12, not started): a Figma-like canvas inside the HTML editor -
  draw buttons and containers with the mouse, a text tool, a shape tool, drag / resize / align, with the
  code view as the same document (draw and the HTML + CSS changes; type and the shapes move). It would
  produce ordinary HTML layers, so everything built on them (fields, the library, the assistant) keeps
  working. The pieces it can stand on already exist: the renderer, `html_code` (a tokenizer that knows
  every tag, rule and field), and the file link. Needs a design pass first (a small element tree
  round-tripped through the source, snapping, selection, undo).
- [ ] **Browser layer + fake mouse** (asked and built 2026-11-13 on `feat/browser-layer`, not merged): a drawn
  browser window over the tracks below it (Light / Dark / Minimal / Mobile, tabs, address typing, load bar,
  scroll, zoom), a fake mouse (Record mouse, waypoints, keyframes; clicks, drags, wheel, keystroke overlay),
  page changes and button presses as one-undo helpers, `browser.*` / `cursor.*` tools. Guide page
  `website/docs/browser-layer.mdx`. Phase 2 the same day: Import Web Page (address / .mhtml / .html, element map,
  optional sign-in profile), zoom on the pages themselves + Sharpen zooms, cursor.move_to by element text, Click
  and go to page. Phase 3: imported pages are HTML layer clips (Make editable, automatic
  zoom details), Display: Browser window / Page only. Phase 4: Window zoom (the whole browser and the mouse), zoom levels so no frame of
  a zoom is enlarged. **Size: +446,464 B (+436 KB) of release exe after phase 5 (21 tools folded into 7, table-driven JSON and
  Inspector; was +506 KB): over the +300 KB gate, the -200 KB trimming target NOT met - a size decision for the maintainer
  (notes.md has the breakdown and what each piece costs).** Open: try Record mouse by hand; a real page behind it still comes from
  screenshots / HTML layers / web snapshots (the item below is the live-page version).
- [ ] **Record mode: a fake browser for pure animation** (asked 2026-11-12, not started; builds on the
  fake mouse and web-page snapshots that land first). Press Record on a snapshot clip and use the page
  in a live view inside the editor: your real mouse drives a fake cursor, `:hover` / `:active` / CSS
  transitions run as in a browser, clicks are recorded. On stop the path is reduced to a handful of
  keyframes (a few smooth segments, not one key per frame - Ramer-Douglas-Peucker over x, y, time) plus
  press / release keys. Clicking a link or a marked element can send the viewer to the next snapshot:
  the recording cuts to that page's clip with a chosen transition and the cursor carries on, so a whole
  click-through is built as ordinary clips, keys and transitions the user can still edit. How: a live
  Edge session whose frames stream into a texture (about 15 fps) and whose input is forwarded with
  `Input.dispatchMouseEvent`; the deterministic renderer (already built) replays the recorded tracks
  for the final picture. Open design points: pages to jump to (a list in the Record window, or the
  link's own address matched to snapshots), whether a click scrolls the viewport, keyboard typing into
  fields (a text-typing track).
- [ ] **AI upscale in place** (asked 2026-11-15, not started): right-click a clip on the timeline ▸ "AI upscale"
  runs Real-ESRGAN (`realesrgan-ncnn-vulkan`, on the GPU; ×2 / ×4; `realesr-animevideov3` for game and
  animation footage, `realesrgan-x4plus` for real-world video) on just the clip's used source range plus small
  handles (enough for its transitions), then swaps the clip's media in place keeping its effects, transform,
  keyframes, transitions and timing, and adds the upscaled file to the media library (an "AI enhanced" bin)
  next to the original, which stays untouched on disk. Runs as a background job with progress and cancel.
  Ships as an **optional add-on**, not in the base binary: the upscaler and its models are a separate download
  (like the whisper models), so the exe size gate is unaffected. Learned doing it by hand on the GTA 6 game-swap
  video: ~1.3 frames/s at ×2 from 1080p on an RTX 2060 Super, so upscale only what is on screen, never the
  whole source; the swap must keep the clip's source times (write the upscaled range at its original
  timestamps, or offset `src_in`), because today `timeline.replace` / `container.replace` with a
  different-length asset drop the clip and place the whole new file on a new track; and a clip whose kind is
  `Image` while its asset is a video has to swap as a video. Worth offering automatically on clips that are
  scaled past ~1.2× (the zoom is where the upscale shows).
- [ ] (add more as they're identified — via `/se-goal` or `/goal`)

### Performance budgets

To be confirmed against the first measured baseline (perf-baseline, #141; how to take it is in
[notes.md](notes.md)):

- A 1080p60 single clip plays with **0 dropped frames** in both the Program and the Source monitor.
- UI frame **p95 under 8 ms** while playing (Playback ▸ Performance HUD).
- Export at least **3x the baseline fps** on this machine (`bench_export`).

## UX principles

Source: user-collected design research on video-editor UX, condensed here (full transcript in
`%USERPROFILE%\Downloads\simple-editor-plans\UX Design Tips for Video Editors.md`). The
one-line takeaway: **Progressive Fluidity** — a clean, automated surface for a beginner, with
professional depth exactly one gesture or keystroke away. Never force a choice between "simple"
and "powerful."

**General intuitiveness**
- Use existing mental models (standard icons, Space to play/pause, Ctrl+Z). Don't reinvent
  conventions users already have.
- Progressive disclosure: show only what's needed for the immediate task; advanced controls are
  one click deeper, not gone.
- High forgiveness: non-destructive editing, cheap undo/redo, autosave, warn-before-destroy
  instead of block-before-destroy.
- Every interaction gets immediate feedback (cursor state, hover state, progress with an ETA).
- Strict visual hierarchy so the eye lands on the primary action first.

**Timeline specifically**
- Hierarchical, predictable snapping: playhead > cursor > selected clip edges > adjacent clips >
  markers — with a visible snap-guide line *before* release, not a surprise after. This is the
  #1 complaint about DaVinci Resolve; don't reproduce it.
- Snap magnetism should weaken as you zoom in, so single-frame precision doesn't fight the magnet.
- Primary track can be magnetic/ripple-friendly; secondary tracks (B-roll, music, SFX) default
  to position-locked so a main-track edit never silently desyncs downstream audio (CapCut's
  biggest complaint).
- Fast waveform/thumbnail generation — cut decisions should be visual, not scrub-to-guess.
- Avoid Avid-style manual track patching; infer target track from what's under the cursor.

**Contextual UI / inspector**
- One contextual inspector that shows controls relevant to the current selection (select audio →
  gain/EQ/pan; select text → typography) instead of a wall of always-visible panels.
- Let panels that are docked-but-hidden auto-surface their tab on selection instead of jumping
  panels around the screen (avoids disorienting power users' muscle memory).
- Every panel gets a pin/lock so a user who wants a static layout can opt out of auto-switching
  per-panel, not just globally (right-click a tab ▸ "Stay on this tab").
- ~~Offer both a "Dynamic Contextual" layout mode and a "Granular Explicit" (classic multi-panel)
  mode, chosen at first run and toggleable later.~~ **Superseded 2026-09-28 (simplify 0c, pages):**
  Resolve-style pages (Media / Cut / Edit / Color / Audio / Export since 2026-09-29) replace the
  first-run mode choice - each page is its own task-shaped layout the user can still rearrange, add
  panels to (a tab bar's `+`), undock and reset, and each remembers its own arrangement (and can save
  it as that page's default; undocked windows reopen where they were). **The Inspector is the
  top-right tile on every page's default.** Panels are unlocked by default (drag a tab to re-dock;
  Window ▸ Layout ▸ Lock panels makes tabs click-only; dividers resize either way). Auto-switching tabs to
  the selection is a plain setting (Settings ▸ General ▸ "Switch panel tabs to follow the
  selection", on by default), no longer a named mode in the UI. Don't regress toward one fixed
  layout.

**Lists and forms**
- UI labels are just the name: a label, header, menu row or section title never carries an explanation after it ("Transitions", not "Transitions - how it arrives or leaves"). No dash or colon tails, no asides. If something needs explaining, that goes in the tooltip.
- Anything in the UI that points at something else is a button that takes you there: text never just names another tab, pane, tool or setting ("pick one in the Gallery's Effects tab"). Put a button beside it that opens that place and brings it to the front.
- Labels avoid absolutes and lead with what the thing is, then the item: "Properties - Ellipse", not "Ellipse - every key". No "every", "all", "whole", "always" in a title or header to describe scope (standard command names like Select All are fine).
- UI list/row layout: any vertical list of rows is laid out as a table with fixed, aligned columns [drag handle][arrow][label, fills and truncates][fixed value columns][fixed right-aligned controls]; controls never float after variable-length text; form fields use two aligned columns (labels at one x, inputs at one x); reorder = drag handle + up/down + Alt+Up/Down, one undo step; use the shared helper (`ui::list_rows`).

**Direct manipulation**
- Prefer dragging on the preview canvas (move/scale/crop/rotate with visible bounding boxes)
  over numeric X/Y/scale fields in a side panel. Numeric fields can still exist for precision,
  but dragging should always work first.
- Contextual cursor zones on a clip (top = move, bottom = split, edges = trim, corners = fade)
  reduce tool-swapping fatigue (Select/Razor/Slip hotkey juggling).
- Hover previews on transitions/LUTs/presets before committing.

**Keyboard-first, mouse-friendly**
- J-K-L shuttle should work (standard industry muscle memory).
- A command palette (Ctrl+K) that can execute any action by name — don't make features
  discoverable only through menu-hunting.
- Keybindings must be remappable and have a visual reference (this project already has a
  keybindings/hotkeys system — keep it discoverable, not buried).

**AI/automation as co-pilot, not black box**
- Automate tedious work (captioning, silence removal, color match, proxy generation) but always
  expose the result as editable keyframes/nodes/text — never an opaque one-shot result the user
  can't adjust.

## Things to avoid at all costs

- Erratic/unpredictable snapping with no visual cue (top DaVinci Resolve complaint).
- A main-track edit silently breaking downstream audio/B-roll sync (top CapCut complaint).
- Timeline/scrub lag from missing waveform caching or no proxy pipeline (top Premiere complaint).
- Forcing modal tool-switching for routine trim/cut/select operations (top Avid complaint).
- Panels that jump around the screen based on selection (disorients power users).
- Adding a dependency, or bumping egui, to solve a problem stdlib/existing deps already cover.

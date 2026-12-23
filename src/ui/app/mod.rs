//! The application: owns the project, undo stack, settings, player, dockable layout and wires the panels
//! together. Non-blocking windows (Settings, Retime, Export, Save Template, Save Profile, export/convert
//! progress) are plain `egui::Window`s - the editor stays usable while they are open. Also executes MCP
//! tool calls against the live project (one undo step per mutating call).

use crate::engine::export::{self, ExportOptions, Progress};
use crate::engine::gpu::GpuRenderer;
use crate::engine::mixer_fx::BusGraph;
use crate::engine::prerender::PreRender;
use crate::engine::text::TextRasterizer;
use crate::hotkeys::{Action, Hotkeys};
use crate::mcp;
use crate::media::thumbs::ThumbCache;
use crate::media::waveform::WaveformCache;
use crate::media::{self, Backend, Frame};
use crate::model::{
    BlendMode, Clip, ClipKind, Effect, EffectKind, FilterKind, Id, Mask, MaskShape, NodeKind, Project, Scaler,
    ShapeKind, TrackKind, TransitionKind, MIN_CLIP,
};
use crate::playback::Player;
use crate::scripting;
use crate::settings::Settings;
use crate::theme::{self, Palette};
use crate::ui::layout::{self, Layout, Pane};
use crate::ui::tools::Tool;
use crate::ui::{
    autocut_ui, capture_ui, confirm, curves, effects_ui, export_ui, frame_ui, history_ui, import_ui, inspector,
    library, markers_ui, mixer_ui, moodboard_ui, nodes, palette, paste_ui, planner, preview, retime, settings_ui,
    shader_ui, subtitles_ui, timeline, tools, tracking_ui, transitions_ui, DragPayload,
};
use eframe::egui;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// OLE drops deliver no pointer events (winit ignores the drop point), so handle_drops asks the OS for the cursor.
#[cfg(windows)]
windows::core::link!("user32.dll" "system" fn GetCursorPos(p: *mut windows::Win32::Foundation::POINT) -> windows::core::BOOL);

const PROJECT_EXT: &str = "sedit";
const MEDIA_EXTS: &[&str] = crate::engine::folder_import::MEDIA_EXTS;

mod actions;
// ---- ws:pro-schema ----
mod assistant_ctl;
mod audio_actions;
// ---- ws:forgiveness ----
mod autosave;
mod boot;
mod caches;
mod close_ctl;
mod color_page;
mod drops;
mod edit_ops;
mod feedback;
mod files;
mod folder_import;
// ---- ws:layout-modes-onboarding ----
mod frame;
// ---- ws:inspector-gallery ----
mod gallery_ctl;
mod gallery_audition; // ws:gallery-audio
pub(crate) mod template_thumbs; // ws:gallery-audio
mod gallery_drop_ctl;
pub(crate) mod gallery_mine;
mod gpu;
mod jobs;
// ---- ws:jobs-panel ----
mod jobs_pane;
mod tools_jobs;
// ---- ws:layout-modes-onboarding ----
mod layout_ctl;
// ---- ws:source-monitor ----
// `lib_preview` is removed here - its one caller (the Library pane's small in-panel preview) was
// replaced by the real Source monitor pane; see `source_pane.rs`.
mod library_pane;
mod mcp_exec;
mod media_sync;
mod menus;
// ---- ws:canvas-handles-monitor ----
mod monitor;
// ---- ws:command-palette ----
mod palette_ctl;
mod panes;
mod playback_ctl;
mod playgate;
mod preview_pane;
// ---- ws:forgiveness ----
// pub(crate): main.rs calls recovery::install_panic_hook() before eframe::run_native.
pub(crate) mod recovery;
// ---- ws:source-monitor ----
mod source_ctl;
mod source_pane;
// every placement call site (drops, library add, recording import, panes) names a DropMode
pub(crate) use edit_ops::DropMode;
use panes::wake_ui; // ws:page-switch-freeze
use panes::warm_probes;
// ---- ws:inspector-gallery ----: `pub(crate)`, not private, so `ui::gallery` (a sibling of `ui::app`,
// not a descendant) can name `thumbs::ThumbSource` - gallery.rs owns the actual thumbnail cache
// (thread-local, mirroring effects_ui.rs's own `THUMBS`), this module only builds the textures.
pub(crate) mod thumbs;
mod timeline_pane;
mod tools_args;
mod tools_audio;
mod tools_clip;
mod tools_color;
// ---- ws:command-palette ----
mod tools_commands;
// ---- ws:mcp-context ----
mod tools_context;
// ---- ws:export-deliver ----
mod tools_export;
// ---- ws:inspector-gallery ----
mod tools_gallery;
mod tools_helpers;
// ---- ws:interchange ----
mod tools_interchange;
mod tools_keyblocks;
// ---- ws:layout-modes-onboarding ----
mod tools_layout;
mod tools_media;
mod tools_mixer;
// ---- ws:pro-monitor ----
mod tools_monitor;
mod tools_playback;
// ---- ws:canvas-handles-monitor ----
mod tools_preview;
// ---- ws:forgiveness ----
mod tools_project;
#[cfg(test)]
mod tools_registry_tests;
// ---- ws:source-monitor ----
mod tools_source;
mod tools_subtitles;
mod tools_timeline;
// ---- ws:pro-timeline ----
mod tools_timeline_pro;
// ---- ws:text-titles ----
mod tools_titles;
mod tools_timeremap; // ws:time-remap
// ---- ws:transcript-captions ----
mod tools_transcript;
mod tools_trim;
mod tools_ui;
// ---- ws:ui-kit ----
mod tools_uikit;
// ---- ws:transcript-captions ----
mod transcript_ctl;
mod trim_actions;
// ---- ws:voice-input ----
mod voice_ctl;
// ---- ws:browser-layer ----
mod browser_ctl;
// ---- ws:html-layer ----
mod html_ctl;
mod tools_html;
// ---- ws:thread-viewers ----
mod tools_thread;
// ---- ws:shader-library ----
mod tools_shader;
// ---- ws:skills ----
mod tools_skills;
// ---- ws:online-library ----
mod library_ctl;
mod tools_library;
// ---- ws:social-guides ----
mod tools_social;
// ---- ws:ai-enhancer ----
mod enhance_ctl;
mod denoise_ctl; // ws:addon-deepfilternet
mod stems_ctl; // ws:addon-demucs
mod vizhelp_ctl; // ws:visualizer-helper
mod object_mask_ctl; // ws:addon-sam2: Object Mask (the SAM 2 add-on)
pub(crate) use object_mask_ctl::active_clip as object_mask_clip; // ws:addon-sam2: the Inspector lights its button
pub(crate) mod bgremove_ctl; // ws:addon-bg-removal
mod speech_ctl; // ws:addon-voice
mod whatsnew;
#[cfg(target_os = "macos")]
pub(crate) mod mac_ctl; // documents from Finder, quit, ⌘W, the native menu
mod batch_export; // ws:parity-editing: Library ▸ Export Each As
mod perf_ctl; // ws:perf-window
#[cfg(target_os = "macos")]
mod replaced_ctl; // a media file replaced while the project shows it
#[cfg(target_os = "macos")]
mod awake_ctl; // App Nap, sleep, memory pressure
mod quick_export; // ws:quick-export
mod animator_ctl; // ws:animator
mod tools_animate_bulk; // ws:animator: animate.audit, keyblocks.convert_all, animate.spans_from_transitions
mod tools_findability; // ws:forum-ui: track.duplicate, clip.layout, clip.censor
// ---- ws:panels-multiscreen ----
mod render_pane;
mod screens_ctl;
mod transcript_pane;
mod voiceover_pane;
mod recorder_pane; // fix/screen-record: the Screen Recording pane
#[cfg(target_os = "macos")]
mod capture_access_ctl; // the recorder and macOS's permissions
mod template_ctl; // ws:animator-templates
mod retro_ctl; // feat-retro-2000s-pack: slideshow.make, the Make Slideshow card
mod beats_ctl; // ws:beat-aligner
mod music_ctl; // ws:music-burn
mod emulator_ctl; // ws:device-emulator
mod styles_ctl; // feat/styles-context: Project Notes pane, Editing Styles, /style, Learn a style
mod audio_only; // ws:preview-audio-only
mod media_api; // ws:assistant-luau
mod script_ctl; // ws:assistant-luau
mod tools_zones; // ws:zones-markers
mod stock_ctl; // ws:gallery-stock
#[path = "windows.rs"]
mod windows_dlg;
mod project_match; // ws:project-color-fps
mod footage_ctl; // ws:mixed-footage
mod timeline_tabs; // ws:timeline-tabs
mod addons_ctl;
#[cfg(target_os = "macos")]
pub(crate) mod programs_ctl; // FFmpeg and yt-dlp: the download question, their Settings rows
mod home_ctl; // ws:home-page
mod group_sync; // ws:gap-group-sync
mod plugins_ctl; // feat/plugins: the Plugins pane, plugin panels, Install from URL
mod io_ctl; // ws:parity-io
mod os_paste; // Ctrl+V of a screenshot / copied files
mod export_fix; // ws:forum-export
mod health_ctl; // ws:forum-preview
mod reference_ctl; // feat/reference-clips: Find a Reference
mod scripts_ctl; // feat/scripts-editor: the Scripts menu, the Script Editor pane, scripts.create/rename/delete/open
mod tools_audio_parity; // ws:parity-audio
mod formats_ctl; // ws:parity-formats
mod vr360_ctl; // ws:parity-360

#[derive(Clone)]
enum ExportKind {
    File { path: PathBuf },
    Overwrite { original: PathBuf, temp: PathBuf },
}

/// A blocking MCP tool job (export.video / media.convert): the reply is sent when the job finishes.
struct McpJob {
    prog: Arc<Progress>,
    reply: Sender<Result<mcp::ToolReply, String>>, // ws:mcp-context: was Result<Value, String>
    out: PathBuf,
}

pub struct App {
    project: Project,
    project_path: Option<PathBuf>,
    dirty: bool,
    /// The project as it was opened or last saved (`Project::to_json`); None when that state itself still
    /// needs saving (a repaired or recovered project, a chat change). `still_clean` compares against it so
    /// an edit that changed nothing (or was undone) never asks to save.
    saved: Option<String>,
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    settings: Settings,
    hotkeys: Hotkeys,
    text: Arc<Mutex<TextRasterizer>>,
    fonts: Vec<String>,
    player: Player,
    waveforms: WaveformCache,
    thumbs: ThumbCache,
    layout: Layout,
    /// Last layout JSON written to settings (persist only on change, debounced to gesture end).
    layout_json: String,
    layout_dirty: bool,
    /// Panes asked to surface while `layout::show` had the real layout swapped out (a pane's draw -
    /// e.g. a Library click opening the Source); applied right after it is put back.
    deferred_surface: Vec<Pane>,
    timeline: timeline::TimelineState,
    preview: preview::PreviewState,
    library: library::LibraryState,
    /// The Media Browser pane's own state (search, selection, expanded folders): the same list code in
    /// its disk view (`tab` 1).
    media_browser: library::LibraryState,
    settings_ui: settings_ui::SettingsUi,
    transitions_ui: transitions_ui::TransitionsState,
    curves: curves::CurvesState,
    subtitles_ui: subtitles_ui::SubtitlesState,
    planner: planner::PlannerState,
    moodboard: moodboard_ui::MoodboardState,
    history: history_ui::HistoryState,
    autocut: autocut_ui::AutoCutState,
    tracking: tracking_ui::TrackState,
    retime: retime::RetimeUi,
    export_ui: export_ui::ExportUi,
    /// Some = the "Save Template" / "Save Profile" name windows are open (the String is the name field).
    template_name: Option<String>,
    profile_name: Option<String>,
    fullscreen: bool,
    selection: Vec<Id>,
    /// Selected transitions (timeline bands) - separate from the clip selection.
    sel_transitions: Vec<Id>,
    playhead: f64,
    export: Option<(Arc<Progress>, ExportKind)>,
    encoders: Vec<String>,
    toasts: Vec<feedback::Toast>,
    screenshot: Option<PathBuf>,
    started: Instant,
    /// Window starts hidden (see main.rs); shown once the first frame has been painted.
    window_shown: bool,
    /// Opening without a flash (`winpos::Reveal`).
    reveal: crate::winpos::Reveal,
    first_frame_at: Option<Instant>,
    /// Updates run so far, up to 4 (`SE_STARTUP_TRACE`).
    startup_frames: u8,
    screenshot_requested: bool,
    close_confirmed: bool,
    /// Close was requested during an export: cancel it, then re-request the close once it has finished.
    close_after_export: bool,
    /// fix/screen-record: the window was closed mid-recording - close once the mp4 is finished.
    close_after_recording: bool,
    was_playing: bool,
    /// Last title sent to the OS - `send_viewport_cmd` forces a repaint, so only send on change.
    last_title: String,
    palette: Palette,
    /// Newest rendered frame, handed to the preview pane when it draws.
    pending_frame: Option<Arc<Frame>>,
    /// Actions requested by panels this frame (transport, context menus, breadcrumb).
    pending_actions: Vec<Action>,
    mcp: Option<(mcp::Server, Receiver<mcp::ToolCall>)>,
    mcp_port_running: u16,
    mcp_jobs: Vec<McpJob>,
    /// ws:quick-export: the Quick Export output to open in the media player once its export finishes.
    quick_open: Option<PathBuf>,
    /// Library "Convert To…" jobs: (progress, output path) - polled each frame, imported when done.
    convert_jobs: Vec<(Arc<Progress>, PathBuf)>,
    /// Asset id + target extension for the Convert To… options window.
    convert_dialog: Option<(Id, String)>,
    /// Compress… window state (None = closed).
    compress: Option<Compress>,
    /// A working yt-dlp was found - gates the Library's URL import. Detected on a background thread
    /// (it spawns `yt-dlp --version`) at start-up and again when the setting changes.
    ytdlp_available: Arc<std::sync::atomic::AtomicBool>,
    /// Import-URL window state: (url, audio only).
    url_dialog: Option<(String, bool)>,
    /// Running URL downloads - polled each frame, imported into the library when they finish.
    downloads: Vec<crate::media::ytdlp::Download>,
    /// feat/reference-clips: the Find a Reference pane, its searches / imports and reference transcriptions.
    references: reference_ctl::RefState,
    /// One receiver per import batch: ffprobe runs on a worker, `poll_probes` adopts the results.
    probes: Vec<Receiver<crate::engine::import::Probed>>,
    /// Panes drawn last frame (`pane_drawn`) and the ones drawn so far this frame. A pane's side
    /// effects (Auto-cut's timeline shading, the tracker box, the Source monitor's Space/JKL) apply only
    /// while it is on screen, and last frame's set keeps that independent of the tile tree's draw order.
    panes_shown: Vec<Pane>,
    panes_drawing: Vec<Pane>,
    /// Fonts already handed to the rasterizer (so we only reload when the list grows).
    loaded_fonts: usize,
    // ---------------- round 3 ----------------
    /// The eframe glow context (None when eframe runs without one) and the renderer it reports.
    gl: Option<Arc<eframe::glow::Context>>,
    gpu_name: String,
    /// GPU renderer, built lazily from `gl` while `settings.gpu` is on; None = CPU compositor.
    gpu: Option<GpuRenderer>,
    /// Effect catalogue thumbnails: the egui textures (kept alive while the panel shows them) and the
    /// key set they were built from, so they are re-rendered only when the stock image or size changes.
    /// GPU frame requests from export threads and movie-mode prerender workers (they decode; we composite
    /// on the GL context) - shared, since both are served identically.
    gpu_export: (
        std::sync::mpsc::Sender<crate::engine::export::GpuFrameRequest>,
        std::sync::mpsc::Receiver<crate::engine::export::GpuFrameRequest>,
    ),
    /// The GPU canvas the preview paints (zero-copy): id + pixel size. Stays valid until the next GPU
    /// render, which is also when it is replaced.
    gpu_tex: Option<(egui::TextureId, [u32; 2])>,
    /// glow texture -> egui id. The renderer's pool reuses a handful of textures, so registering each one
    /// once keeps eframe's texture map small (registering per frame would grow it forever).
    gpu_tex_ids: std::collections::HashMap<eframe::glow::Texture, egui::TextureId>,
    effect_thumbs: Vec<egui::TextureHandle>,
    effect_thumbs_key: Option<(String, u32)>,
    /// Editor background image: (path, blur radius, texture) - reloaded when either key changes.
    bg_tex: Option<(String, u8, egui::TextureHandle)>,
    /// The GPU path failed once - do not retry until the setting is switched off and on again.
    gpu_failed: bool,
    /// The frame the GPU rendered last: its buffer is reused once the preview released it.
    gpu_prev: Option<Arc<Frame>>,
    tools: tools::ToolsState,
    nodes: nodes::NodesState,
    mixer: mixer_ui::MixerState,
    markers: markers_ui::MarkersState,
    buses: BusGraph,
    capture_ui: capture_ui::CaptureUi,
    frame_ui: frame_ui::FrameUi,
    shader_ui: shader_ui::ShaderUi,
    import_ui: import_ui::ImportUi,
    paste_ui: paste_ui::PasteUi,
    /// Running screen recording / voiceover (voiceover remembers the timeline time it started at, and
    /// whether playback was rolling under it).
    screen_rec: Option<(crate::engine::capture::Capture, PathBuf)>,
    voice_rec: Option<(crate::engine::capture::Capture, PathBuf, (f64, bool))>,
    /// ws:panels-multiscreen: (an export, Export Frame) was running / open last frame: the Rendering pane
    /// comes up when one starts (`render_pane::reveal_on_start`).
    render_revealed: (bool, bool),
    /// ws:panels-multiscreen: monitors, the setup window.
    screens: screens_ctl::ScreensState,
    /// Running Draw take: the drawing every stroke joins, and the timeline time it started at.
    draw_rec: Option<(Id, f64)>,
    /// Viewport focus last frame (record-on-blur watches this).
    was_focused: bool,
    /// Ctrl+Alt+C clipboard for Paste Attributes.
    attrs: Option<Clip>,
    /// Ctrl+C / Ctrl+X clip clipboard - a template (clips + the assets they use), so paste reuses
    /// `Project::place_clips` and its fresh clip / link ids.
    clipboard: Option<crate::settings::Template>,
    /// Text to hand the OS clipboard at the end of the frame. egui-winit only emits `Event::Paste` when
    /// the system clipboard holds text (egui-winit-0.33.3 src/lib.rs:823 returns without pushing the key
    /// event either way), so a Ctrl+V after an internal-only copy produced NO event at all and could
    /// never be bound. Copying clips therefore also writes them out as text.
    os_clipboard: Option<String>,
    // ---- ws:source-monitor ----
    /// The Source monitor (`Pane::Source`, replaces the old `lib_preview` Preview-pane takeover): a
    /// player of its own so it never disturbs the program monitor or the timeline playhead, and the
    /// texture the pane paints this frame.
    source: Option<crate::ui::source_ui::SourceState>,
    source_tex: Option<egui::TextureHandle>,
    /// This update's uploaded frame, computed once (`Player::take_frame` consumes the buffered frame, so
    /// pulling it twice in one update would starve whichever call came second). The Source pane reads it.
    source_live: Option<library::PreviewFrame>,
    /// Transport focus: true = Space/JKL/I/O drive the Source monitor (last-clicked transport wins),
    /// false = the timeline, the fallback. See `source_ctl::act`.
    source_focus: bool,
    /// A queued Source-monitor open (needs the egui ctx a new `Player` takes) - see `source_pane::tick`.
    source_pending: Option<source_pane::Pending>,
    /// Movie mode pre-render cache.
    prerender: PreRender,
    /// The project Movie Mode's pre-render was last made from: an edit re-renders only the seconds that
    /// differ from it (`playback::video_dirty_spans`), not the whole timeline. None = render everything.
    prerender_base: Option<Project>,
    /// Movie mode paused the clock because the frame under the playhead was not rendered yet.
    movie_stall: bool,
    /// True while playback is held because the player reported buffering (spinner shown).
    buffer_stall: bool,
    /// ---- ws:play-gate ---- Buffer before playing: Play waits here until the frames ahead are ready.
    play_gate: playgate::Gate,
    /// A script picked from the Scripts menu, run on the next update (outside menu layout).
    run_script_path: Option<std::path::PathBuf>,
    /// Proxy build in flight: (source path, proxy file, job). One transcode at a time.
    proxy_job: Option<(String, std::path::PathBuf, std::sync::Arc<crate::engine::export::Progress>)>,
    /// source path -> proxy file, as last pushed to the player.
    proxy_map: std::collections::HashMap<String, String>,
    /// Next time the asset list is rescanned for missing proxies.
    proxy_scan_at: Option<Instant>,
    /// Preview canvas size in px, as the pane last reported it (the GPU renders at this size).
    canvas: (u32, u32),
    /// dshow audio inputs, listed once when the Settings / capture windows first need them.
    audio_inputs: Option<Vec<(String, bool)>>,
    /// Panes whose draw panicked: shown as a message instead of taking the whole editor down.
    /// Panes whose draw panicked: off until a restart, listed by the title bar's warning (`panes::error_icon`).
    failed_panes: Vec<Pane>,
    // ---- ws:registries-schema-hooks ----
    // ---- ws:canvas-handles-monitor ----
    // deviation (see PR body): retyped from wave-0b's `Option<AltRenderKind>` no-op placeholder to the
    // real coalescing state (`monitor::AltRenderState`) this workstream builds - anticipated in the
    // plan's own risk table ("wave-0b's alt_render App-field stub type may not match ... First commit
    // retypes that one field if needed - isolated, called out in the PR description").
    /// The monitor's async alt-render pipeline (hover preview of an effect/transition/gallery item) -
    /// see `monitor.rs`'s doc comment.
    pub(crate) alt_render: monitor::AltRenderState,
    // ---- ws:size-diet ----
    /// The "What's New" window (whatsnew.rs) is open - set on a version bump, or by `Action::WhatsNew`.
    pub(crate) whatsnew_open: bool,
    /// winpos's window-rect debounce: (drag/move started at, the rect it saw) while unsettled, `None`
    /// once saved. Owned here so `whatsnew::tick` can thread it into `winpos::tick` every frame.
    pub(crate) winpos_pending: Option<(Instant, [i32; 4])>,
    /// ws:simplicity: the hold-Alt radial menu
    pub(crate) radial: crate::ui::radial::RadialState,
    // ---- ws:forgiveness ----
    // deviation: unlike Settings/Project, this struct had no pre-seeded per-workstream marker section
    // (only ws:registries-schema-hooks/ws:size-diet above) - adding one here, following the same
    // pattern, since a future workstream will need the same treatment this struct's other fields got.
    /// Non-blocking confirm windows queued by `crate::ui::confirm::ask`/`ask_app`/`ask_discard`,
    /// drained from the thread-local staging queue and drawn by `confirm::draw` (a WINDOW_DRAWER).
    /// `pub(crate)`: `confirm::draw` lives in a SIBLING module (`crate::ui::confirm`, not a descendant
    /// of `app`), so it needs crate-wide access to reach this field directly.
    pub(crate) confirm_active: Vec<confirm::Pending>,
    /// Send the close again: the original one was held back to ask, commit or finish something first (close_ctl.rs).
    /// Stays set until it arrives.
    pending_close: bool,
    /// Said yes to ending the recording / to dropping the unsaved changes, for the close that is sent again.
    close_agreed: bool,
    close_discard: bool,
    /// The number being typed was committed for this close.
    close_committed: bool,
    /// Debounced off-thread autosave state (see autosave.rs).
    autosave: autosave::AutosaveState,
    /// `Action::RestoreBackup` opened the "Restore Autosave…" window (recovery.rs's `restore_window`).
    restore_backup_open: bool,
    // ---- ws:player-rate-loop ----
    /// Timeline seconds a Play In->Out / Play Around / Play to Out should auto-pause at; cleared once
    /// reached (or if playback stops some other way). See `playback_ctl::tick`.
    play_stop_at: Option<f64>,
    /// `playhead` as of the last `playback_ctl::tick` - lets the paused-playhead-change scrub fire once
    /// per change instead of every frame.
    scrub_last_t: f64,
    // ---- ws:command-palette ----
    /// Ctrl+K palette state. Named `cmd_palette`, not `palette` - `App.palette` is already the live
    /// theme `Palette` (`self.palette` is read constantly for colours throughout `ui::app`), so reusing
    /// that name for the command palette would shadow/collide with it everywhere.
    cmd_palette: palette::PaletteState,
    /// F1 cheat-sheet overlay open/closed.
    cheat_sheet_open: bool,
    /// `scripting::list()` + `scripting::meta()` for every script, refreshed at 1 Hz by `palette_ctl::
    /// tick` (re-parsing every script's header on every frame would be silly - see `App::script_metas`).
    script_meta_cache: (Instant, Vec<scripting::ScriptMeta>),
    /// Re-entrancy guard for `App::fire_hook`: true while a hook is already running, so a hook that
    /// itself calls `tool`/triggers another hook-firing event can't recurse.
    hook_running: bool,
    /// Scripts disabled for the session after their `@on` hook overran its budget once (one toast, then
    /// silently skipped by `fire_hook` for the rest of the session).
    disabled_hooks: Vec<PathBuf>,
    /// Selection signature last handed to `fire_hook("selection_changed", ...)` - `palette_ctl::tick`
    /// compares against `frame::SelSig::of(self)` each frame so the hook fires on any change (clips,
    /// transitions, subtitle cues OR the edit point - not just `self.selection`), exactly once.
    last_fired_selection: frame::SelSig,
    // ---- ws:layout-modes-onboarding ----
    /// The first-run welcome wizard while it is open - armed by `boot::run` on a fresh install (no
    /// file argument, no `--screenshot`), `Action::ShowWelcome` and the `onboarding.reset` tool.
    onboarding: Option<crate::ui::onboarding::Onboarding>,
    /// The home / empty-state cards were dismissed for this session (`ui::home`).
    home_dismissed: bool,
    // ---- ws:home-page ----
    /// The Home page (`home_ctl`): open, the recents read so far, the rename dialog.
    home: home_ctl::HomeState,
    // ---- ws:parity-formats ----
    /// Subtitle extraction / embedding and made-media jobs (`formats_ctl`).
    formats: formats_ctl::Formats,
    /// The selection `frame::tick` last reacted to, so auto-surface / glow fire once per change.
    sel_sig: frame::SelSig,
    // ---- ws:export-deliver ----
    // (same per-workstream section shape ws:forgiveness added above - this struct's pre-seeded markers
    // stop at ws:size-diet, so each later workstream appends its own)
    /// Render queue: exports waiting for the single `export` slot, popped in order by
    /// `tools_export::frame_tick` once it is free (and no bake is running).
    export_queue: std::collections::VecDeque<export_ui::ExportChoice>,
    /// In-flight bakes (render in place / stabilize / denoise / slow-mo) - at most one, stepped by
    /// `tools_export::frame_tick`; drawn by `windows()`'s "Rendering in place" job window.
    bake_jobs: Vec<tools_export::BakeJob>,
    // ---- ws:inspector-gallery ----
    /// Textures backing the Gallery's Looks/LUTs cards (kept alive while the pane shows them) - the
    /// (source, key) -> id/size cache itself is `gallery.rs`'s own thread-local, same convention as
    /// `effects_ui.rs`'s `THUMBS`, so `ui::gallery::show` (a sibling module, not a descendant of
    /// `ui::app`) can read it without needing an `&App` reference.
    gallery_textures: Vec<egui::TextureHandle>,
    /// Gallery pane state (open tab, save-from-selection scratch).
    gallery: crate::ui::gallery::GalleryState,
    /// The Library's kind filter and the Gallery's tab before the Audio / Animate page set its own.
    page_kept: Option<(u8, crate::ui::gallery::GalleryTab)>,
    /// "Save to Gallery…" / rename / tags prompt (`gallery_mine`).
    save_dialog: gallery_mine::SaveDialog,
    /// ws:animator-templates: the Use Template and Template Builder windows (`template_ctl`).
    templates: template_ctl::State,
    /// The sound the Gallery is previewing (`gallery_mine::frame`).
    sound_playing: Option<PathBuf>,
    // ---- ws:media-library ----
    /// Image-sequence bakes and consolidate copies in flight, polled by `media_sync::tick`.
    media_jobs: Vec<media_sync::MediaJob>,
    /// Next time `media_sync::tick` rescans the assets for missing files (2 s cadence, like proxies).
    /// The set itself lives in `library.offline` - the one copy `App::asset_status` and the library
    /// rows both read.
    offline_scan_at: Option<Instant>,
    // ---- ws:transcript-captions ----
    /// Background whisper / tracking / TTS jobs started outside the Subtitles pane (clip menu, MCP),
    /// the clip-menu model download and the "View transcript" window - see transcript_ctl.rs.
    transcript: transcript_ctl::TranscriptState,
    /// ws:addon-voice: the Voiceover pane's Speech section (speech_ctl.rs).
    speech: speech_ctl::SpeechState,
    // ---- ws:pro-monitor ----
    /// Dynamic-trim arming, the dual-frame trim view's decode slots, Scopes open/closed and the
    /// eyedropper's armed (clip, target) - see `monitor.rs`'s `MonitorState` doc comment.
    monitor: monitor::MonitorState,
    // ---- ws:jobs-panel ----
    /// Jobs pane state: the per-frame row snapshot + the recent-finished log (`jobs_pane::tick`).
    jobs: crate::ui::jobs_ui::JobsState,
    /// "Build this proxy next" (a source path) - honoured by `jobs::pick_next_proxy`, cleared once it starts.
    proxy_next: Option<String>,
    // ---- ws:pro-timeline ----
    /// Ctrl+F Find window state (open/closed, query buffer).
    find: crate::ui::find_ui::FindState,
    // ---- ws:job-completion-hitches ----
    /// Stopped recordings waiting for ffmpeg to finalise the file - `jobs::poll_recordings`, per frame.
    pending_recordings: Vec<jobs::PendingRecording>,
    /// `timeline.import` jobs (report parsed + media probed on a worker) - `jobs::poll_timeline_imports`
    /// applies each (progress, report, replace) once done.
    pending_timeline_imports: Vec<(Arc<Progress>, Arc<Mutex<Option<crate::engine::import::ImportReport>>>, bool)>,
    // ---- ws:ui-kit ----
    /// `ui.input` steps waiting for `raw_input_hook` and `ui.screenshot` shots waiting for their image.
    uikit: tools_uikit::UiKit,
    // ---- ws:pages ----
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:perf-baseline ----
    /// Frame-time HUD numbers (`ui::hud`), fed at the end of every `update`, drawn when `settings.hud`.
    hud: crate::ui::hud::Hud,
    // ---- ws:perf-window ----
    /// The Performance pane (`ui::perf_ui`, `perf_ctl`).
    perf: crate::ui::perf_ui::PerfWin,
    // ---- ws:animator ----
    animator: crate::ui::animator::AnimState,
    // ---- ws:beat-aligner ----
    beats: crate::ui::beat_aligner::AlignState,
    /// Continuous marking has its undo step for this play.
    beats_run_undo: bool,
    // ---- ws:music-burn ----
    music: crate::ui::music_ui::MusicState,
    /// "Draw a motion path" is armed: the next Viewer stroke becomes a path the selection follows.
    path_armed: bool,
    // ---- ws:device-emulator ----
    emulator: crate::ui::emulator::EmuState,
    /// The Platform Emulator's own copy of the picture when the Preview pane is hidden (nobody else uploads it).
    emulator_tex: Option<egui::TextureHandle>,
    // ---- feat/styles-context ----
    /// The Project Context pane's edit buffer and typing-burst undo snapshot (`styles_ctl`).
    styles_ctx: crate::ui::styles_ui::CtxState,
    /// Speech-to-text was installed when the Learn a style window opened (words per minute).
    styles_ctx_can_transcribe: bool,
    // ---- feat/scripts-editor ----
    /// The Script Editor pane's open file, its text and the menu's Rename… box (`scripts_ctl`).
    script_editor: crate::ui::script_editor::ScriptEditor,
    /// The pane's Run was pressed: `scripts_ctl::tick` runs it next frame, outside the pane draw.
    script_editor_run: bool,
    /// The loop range the In / Out Loop set: while the player still loops exactly that, it follows the
    /// marks as they move (`preview_pane::follow_inout_loop`).
    inout_loop: Option<(f64, f64)>,
    /// Auto playback resolution's state (`preview_pane::auto_res`).
    auto_res: preview_pane::AutoRes,
    // ---- ws:project-color-fps ----
    /// "Match project to this video?" waiting for an answer (`project_match`).
    match_offer: Option<project_match::MatchOffer>,
    // ---- ws:mixed-footage ----
    /// The proxy / S-Log / camera cards and their answers (`footage_ctl`).
    footage: footage_ctl::State,
    // ---- ws:pro-schema ----
    /// The Assistant pane's prompt / pending requests / log (`ui::assistant_ui`).
    pub(crate) assistant: crate::ui::assistant_ui::AssistantState,
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    /// The Source monitor's GPU canvas (`GpuRenderer::render_source_texture`): id + pixel size. Valid
    /// until the next source render replaces it; None on the CPU path.
    source_gpu_tex: Option<(egui::TextureId, [u32; 2])>,
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    // ---- ws:assistant-pane ----
    /// The Assistant's running agent, queued request and held (guarded) MCP calls.
    assistant_rt: assistant_ctl::AssistantRt,
    // ---- ws:mcp-context ----
    /// Agent undo groups, `assistant.wait` long polls, the changed-clip flash and the MCP port wanted.
    mcp_ctx: tools_context::ContextState,
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    /// Dictation into the Assistant prompt (recorder + whisper job).
    voice: voice_ctl::VoiceState,
    // ---- ws:browser-layer ----
    /// Browser layers: the mouse recorder and waypoint mode.
    browser: browser_ctl::BrowserCtl,
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    /// HTML layers: the Edge renderer's jobs and the HTML editor window.
    pub(crate) html: html_ctl::HtmlState,
    // ---- ws:shader-library ----
    /// Shader effects / transitions from the library: whatever the UI side needs to keep.
    pub(crate) shader_lib: tools_shader::ShaderLibState,
    // ---- ws:skills ----
    // ---- ws:online-library ----
    /// The online library: the catalogue, downloads in flight, Gallery state.
    pub(crate) online: library_ctl::OnlineState,
    // ---- ws:timeline-tabs ----
    /// The background timeline tabs' views and the Rename Sequence window.
    tabs: timeline_tabs::TabsState,
    /// What the media files replaced on disk are like now (`replaced_ctl`).
    #[cfg(target_os = "macos")]
    replaced: replaced_ctl::Facts,
    // ---- ws:forum-export ----
    /// Retry in Software / Find the Problem / Play for exports (`export_fix`).
    export_fix: export_fix::ExportFix,
    // ---- ws:forum-preview ----
    /// Playback health chip and the VFR notice (`health_ctl`).
    health: health_ctl::State,
    // ---- ws:gap-group-sync ----
    /// A Sync by Audio correlating on its worker thread.
    group_sync: group_sync::SyncState,
    // ---- feat/plugins ----
    /// Installed plugins, their open panels and the Install from URL / confirm windows.
    plugins: plugins_ctl::PluginsUi,
    // ---- ws:parity-360 ----
    /// 360 Stabilize analyses in flight (`vr360_ctl`).
    vr360: vr360_ctl::State,
    // ---- ws:parity-io ----
    /// Media Properties, Open Network Stream, decode overrides, GPU choice, the ShuttlePRO.
    io: io_ctl::IoState,
}

// ---- ws:canvas-handles-monitor ----
// wave-0b's `AltRenderKind` placeholder enum (Hover/TrimView/Scopes/Wipe) is superseded by
// `monitor::AltRequest` (Effect/Transition/Gallery - pro-monitor, wave 3, adds TrimOut/TrimIn/
// Compare/Angle to that same enum per the plan) and removed here to avoid two parallel "what should
// the monitor render" types.

// ---- ws:forgiveness ----
/// The on-disk cache directory's size - `settings_ui::performance` (a sibling module, not a descendant
/// of `app`, so it can't reach `caches::cache_bytes` directly) reads this for its "Clear Caches" row.
pub fn caches_bytes_for_ui() -> u64 {
    caches::cache_bytes()
}

/// ws:addon-voice: Settings ▸ Add-ons' Install / Remove row for a voice add-on.
pub fn speech_addon_row(ui: &mut egui::Ui, addon: crate::engine::tts_addon::Addon) {
    speech_ctl::addon_row(ui, addon)
}

/// Marker in the undo stack for "a pane was dragged somewhere else". The arrangement itself lives in
/// `Layout`'s own (much shorter) history - this only keeps Ctrl+Z stepping back in the right order.
/// ponytail: once the layout history has scrolled past its 20 entries the marker undoes nothing; deepen
/// the layout stack if that ever bites.
pub(crate) const LAYOUT_STEP: &str = "\u{0}layout";

/// History panel filter bucket. `Layout` is a pane rearrangement (`LAYOUT_STEP`); everything else -
/// clip/effect/marker/text/project edits - is `Editing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryCategory {
    Editing,
    Layout,
}

/// One entry in the undo/redo stack, doubling as a History panel row. `label` stays EMPTY for project
/// edits - the History panel derives one lazily from neighbouring snapshots (`describe_change`), which
/// keeps the per-gesture push free of JSON parses and labels each row with its own edit instead of the
/// previous one. Only sentinel entries (layout steps) carry a fixed label.
#[derive(Clone)]
pub(crate) struct UndoEntry {
    pub json: Snap,
    pub label: String,
    /// Seconds since Unix epoch (`SystemTime`, not `Instant` - a History panel needs a real clock to
    /// group by day and survive across app restarts... though the stack itself is session-only today;
    /// kept as a real timestamp anyway since "session-only" is the smaller, more surprising fact here).
    pub at: f64,
    pub category: HistoryCategory,
}

/// An undo snapshot. An edit pushes the project itself (a clone: a few ms even with megabytes of HTML
/// sources); it becomes JSON text only when something reads it as text (History labels, MCP
/// `history.*`, tests), once. Serialising a big project on every trim was most of an edit's commit
/// time (`bench_trim_commit`); Undo/Redo take the project back without a parse.
#[derive(Clone)]
pub(crate) struct Snap(Arc<(std::sync::OnceLock<String>, Mutex<Option<Project>>)>);

impl Snap {
    pub fn of(p: Project) -> Self {
        Snap(Arc::new((std::sync::OnceLock::new(), Mutex::new(Some(p)))))
    }
    /// The JSON text (serialised now on first use).
    pub fn text(&self) -> &str {
        self.0 .0.get_or_init(|| {
            let p = self.0 .1.lock().unwrap_or_else(|e| e.into_inner()).take();
            p.map(|p| p.to_json()).unwrap_or_default()
        })
    }
    /// Identity for caches keyed by entry (History labels) - reading it never serialises.
    pub fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    /// Has this snapshot been turned into text yet (the regression test's probe).
    pub fn is_text(&self) -> bool {
        self.0 .0.get().is_some()
    }
    /// The project it holds: a clone while it is still one, else parsed from its text.
    pub fn project(&self) -> Result<Project, String> {
        if let Some(j) = self.0 .0.get() {
            return Project::from_json(j);
        }
        let held = self.0 .1.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match held {
            Some(p) => Ok(p),
            None => Project::from_json(self.text()),
        }
    }
}
impl std::ops::Deref for Snap {
    type Target = str;
    fn deref(&self) -> &str {
        self.text()
    }
}
impl From<String> for Snap {
    fn from(s: String) -> Self {
        let cell = std::sync::OnceLock::new();
        let _ = cell.set(s);
        Snap(Arc::new((cell, Mutex::new(None))))
    }
}
impl From<&str> for Snap {
    fn from(s: &str) -> Self {
        Snap::from(s.to_owned())
    }
}
impl From<Project> for Snap {
    fn from(p: Project) -> Self {
        Snap::of(p)
    }
}
impl PartialEq<str> for Snap {
    fn eq(&self, other: &str) -> bool {
        // a held project serialises to an object: a sentinel (LAYOUT_STEP) never matches it, unparsed
        if !self.is_text() && !other.starts_with('{') {
            return false;
        }
        self.text() == other
    }
}
impl PartialEq<&str> for Snap {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}
impl PartialEq<String> for Snap {
    fn eq(&self, other: &String) -> bool {
        *self == **other
    }
}
impl std::fmt::Debug for Snap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

fn now_secs() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// `describe` for two snapshots read as text (`history.list`).
pub(crate) fn describe_change(old_json: &str, new_json: &str) -> String {
    match (Project::from_json(old_json), Project::from_json(new_json)) {
        (Ok(old), Ok(new)) => describe(&old, &new),
        _ => "Edit project".into(),
    }
}

/// A short, best-effort name for the change from `old` to `new`, worded to follow "Undo" ("Move a clip"). It
/// compares a handful of high-signal counts and fields, then the clips one by one: a quick glance, not a changelog.
/// Walks both projects: only what shows a label calls it (lazily, cached: `HistoryState::label_for`), NEVER the
/// per-gesture undo push.
pub(crate) fn describe(old: &Project, new: &Project) -> String {
    let clips = |p: &Project| p.tracks.iter().map(|t| t.clips.len()).sum::<usize>();
    let effects = |p: &Project| p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.effects.len()).sum::<usize>();
    let some = |n: usize| if n == 1 { "a clip".to_string() } else { format!("{n} clips") };
    let (oc, nc) = (clips(old), clips(new));
    match nc.cmp(&oc) {
        std::cmp::Ordering::Greater => return format!("Add {}", some(nc - oc)),
        std::cmp::Ordering::Less => return format!("Remove {}", some(oc - nc)),
        std::cmp::Ordering::Equal => {}
    }
    let same = |a: &str| Some(a.to_string());
    let field = if (old.width, old.height) != (new.width, new.height) {
        same("Change project resolution")
    } else if (old.fps - new.fps).abs() > f64::EPSILON {
        same("Change project frame rate")
    } else if old.tracks.len() != new.tracks.len() {
        same(if old.tracks.len() < new.tracks.len() { "Add a track" } else { "Remove a track" })
    } else if old.markers.len() != new.markers.len() {
        same("Edit markers")
    } else if old.subtitles.len() != new.subtitles.len() {
        same("Edit subtitles")
    } else if old.notes.len() != new.notes.len() {
        same("Edit notes")
    } else if old.plan.len() != new.plan.len() {
        same("Edit the planner")
    } else if old.moodboard.len() != new.moodboard.len() {
        same("Edit the moodboard")
    } else if effects(old) != effects(new) {
        same("Edit effects")
    } else if old.name != new.name {
        same("Rename the project")
    } else if (old.in_point, old.out_point) != (new.in_point, new.out_point) {
        same("Change In / Out")
    } else {
        None
    };
    let transitions = || {
        let of = |p: &Project| p.tracks.iter().flat_map(|t| t.transitions.clone()).collect::<Vec<_>>();
        let (o, n) = (of(old), of(new));
        (o != n).then(|| ["Change", "Add", "Remove"][if n.len() > o.len() { 1 } else if n.len() < o.len() { 2 } else { 0 }].to_string() + " transition")
    };
    field.or_else(|| describe_clips(old, new)).or_else(transitions).unwrap_or_else(|| "Edit project".into())
}

/// `describe` for the clips both have: what the changed ones have in common.
fn describe_clips(old: &Project, new: &Project) -> Option<String> {
    fn place(p: &Project) -> std::collections::HashMap<Id, (usize, &Clip)> {
        p.tracks.iter().enumerate().flat_map(|(t, tr)| tr.clips.iter().map(move |c| (c.id, (t, c)))).collect()
    }
    let was = place(old);
    let (mut n, mut moved, mut trimmed, mut fields) = (0, false, false, std::collections::BTreeSet::new());
    for (id, (track, c)) in place(new) {
        let Some((t0, c0)) = was.get(&id) else { continue };
        let (Ok(Value::Object(a)), Ok(Value::Object(b))) = (serde_json::to_value(c0), serde_json::to_value(c)) else {
            continue;
        };
        let mut keys: Vec<&String> = a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).collect();
        if keys.is_empty() && *t0 == track {
            continue;
        }
        n += 1;
        trimmed |= c0.duration != c.duration;
        moved |= c0.start != c.start || *t0 != track;
        keys.retain(|k| !matches!(k.as_str(), "start" | "duration" | "src_in"));
        fields.extend(keys.into_iter().map(|k| match k.as_str() {
            "x" | "y" => "position".to_string(),
            k => k.replace('_', " "),
        }));
    }
    let clips = if n == 1 { "a clip".to_string() } else { format!("{n} clips") };
    match (n, fields.len()) {
        (0, _) => None,
        (_, 0) if trimmed => Some(format!("Trim {clips}")),
        (_, 0) if moved => Some(format!("Move {clips}")),
        (_, 0) => Some(format!("Slip {clips}")),
        (_, 1) => Some(format!("Change {}", fields.first()?)),
        _ => Some(format!("Edit {clips}")),
    }
}

/// Drop the undo steps that would change nothing: entering a name field leaves one, and Undo would look dead. Stops
/// at a layout step. What `timeline_tabs::before_restore` carries over anyway does not count.
fn skip_unchanged(undo: &mut Vec<UndoEntry>, live: &Project) {
    while let Some(e) = undo.last().filter(|e| e.json != LAYOUT_STEP) {
        let Ok(mut p) = e.json.project() else { return };
        p.audio_only_preview = live.audio_only_preview;
        p.timeline_tabs = live.timeline_tabs.clone();
        if !same_project(&p, live) {
            return;
        }
        undo.pop();
    }
}

/// `a` and `b` would save as the same file. Stops at the first difference.
fn same_project(a: &Project, b: &Project) -> bool {
    struct Rest<'a>(&'a [u8]);
    impl std::io::Write for Rest<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.strip_prefix(buf).ok_or(std::io::ErrorKind::Other)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let Ok(a) = serde_json::to_vec(a) else { return false };
    let mut rest = Rest(&a);
    serde_json::to_writer(&mut rest, b).is_ok() && rest.0.is_empty()
}

/// Push an undo snapshot (capped) and clear the redo history. Labels are NOT derived here - that cost
/// (two project parses) belongs to the History panel, lazily; see `UndoEntry::label`.
fn push_undo_json(undo: &mut Vec<UndoEntry>, redo: &mut Vec<UndoEntry>, json: impl Into<Snap>) {
    let json = json.into();
    let entry = if json == LAYOUT_STEP {
        UndoEntry { label: "Rearrange panels".into(), category: HistoryCategory::Layout, at: now_secs(), json }
    } else {
        UndoEntry { json, label: String::new(), category: HistoryCategory::Editing, at: now_secs() }
    };
    undo.push(entry);
    if undo.len() > 200 {
        undo.remove(0);
    }
    redo.clear();
}

/// Moved/renamed sources: re-point assets to `project_dir/<file name>` when that exists (a silent black
/// preview is the alternative); returns the paths that are still missing.
fn relocate_assets(project: &mut Project, project_dir: Option<&Path>) -> Vec<String> {
    if let Some(d) = project_dir {
        crate::paths::adopt_project(project, d);
    }
    let mut missing = Vec::new();
    for a in &mut project.assets {
        if Path::new(&a.path).exists() {
            continue;
        }
        match project_dir.and_then(|d| crate::paths::beside(d, &a.path)) {
            Some(p) => a.path = p.to_string_lossy().into_owned(),
            None => missing.push(a.path.clone()),
        }
    }
    missing
}

/// Run something that may panic (GPU driver, pre-render, a panel widget) without taking the editor
/// down - same policy as the decoder threads. None = it panicked.
/// ponytail: the panic message goes to the default hook (stderr); the caller toasts and degrades.
fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

/// Give the clip's last effect a mask, or the clip itself when it has no effects. False = there is one
/// already, or the clip is audio (a mask shapes pixels, and audio has none).
fn preview_canvas(canvas: (u32, u32), quality: u32) -> (u32, u32) {
    if canvas.0 == 0 || canvas.1 == 0 {
        return (0, 0);
    }
    let q = quality.clamp(25, 100) as f32 / 100.0;
    (((canvas.0 as f32 * q) as u32).max(16), ((canvas.1 as f32 * q) as u32).max(16))
}

/// `preview_max_width` applied to a canvas size, keeping the aspect ratio. Must match
/// `Player::set_canvas`, or the GPU renders at a different shape than the player decodes at.
fn clamp_canvas(w: u32, h: u32, max_width: u32) -> (u32, u32) {
    if max_width > 0 && w > max_width {
        (max_width, ((h as u64 * max_width as u64) / w.max(1) as u64).max(1) as u32)
    } else {
        (w, h)
    }
}

/// Render size for an image export: downscales are rendered straight at the target (the compositor's
/// `Scaler` does the filtering), upscales are rendered at project size and enlarged by ffmpeg with the
/// chosen resize flag - rendering a 4K frame from a 1080p timeline gains nothing but time.
fn frame_render_size(project: (u32, u32), target: (u32, u32)) -> (u32, u32) {
    let (pw, ph) = (project.0.max(16), project.1.max(16));
    let (tw, th) = (target.0.max(16), target.1.max(16));
    if tw <= pw && th <= ph {
        (tw, th)
    } else {
        (pw, ph)
    }
}

// TODO(ui-panels-fx): call these from `effects_ui::set_thumbnail(kind, ...)` once that hook exists -
// the app renders each kind once on the GPU from this source and hands the result over.
#[allow(dead_code)]
/// Cache key of one effect thumbnail: kind, source image and size. Changing the stock image (or the
/// grid size) invalidates every thumbnail; two different effects never share a key.
fn timeline_is_empty(p: &Project) -> bool {
    p.is_empty() && p.main_stash.as_ref().is_none_or(|s| s.tracks.iter().all(|t| t.clips.is_empty()))
}

/// Compress… window state: what to shrink, how hard, and where the result goes.
struct Compress {
    src: PathBuf,
    /// false = quality (CRF), true = size target.
    by_size: bool,
    crf: u32,
    target_mb: f64,
    overwrite: bool,
    source_bytes: Option<u64>,
    duration: Option<f64>,
}

impl Compress {
    fn new(src: PathBuf, crf: u32) -> Self {
        let source_bytes = std::fs::metadata(&src).ok().map(|m| m.len());
        let duration = crate::engine::convert::probe_seconds(&src);
        // default target: half the current size, which is what "compress this" usually means
        let target_mb = source_bytes.map_or(10.0, |b| (b as f64 / 2e6).max(0.1));
        Self { src, by_size: false, crf: crf.max(23), target_mb, overwrite: false, source_bytes, duration }
    }
}

/// Where "Convert To…" writes: `<stem>_converted.<ext>` next to the source, uniquified so a convert can
/// never overwrite the source itself or a file already on disk (possibly one the timeline is using).
pub(crate) fn converted_path(src: &Path, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "output".into());
    let mut out = src.with_file_name(format!("{stem}_converted.{ext}"));
    let mut n = 2;
    while out.exists() {
        out = src.with_file_name(format!("{stem}_converted_{n}.{ext}"));
        n += 1;
    }
    out
}

/// Editors built in this process - the player test checks player mode builds none.
pub(crate) static EDITORS_BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>, screenshot: Option<PathBuf>) -> Self {
        // eframe restores the window rect from the last session, which may be on another monitor
        // (automation runs stay where their saved rect puts them - see winpos::background)
        if !crate::winpos::background() {
            crate::winpos::place_on_cursor_monitor(cc);
        }
        // feat-retro-2000s-pack: the Classic 2000s shaders into the library folder (once, off this thread)
        crate::engine::retro::ensure_installed();
        let mut app = Self::build(&cc.egui_ctx, cc.gl.clone(), screenshot);
        // a media file from Explorer never gets here: `main` starts the player (`crate::player`) for it
        if let Some(p) = open {
            app.open_path(&p);
        }
        app
    }

    /// The editor the player (`crate::player::Root`) hands its window to: `path` on the timeline,
    /// the playhead at `t`, paused - built at that moment, in this process.
    pub fn from_player(ctx: &egui::Context, gl: Option<Arc<eframe::glow::Context>>, path: &std::path::Path, t: f64) -> Self {
        let mut app = Self::build(ctx, gl, None);
        app.open_path(path);
        app.seek(t);
        app
    }

    /// Test view of what the player handed over: the project and the playhead.
    #[cfg(test)]
    pub(crate) fn project_and_playhead(&self) -> (&Project, f64) {
        (&self.project, self.playhead)
    }

    /// Everything `new` does but window placement and the command-line file: from a bare egui context
    /// (and GL, when there is one) - so the player can build the editor late, and a test headless.
    pub(crate) fn build(ctx: &egui::Context, gl: Option<Arc<eframe::glow::Context>>, screenshot: Option<PathBuf>) -> Self {
        EDITORS_BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(target_os = "macos")]
        crate::mac::keys::install(ctx);
        crate::ui::number_text(ctx);
        crate::perf::startup_mark("app: build");
        let (mut settings, settings_bad) = Settings::load_reporting();
        crate::perf::startup_mark("app: settings loaded");
        #[cfg(target_os = "macos")] // the saved UI scale, from the first frame (Windows applies it when the slider moves)
        ctx.set_zoom_factor(settings.ui_scale);
        // ---- ws:neutral-web ---- (before anything builds a cache path or opens a link)
        Settings::set_cache_folder(&settings.cache_folder);
        crate::engine::browsers::set_choice(&settings.web_browser);
        crate::ui::set_time_format(crate::ui::TimeFormat::from_id(&settings.time_format)); // ws:parity-editing
        crate::ui::set_always_show(settings.keep_controls);
        // ---- ws:pages ---- (a pre-pages file keeps its old tree as the "Before update" profile)
        layout_ctl::migrate_to_pages(&mut settings);
        media::ffpipe::set_dir(&settings.ffmpeg_dir);
        media::ytdlp::set_dir(&settings.ytdlp_dir);
        crate::engine::gpu_pick::set_choice(&settings.gpu_adapter); // ws:parity-io: before any decoder opens
        theme::apply(ctx, &settings.theme, &settings.palette, &settings.ui_look);
        theme::clear_borders(ctx, settings.clear_borders); // ws:forum-ui
        crate::perf::startup_mark("app: theme + fonts");
        let backend = Backend::parse(&settings.decoder);
        let text = Arc::new(Mutex::new(TextRasterizer::new()));
        {
            // warm the font list off-thread so the first text clip / inspector doesn't hitch
            let t = text.clone();
            std::thread::spawn(move || {
                if let Ok(mut t) = t.lock() {
                    t.load_system_fonts();
                }
            });
        }
        // ---- ws:layout-modes-onboarding ----
        // The Explorer context-menu install that used to run here on every launch (guarded on
        // settings.context_menu / no --screenshot / release build / not yet installed) now lives in
        // `boot::run`: a first run arms the welcome wizard, whose opt-in checkbox is the consent that
        // was missing; later launches keep the same guard, gated on that recorded consent.
        let mut player = Player::new(ctx.clone(), backend, text.clone());
        crate::perf::startup_mark("app: player");
        player.set_cache_bytes(crate::playback::cache_budget_bytes(settings.cache_mb));
        let waveforms = WaveformCache::new(ctx.clone(), backend);
        let thumbs = ThumbCache::new(ctx.clone(), backend);
        crate::perf::startup_mark("app: waveforms + thumbs");
        let hotkeys = Hotkeys::from_settings(&settings);
        let palette = theme::palette_with(ctx, &settings.palette);
        // GL belongs to this (UI) thread; the renderer itself is built on first use so a driver that
        // rejects the shaders only costs a toast.
        let gpu_name = gl
            .as_ref()
            .map(|gl| {
                use eframe::glow::HasContext;
                unsafe { gl.get_parameter_string(eframe::glow::RENDERER) }
            })
            .unwrap_or_else(|| "no OpenGL context".into());
        // the current page's tree; an old one without the round-3 panes resets to that page's default
        crate::perf::startup_mark("app: gl name");
        let layout = Layout::from_json(&settings.layout).unwrap_or_else(|| layout_ctl::page_default(&settings.page));
        let layout_json = layout.to_json();
        let mut app = Self {
            project: Project::new(),
            project_path: None,
            dirty: false,
            saved: Some(Project::new().to_json()),
            undo: Vec::new(),
            redo: Vec::new(),
            settings,
            hotkeys,
            text,
            fonts: Vec::new(),
            player,
            waveforms,
            thumbs,
            layout,
            layout_json,
            layout_dirty: false,
            deferred_surface: Vec::new(),
            timeline: timeline::TimelineState::default(),
            preview: preview::PreviewState::default(),
            library: library::LibraryState::default(),
            media_browser: library::LibraryState::media_browser(),
            settings_ui: settings_ui::SettingsUi::default(),
            transitions_ui: transitions_ui::TransitionsState::default(),
            curves: curves::CurvesState::default(),
            subtitles_ui: subtitles_ui::SubtitlesState::default(),
            planner: planner::PlannerState::default(),
            moodboard: moodboard_ui::MoodboardState::default(),
            history: history_ui::HistoryState::default(),
            autocut: autocut_ui::AutoCutState::default(),
            tracking: tracking_ui::TrackState::default(),
            retime: retime::RetimeUi::default(),
            export_ui: export_ui::ExportUi::default(),
            template_name: None,
            profile_name: None,
            fullscreen: false,
            selection: Vec::new(),
            sel_transitions: Vec::new(),
            playhead: 0.0,
            export: None,
            encoders: Vec::new(),
            toasts: Vec::new(),
            screenshot,
            started: Instant::now(),
            window_shown: false,
            reveal: Default::default(),
            first_frame_at: None,
            startup_frames: 0,
            screenshot_requested: false,
            close_confirmed: false,
            close_after_export: false,
            close_after_recording: false,
            was_playing: false,
            last_title: String::new(),
            palette,
            pending_frame: None,
            pending_actions: Vec::new(),
            mcp: None,
            mcp_port_running: 0,
            mcp_jobs: Vec::new(),
            quick_open: None, // ws:quick-export
            convert_jobs: Vec::new(),
            convert_dialog: None,
            compress: None,
            ytdlp_available: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            url_dialog: None,
            downloads: Vec::new(),
            references: Default::default(), // feat/reference-clips
            probes: Vec::new(),
            panes_shown: Vec::new(),
            panes_drawing: Vec::new(),
            loaded_fonts: 0,
            gl,
            gpu_name,
            gpu: None,
            gpu_export: std::sync::mpsc::channel(),
            gpu_tex: None,
            gpu_tex_ids: std::collections::HashMap::new(),
            effect_thumbs: Vec::new(),
            effect_thumbs_key: None,
            bg_tex: None,
            gpu_failed: false,
            gpu_prev: None,
            tools: tools::ToolsState::default(),
            nodes: nodes::NodesState::default(),
            mixer: mixer_ui::MixerState::default(),
            markers: markers_ui::MarkersState::default(),
            buses: BusGraph::new(),
            // takes roll the timeline by default, as they always did
            capture_ui: capture_ui::CaptureUi { from_playhead: true, ..Default::default() },
            frame_ui: frame_ui::FrameUi::default(),
            shader_ui: shader_ui::ShaderUi::default(),
            import_ui: import_ui::ImportUi::default(),
            paste_ui: paste_ui::PasteUi::default(),
            screen_rec: None,
            voice_rec: None,
            render_revealed: (false, false),
            screens: Default::default(),
            draw_rec: None,
            was_focused: true,
            attrs: None,
            clipboard: None,
            os_clipboard: None,
            // ---- ws:source-monitor ----
            source: None,
            source_live: None,
            source_tex: None,
            source_focus: false,
            source_pending: None,
            prerender: PreRender::new(),
            prerender_base: None,
            movie_stall: false,
            buffer_stall: false,
            play_gate: playgate::Gate::default(),
            run_script_path: None,
            proxy_job: None,
            proxy_map: std::collections::HashMap::new(),
            proxy_scan_at: None,
            canvas: (0, 0),
            audio_inputs: None,
            failed_panes: Vec::new(),
            alt_render: monitor::AltRenderState::default(),
            whatsnew_open: false,
            winpos_pending: None,
            radial: Default::default(),
            // ---- ws:forgiveness ----
            confirm_active: Vec::new(),
            pending_close: false,
            close_agreed: false,
            close_discard: false,
            close_committed: false,
            autosave: autosave::AutosaveState::default(),
            restore_backup_open: false,
            play_stop_at: None,
            scrub_last_t: 0.0,
            cmd_palette: palette::PaletteState::default(),
            cheat_sheet_open: false,
            // already-expired so `palette_ctl::tick`'s 1 Hz refresh runs on the very first frame instead
            // of leaving the Scripts menu/palette empty of scripts for a whole second after startup
            script_meta_cache: (
                Instant::now().checked_sub(Duration::from_secs(2)).unwrap_or_else(Instant::now),
                Vec::new(),
            ),
            hook_running: false,
            disabled_hooks: Vec::new(),
            last_fired_selection: frame::SelSig::default(),
            // ---- ws:layout-modes-onboarding ----
            onboarding: None,
            home_dismissed: false,
            // ---- ws:home-page ----
            home: Default::default(),
            // ---- ws:parity-formats ----
            formats: Default::default(),
            sel_sig: frame::SelSig::default(),
            // ---- ws:export-deliver ----
            export_queue: std::collections::VecDeque::new(),
            bake_jobs: Vec::new(),
            // ---- ws:inspector-gallery ----
            gallery_textures: Vec::new(),
            gallery: crate::ui::gallery::GalleryState::default(),
            page_kept: None,
            save_dialog: Default::default(),
            templates: Default::default(), // ws:animator-templates
            sound_playing: None,
            // ---- ws:media-library ----
            media_jobs: Vec::new(),
            offline_scan_at: None,
            // ---- ws:transcript-captions ----
            transcript: transcript_ctl::TranscriptState::default(),
            speech: speech_ctl::SpeechState::default(),
            // ---- ws:pro-monitor ----
            monitor: monitor::MonitorState::default(),
            // ---- ws:jobs-panel ----
            jobs: Default::default(),
            proxy_next: None,
            // ---- ws:pro-timeline ----
            find: crate::ui::find_ui::FindState::default(),
            // ---- ws:job-completion-hitches ----
            pending_recordings: Vec::new(),
            pending_timeline_imports: Vec::new(),
            // ---- ws:ui-kit ----
            uikit: Default::default(),
            // ---- ws:pages ----
            // ---- ws:timeline-surface ----
            // ---- ws:viewer-surface ----
            // ---- ws:library-surface ----
            // ---- ws:inspector-surface ----
            // ---- ws:side-panels ----
            // ---- ws:keys-actions ----
            // ---- ws:perf-baseline ----
            hud: Default::default(),
            perf: Default::default(), // ws:perf-window
            animator: Default::default(), // ws:animator
            beats: Default::default(), // ws:beat-aligner
            beats_run_undo: false,
            music: crate::ui::music_ui::MusicState::new(), // ws:music-burn
            path_armed: false,
            emulator: Default::default(), // ws:device-emulator
            emulator_tex: None,
            styles_ctx: Default::default(), // feat/styles-context
            styles_ctx_can_transcribe: false,
            script_editor: Default::default(), // feat/scripts-editor
            script_editor_run: false,
            inout_loop: None,
            auto_res: Default::default(),
            match_offer: None, // ws:project-color-fps
            footage: Default::default(), // ws:mixed-footage
            tabs: Default::default(), // ws:timeline-tabs
            #[cfg(target_os = "macos")]
            replaced: Default::default(),
            health: Default::default(), // ws:forum-preview
            group_sync: Default::default(), // ws:gap-group-sync
            plugins: Default::default(), // feat/plugins
            vr360: Default::default(), // ws:parity-360
            io: Default::default(), // ws:parity-io
            // ---- ws:pro-schema ----
            assistant: Default::default(),
            // ---- ws:play-decode-path ----
            // ---- ws:play-render-thread ----
            // ---- ws:play-source-monitor ----
            source_gpu_tex: None,
            // ---- ws:export-audio-tracks ----
            // ---- ws:export-encoders ----
            // ---- ws:export-pipeline ----
            // ---- ws:interchange ----
            // ---- ws:assistant-pane ----
            assistant_rt: Default::default(),
            // ---- ws:mcp-context ----
            mcp_ctx: Default::default(),
            // ---- ws:transcribe-islands ----
            // ---- ws:voice-input ----
            voice: Default::default(),
            // ---- ws:browser-layer ----
            browser: Default::default(),
            // ---- ws:docs-release ----
            // ---- ws:html-layer ----
            html: Default::default(),
            // ---- ws:shader-library ----
            shader_lib: Default::default(),
            // ---- ws:skills ----
            // ---- ws:online-library ----
            online: Default::default(),
            // ---- ws:forum-export ----
            export_fix: Default::default(),
        };
        if let Some(reason) = settings_bad {
            app.toast(format!("Settings file was corrupt (saved as settings.json.bad): {reason}"));
        }
        crate::perf::startup_mark("app: struct");
        app.detect_ytdlp(ctx);
        crate::perf::startup_mark("app: yt-dlp");
        app.refresh_presets();
        crate::perf::startup_mark("app: presets");
        app.player.set_project(&app.project);
        app.gallery = crate::ui::gallery::GalleryState::from_settings(&app.settings); // ws:gallery-audio
        // ws:forum-ui: the track-name column keeps the width it was dragged to
        if app.settings.timeline_header_w > 0.0 {
            let (lo, hi) = (timeline::HEADER_W, timeline::HEADER_MAX_W);
            app.timeline.header_w = app.settings.timeline_header_w.clamp(lo, hi);
        }
        crate::perf::startup_mark("app: built");
        app
    }

    // ---------------- helpers ----------------
    // toast()/toast_with_folder()/push_toast()/toast_undo() moved to feedback.rs (ws:forgiveness).

    fn push_undo(&mut self) {
        push_undo_json(&mut self.undo, &mut self.redo, self.project.clone());
    }

    // ws:source-monitor: `insert_at` (chain each asset's clips end to end) is now
    // `place_assets(.., DropMode::Place)` in edit_ops.rs - every former caller names its DropMode.

    /// Empty project + one media file: open it as the project (returns empty); otherwise import into the library.
    /// ponytail: that single file is still probed on this thread - it settles the project format, size
    /// and zoom before anything is drawn; give it a placeholder too if opening ever feels slow.
    fn open_or_import(&mut self, paths: &[PathBuf]) -> Vec<Id> {
        // a folder imports as a bin on its own; only the plain files can open as the project
        let paths = self.take_folders(paths);
        // a project file is opened, never imported as media (the probe would only say "invalid data")
        let (projects, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| {
            p.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(PROJECT_EXT))
        });
        if let Some(p) = projects.into_iter().next() {
            self.confirm_discard_then(move |app| app.open_project(&p));
        }
        // ---- ws:media-library ----: a frame of a numbered still run bakes as one clip instead
        let paths = media_sync::intercept_sequences(self, &paths);
        // ---- ws:parity-formats ----: an .svg is drawn to a PNG first (in the background)
        let paths = formats_ctl::intercept(self, &paths);
        // (a project with a linked bin is not empty: opening the file as the project would drop the bin)
        // (ws:timeline-tabs: the whole project - an empty sequence tab must not be replaced by the file)
        if self.project.is_blank() && self.project.linked_bins.is_empty() && paths.len() == 1 {
            self.open_media(&paths[0]);
            return Vec::new();
        }
        self.import_files(&paths)
    }

    /// After any project mutation.
    fn after_edit(&mut self) {
        self.dirty = true;
        #[cfg(target_os = "macos")]
        replaced_ctl::keep(self);
        if self.settings.auto_close_gaps {
            crate::ui::timeline::close_all_gaps(&mut self.project);
        }
        self.project.refresh_spans(); // ws:animator: the transitions under a span follow the edit
        let p = &self.project;
        self.selection.retain(|id| p.clip(*id).is_some());
        recovery::note_new_effects(&self.project); // forum-crash: a crash in a new effect names it
        self.player.set_project(&self.project);
        audio_only::edited(&self.project); // ws:preview-audio-only: the mix is analysed / baked again
        if self.settings.movie_mode {
            // drop only what the edit can have changed (the edited clips' old and new spans); a change that
            // could touch any frame (format, a track reorder...) or no earlier render still clears it all
            let spans = self.prerender_base.as_ref().and_then(|b| crate::playback::video_dirty_spans(b, &self.project));
            let end = self.project.duration();
            let App { prerender, .. } = self;
            match spans {
                Some(spans) => spans.into_iter().for_each(|(a, b)| {
                    guarded(|| prerender.invalidate(a, b));
                }),
                None => {
                    guarded(|| prerender.invalidate(0.0, end));
                }
            }
            self.prerender_base = Some(self.project.clone());
            self.request_prerender();
        }
    }

    fn set_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.probes.clear(); // import probes belong to the project that started them
        // ---- ws:home-page ---- a project replaced ends Home; this window's lock on the old one goes
        self.home.open = false;
        home_ctl::release_lock(self.project_path.as_deref(), path.as_deref());
        self.project = project;
        self.project_path = path;
        crate::crashguard::set_project(self.project_path.as_deref()); // forum-crash: reopened after a crash
        assistant_ctl::project_changed(self, self.project_path.clone().as_deref());
        self.dirty = false;
        self.saved = Some(self.project.to_json());
        self.prerender_base = None; // a new project: Movie Mode renders it from scratch
        self.undo.clear();
        self.redo.clear();
        // ws:mcp-context: the group's snapshot and the comment watermark belong to the old project
        self.mcp_ctx.group = None;
        self.mcp_ctx.seen = None;
        self.selection.clear();
        timeline_tabs::project_changed(self); // ws:timeline-tabs
        // the old project's Source clip and library picks point at assets that no longer exist
        self.close_source();
        let lib = &mut self.library;
        (lib.selected, lib.sel_seq, lib.seen_selected) = (None, None, None);
        lib.sel_ids.clear();
        lib.sel_seqs.clear();
        // a file name typed for the old project's export would write over that export
        (self.export_ui.out_name, self.export_ui.out_name_auto) = Default::default();
        self.playhead = 0.0;
        self.player.pause();
        // ws:browser-layer: zoom details are per project (and old builds' picture clips go)
        browser_ctl::project_loaded(self);
        self.player.set_project(&self.project);
        audio_only::edited(&self.project);
        self.player.seek(0.0);
        self.timeline.zoom_to_fit(self.project.view_len(), self.timeline.lanes_rect.width().max(800.0));
    }

    #[cfg(target_os = "macos")] // (the unsaved mark is the dot in the close button; the app is named beside it)
    fn title(&self) -> String {
        let file = self.project_path.as_ref().and_then(|p| p.file_name());
        file.map_or_else(|| self.project.name.clone(), |n| n.to_string_lossy().into_owned())
    }

    #[cfg(windows)]
    fn title(&self) -> String {
        let name = self
            .project_path
            .as_ref()
            .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
            .unwrap_or_else(|| self.project.name.clone());
        let app = if cfg!(debug_assertions) { "Simple Editor (Dev)" } else { "Simple Editor" };
        format!("{}{} - {app}", if self.dirty { "*" } else { "" }, name)
    }

    fn seek(&mut self, t: f64) {
        self.playhead = t.clamp(0.0, self.project.duration().max(0.0));
        self.player.seek(self.playhead);
        self.play_gate.on_seek();
        // an explicit seek always brings the playhead back into view (a user pan only suspends the
        // follow while playing)
        self.timeline.follow_playhead(self.playhead);
    }

    fn backend(&self) -> Backend {
        Backend::parse(&self.settings.decoder)
    }

    fn timeline_is_empty(&self) -> bool {
        timeline_is_empty(&self.project)
    }

    /// The project with any open sequence closed - exports always render the MAIN timeline.
    /// A delivered export (the Export window, its queue, Quick Export, `export.video`): the Export
    /// settings' "Burn in captions" and "Burn in social guide" applied to the clone and the options.
    /// Overwrite Original and bakes never call this.
    fn deliver(&self, project: &mut Project, opts: &mut crate::engine::export::ExportOptions, captions: Option<bool>, guide: Option<bool>) {
        if let Some(b) = captions.or(self.settings.export_captions) {
            project.show_subtitles = b;
        }
        if guide.unwrap_or(self.settings.export_guide) {
            opts.overlay = crate::ui::social::raster::export_overlay(&self.settings, project, opts.range);
        }
    }

    fn export_project(&self) -> Project {
        let mut p = self.project.clone();
        if p.editing.is_some() {
            p.close_sequence();
        }
        p
    }

    // ---------------- file operations ----------------

    /// Import media files into the library. Probing spawns ffprobe per file (~100 ms), so each path
    /// lands as a placeholder asset now and `poll_probes` folds in the real metadata a few frames
    /// later - dropping ten files costs this thread nothing. Returns the asset ids.
    /// ponytail: an MCP `media.import` reply therefore quotes duration 0 until the probe lands;
    /// blocking the tool call on it is the fix if an agent ever needs the number in the same reply.
    fn import_files(&mut self, paths: &[PathBuf]) -> Vec<Id> {
        // a folder is a bin import of its own (async, so its assets are not in the returned ids)
        let paths = self.take_folders(paths);
        // a project file is opened, never imported as media (the probe would only say "invalid data")
        let (projects, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| {
            p.extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(PROJECT_EXT))
        });
        if let Some(p) = projects.into_iter().next() {
            self.confirm_discard_then(move |app| app.open_project(&p));
        }
        // ---- ws:media-library ----: every import path (Ctrl+I, drops, MCP media.import) funnels
        // through here, so this one gate covers them all - see media_sync::intercept_sequences
        let paths = media_sync::intercept_sequences(self, &paths);
        // ---- ws:parity-formats ----: an .svg is drawn to a PNG first (in the background)
        let paths = formats_ctl::intercept(self, &paths);
        let mut ids = Vec::new();
        let mut fresh: Vec<(Id, String)> = Vec::new();
        let mut added = false;
        for path in &paths {
            let p = path.to_string_lossy().into_owned();
            // a re-import of a file already in the library must not re-probe it: adopting the result
            // would rebuild clips the user has since trimmed
            if let Some(a) = self.project.asset_by_path(&p) {
                ids.push(a.id);
                continue;
            }
            if fresh.is_empty() && !added {
                self.push_undo();
            }
            let id = self.project.add_asset(crate::engine::import::placeholder(&p));
            ids.push(id);
            added = true;
            // ---- ws:gallery-stock ---- a stock file carries its credit; one still downloading (a Stock card
            // dropped on the timeline) is probed when it lands
            stock_ctl::stamp_path(&mut self.project, id, &p);
            if stock_ctl::defer(id, &p) {
                continue;
            }
            fresh.push((id, p));
        }
        if added && fresh.is_empty() {
            self.after_edit();
        }
        if !fresh.is_empty() {
            self.probes.push(crate::engine::import::probe_async(fresh, self.backend()));
            self.after_edit();
        }
        ids
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let _s = crate::perf::span("ui_frame");
        if self.startup_frames < 4 {
            self.startup_frames += 1;
            crate::perf::startup_mark(&format!("update {} start", self.startup_frames));
        }
        let perf_t0 = Instant::now(); // ws:perf-baseline: the HUD's UI frame time
        crate::perf::frame_trace_start(_frame.info().cpu_usage); // ws:page-switch-freeze
        // shown cloaked, maximised when it should be, and revealed once a frame at its final size is
        // on screen (`winpos::Reveal`): no white flash, no jump
        let just = self.reveal.step(ctx, _frame, !crate::winpos::background());
        crate::ui::titlebar::set_palette(ctx, self.palette);
        crate::ui::titlebar::corners(ctx, _frame);
        if !self.window_shown {
            self.window_shown = true;
            warm_probes(ctx); // ws:page-switch-freeze
            boot::run(self); // ws:forgiveness: offers crash recovery, if any
            self.recover_recordings(); // screen recordings a crash or power cut left unfinished
        }
        if just {
            if boot::bench_armed() {
                ctx.request_repaint(); // the next update follows the first present
            }
        } else if self.reveal.revealed() {
            boot::bench_first_frame(ctx);
            crate::crashguard::graphics_ready(); // forum-crash: the first frame is on screen
        }
        if self.pending_close && !ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.palette = theme::palette_with(ctx, &self.settings.palette);
        let cozy_look = self.settings.ui_look != "sharp";
        self.palette.rounding = if cozy_look { 6.0 } else { 2.0 };
        self.palette.clip_rounding = if cozy_look { 5.0 } else { 0.0 };
        if !self.settings.bg_image.is_empty() && self.settings.panel_opacity < 255 {
            let a = self.settings.panel_opacity;
            let al = |c: egui::Color32| egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
            self.palette.bg = al(self.palette.bg);
            self.palette.panel = al(self.palette.panel);
            self.palette.header = al(self.palette.header);
        }
        if self.fonts.is_empty() {
            if let Ok(t) = self.text.try_lock() {
                if t.is_loaded() {
                    self.fonts = t.families().to_vec();
                }
            }
        }
        confirm::keys(self, ctx); // before anything else reads Esc and Enter
        // ---- ws:registries-schema-hooks ----
        // A future workstream's per-frame hook (autosave tick, playback tick, ...) is a FRAME_HOOKS
        // entry instead of a line added here. Nothing is registered yet.
        for f in FRAME_HOOKS {
            f(self, ctx);
        }
        crate::perf::frame_trace("@hooks", perf_t0); // ws:page-switch-freeze: SE_FRAME_TRACE marks
        // ---- ws:ui-kit ----: this frame's ui::menu snapshot, last frame's menu clicks, ui.screenshot images
        tools_uikit::frame(self, ctx);
        crate::ui::age_focus_new_text();
        self.poll_panels();
        self.poll_probes(ctx);
        // ---- ws:job-completion-hitches ----
        self.poll_recordings(ctx);
        self.poll_timeline_imports(ctx);
        self.build_effect_thumbnails(ctx);
        if self.serve_gpu_exports() || self.export.is_some() {
            // a GPU export needs this thread to keep coming back to serve its frames
            ctx.request_repaint();
        }
        // carry last frame's drawn panes into this frame; a Source monitor that went off screen gives
        // transport focus back to the timeline (a click in it takes it again)
        let (source_was, preview_was) = (self.pane_drawn(Pane::Source), self.pane_drawn(Pane::Preview));
        std::mem::swap(&mut self.panes_shown, &mut self.panes_drawing);
        self.panes_drawing.clear();
        if source_was && !self.pane_drawn(Pane::Source) {
            self.source_focus = false;
        }
        // Source and Preview as tabs of one group: the monitor a tab switch hid stops playing (both on
        // screen at once, both may play)
        let front = self.layout.stacked_front(Pane::Source, Pane::Preview);
        let now = (self.pane_drawn(Pane::Source), self.pane_drawn(Pane::Preview));
        match source_pane::hidden_by_switch((source_was, preview_was), now, front) {
            Some(Pane::Source) => {
                if let Some(s) = self.source.as_mut() {
                    s.player.pause();
                }
            }
            Some(_) => self.player.pause(),
            None => {}
        }
        // the tracking job runs whether or not its pane is on screen
        self.tracking.poll(ctx);

        self.poll_close(ctx, crate::winpos::quiet());
        // the window really closes this frame: answer held / parked MCP calls instead of letting them time out
        if self.close_confirmed && ctx.input(|i| i.viewport().close_requested()) {
            if Settings::save_pending() {
                self.settings.save(); // ws:page-switch-freeze: a page switch's save_async may not have landed
            }
            assistant_ctl::deny_held(self, "the app closed");
            tools_context::end_waits(self, "the app closed");
            crate::crashguard::clean_exit(); // forum-crash: a normal close is never reported as a crash
            #[cfg(target_os = "macos")]
            crate::mac::app::answer_quit(true);
        }

        // live links (paths / expressions) re-bake when their inputs changed; a hash check otherwise
        self.project.refresh_links();
        // playback clock (one extra read after it stops, so the playhead lands on the final time)
        let playing = self.player.is_playing();
        if playing || self.was_playing {
            self.playhead = self.player.time();
            self.timeline.ensure_visible(self.playhead);
            // a numeric field left focused before play would see its bound value move every frame and
            // report changed(), silently recording keyframes at the moving playhead - drop focus once
            // when playback starts (not every frame, so text can still be typed mid-playback)
            if playing && !self.was_playing {
                ctx.memory_mut(|m| m.stop_text_input());
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        // a Draw take runs until the video stops or the tool is put away - not one stroke at a time
        if self.draw_rec.is_some() && (self.tools.tool != Tool::Draw || (self.was_playing && !playing)) {
            self.tools.recording = false;
            self.toggle_draw_recording(false);
        }
        self.was_playing = playing;
        // GPU on: the player hands over decoded layers and we render them here (this thread owns GL);
        // GPU off / unavailable: the render thread already composited the frame on the CPU.
        self.sync_gpu();
        // leave the layers in place until the preview pane has reported its size (first frame), so the
        // very first decode is not thrown away
        // ws:preview-audio-only: playback publishes no picture layers; nothing is composited (the Preview
        // paints the mix's visualizer instead)
        let audio_only = self.project.audio_only_preview;
        if audio_only {
            let _ = self.player.take_layers();
            self.gpu_tex = None;
            self.pending_frame = None;
        } else if self.canvas.0 > 0 && self.canvas.1 > 0 {
            if let Some(layers) = self.player.take_layers() {
                let (w, h) = self.canvas;
                let t = self.player.time();
                // zero copy: render into a GL texture and let egui paint it directly. Only when nothing
                // else needs the pixels on the CPU (movie mode reads from its own cache).
                if let Some(tex) = self.gpu_preview_texture(&layers, t, w, h, _frame) {
                    self.gpu_tex = Some(tex);
                    self.pending_frame = None;
                } else if let Some(f) = self.gpu_frame(&layers, t, w, h) {
                    self.pending_frame = Some(f);
                }
            }
        }
        self.source_gpu_render(_frame); // ws:play-source-monitor: needs `eframe::Frame`, which FRAME_HOOKS lack
        if let Some(f) = self.player.take_frame().filter(|_| !audio_only) {
            self.pending_frame = Some(f);
        }
        // (a frame still missing a layer that is being opened is not the first picture: `--screenshot` waits)
        if (self.pending_frame.is_some() || audio_only) && self.first_frame_at.is_none() && !self.player.is_partial() {
            self.first_frame_at = Some(Instant::now());
            #[cfg(debug_assertions)]
            eprintln!("first frame after {} ms", self.started.elapsed().as_millis());
        }
        // movie mode: keep rendering the requested range in small slices and show what is ready
        if self.settings.movie_mode {
            let t = self.playhead;
            let gpu_tx = self.gpu.is_some().then(|| self.gpu_export.0.clone());
            // ws:zones-markers: the player's copy (effect zones + browser zoom details drawn in), not the raw project
            let view = self.player.project();
            let (prerender, project) = (&mut self.prerender, &*view);
            match guarded(|| (prerender.tick(project, 4.0, gpu_tx), prerender.frame(project, t))) {
                Some((busy, ready)) => {
                    // movie mode plays every frame at the project rate: rather than let the wall clock
                    // run past a second that is not rendered yet, hold it and resume when it lands.
                    match ready {
                        Some(f) => {
                            self.pending_frame = Some(f);
                            if self.movie_stall {
                                self.movie_stall = false;
                                self.player.play();
                            }
                        }
                        None if self.player.is_playing() => {
                            self.movie_stall = true;
                            self.player.pause();
                        }
                        None => {}
                    }
                    if busy || self.movie_stall {
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                }
                None => {
                    self.settings.movie_mode = false;
                    self.toast("Pre-render is not available in this build");
                }
            }
        }
        // buffering: the render thread fell behind decode - hold the clock (the audio ring flushes
        // with the pause) and show a spinner until the read-ahead refills, instead of letting audio
        // play on over a frozen frame. Same shape as the movie-mode stall above.
        if self.player.is_buffering() {
            if !self.buffer_stall && self.player.is_playing() {
                self.buffer_stall = true;
                self.player.pause();
            }
            ctx.request_repaint_after(Duration::from_millis(50)); // keep polling for the refill
        } else if self.buffer_stall {
            self.buffer_stall = false;
            self.player.play();
        }
        // record-on-blur: start when the editor loses focus, stop (and import) when it comes back
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.settings.capture_on_blur && self.layout.is_visible(Pane::ScreenRecording) {
            if self.was_focused && !focused && self.screen_rec.is_none() {
                let opts = self.blur_capture_options();
                self.start_screen_capture(opts);
            } else if !self.was_focused && focused && self.screen_rec.is_some() {
                self.stop_screen_capture();
            }
        }
        self.was_focused = focused;
        self.poll_voiceover();
        if self.screen_rec.is_some() || self.voice_rec.is_some() {
            let c = self.screen_rec.as_ref().map(|(c, _)| c).or(self.voice_rec.as_ref().map(|(c, _, _)| c));
            self.capture_ui.elapsed = c.and_then(|c| guarded(|| c.elapsed())).unwrap_or(0.0);
            // ws:panels-multiscreen: the Voiceover pane's meter reads the take's tail, 10 times a second
            let level = self.voice_rec.as_ref().and_then(|(_, out, _)| crate::ui::voiceover_ui::wav_tail_peak(out));
            self.capture_ui.level = level.unwrap_or(0.0);
            ctx.request_repaint_after(Duration::from_millis(if self.voice_rec.is_some() { 100 } else { 250 }));
        }
        // fix/screen-record: the preview grabber and the meter taps run only while the pane is on screen
        if !self.pane_drawn(Pane::ScreenRecording) {
            self.capture_ui.sleep();
        }
        // feat/recorder-2: the Stop pill / the stop hotkey (they restored the windows themselves)
        if self.capture_ui.ctx.is_none() {
            self.capture_ui.ctx = Some(ctx.clone());
        }
        if self.capture_ui.pill.as_ref().is_some_and(|p| p.stop_requested()) {
            self.stop_screen_capture();
        }
        self.capture_ui.finishing = self.pending_recordings.iter().any(|r| r.done.is_some() && r.at.is_none());
        let finishing = self.capture_ui.finishing || self.pending_recordings.iter().any(|r| r.done.is_some());
        if self.close_after_recording && self.screen_rec.is_none() && !finishing {
            self.close_after_recording = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.close_after_recording {
            self.animate_until(ctx, Instant::now() + Duration::from_millis(100));
        }

        // export progress
        if let Some((prog, _)) = &self.export {
            if prog.is_done() {
                self.finish_export();
                if std::mem::take(&mut self.close_after_export) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }

        if let Some(p) = self.run_script_path.take() {
            self.run_script(&p);
        }
        self.sync_proxies();
        // MCP server + queued tool calls (executed here, on the UI thread, against the live project)
        self.sync_mcp(ctx);
        self.poll_mcp(ctx);

        self.handle_drops(ctx);

        // the planner's timer ticks HERE, every frame, so a countdown keeps counting, banks time onto
        // its linked task, and notifies even while the Timer tab is hidden behind a sibling tab
        {
            let (banked, finished) = planner::tick(&mut self.planner, &mut self.project);
            if banked {
                // mark unsaved without the cost of a full after_edit() (undo entry, player refresh)
                self.dirty = true;
            }
            if finished {
                self.toast("Timer finished - time to stop");
            }
            if self.planner.timer.running {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        // cleared so a frame where the Moodboard tab isn't the one actually drawn (a sibling tab in its
        // group is active instead) can't have next frame's handle_drops match a stale rect from the last
        // time it *was* drawn - `moodboard_ui::show` sets this back whenever it actually runs
        self.moodboard.content_rect = egui::Rect::NOTHING;
        self.screenshot_tick(ctx);

        // hotkeys
        // the tool strip claims its tool keys (V/T/D/G/C/R, Shift+M, Shift+S) before the action table
        // is polled, so a rebound action can never shadow a tool
        if let Some(t) = tools::handle_hotkeys(ctx, &self.hotkeys, &mut self.tools) {
            self.tools.tool = t;
        }
        let mut actions = self.hotkeys.poll(ctx);
        let redo = egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::Y);
        if !crate::ui::keyboard(ctx).keeps(&redo) && ctx.input_mut(|i| i.consume_shortcut(&redo)) {
            actions.push(Action::Redo);
        }
        // ---- ws:simplicity (change 111): hold Alt alone for the radial menu ----
        // (not over the Home page or a question: nothing in it applies there; nor while a new shortcut is being pressed)
        let on = self.settings.radial_menu && !home_ctl::showing(self) && !confirm::pauses_keys(&self.confirm_active) && self.onboarding.is_none() && self.settings_ui.rebinding.is_none();
        let nav = crate::ui::radial::Info { pal: &self.palette, pages: &self.settings.pages, page: &self.settings.page, keys: &self.hotkeys };
        if let Some(a) = crate::ui::radial::tick(ctx, &mut self.radial, &nav, on) {
            actions.push(a);
        }
        if self.fullscreen && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            actions.push(Action::Fullscreen);
        }

        let title = self.title();
        if title != self.last_title {
            self.last_title = title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }

        crate::perf::frame_trace("@pre-layout", perf_t0);
        // ---- layout ----
        if self.fullscreen {
            // same pane as the docked preview (it reads self.fullscreen) - no second copy to drift
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                .show(ctx, |ui| self.draw_pane(ui, Pane::Preview));
        } else {
            // ---- ws:simplicity: the Aero desktop behind every panel ----
            crate::theme::aero_wallpaper(ctx);
            let aero = crate::theme::aero();
            let bar = crate::ui::titlebar::bar_frame;
            let frame = bar(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin { left: 8, ..Default::default() }));
            egui::TopBottomPanel::top("menu").frame(frame).exact_height(crate::ui::titlebar::BUTTON.y).show(ctx, |ui| {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    actions.extend(self.menu_bar(ui));
                });
            });
            // ---- ws:simplicity (change 51): the status line along the bottom ----
            if self.settings.status_bar && !home_ctl::showing(self) {
                let sb = bar(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(8, 0)));
                egui::TopBottomPanel::bottom("status_bar").frame(sb).exact_height(crate::ui::status_bar::HEIGHT).show(ctx, |ui| {
                    let info = crate::ui::status_bar::Info {
                        project: &self.project,
                        selection: &self.selection,
                        transitions: self.sel_transitions.len(),
                        gap: self.timeline.gap_sel,
                        tool: self.tools.tool,
                        snap: self.settings.snap,
                        playing: self.player.is_playing(),
                        navigator: self.settings.radial_menu,
                    };
                    let (acts, to_select) = crate::ui::status_bar::show(ui, &info);
                    actions.extend(acts);
                    if to_select {
                        actions.push(Action::ToolSelect);
                    }
                });
            }
            self.ensure_bg_texture(ctx);
            let tab_bar = (self.bg_tex.is_some() && self.settings.panel_opacity < 255).then_some(self.palette.header);
            // in Aero the panes float on the wallpaper: no panel fill between them
            let central = if aero { egui::CentralPanel::default().frame(egui::Frame::central_panel(&ctx.style()).fill(egui::Color32::TRANSPARENT)) } else { egui::CentralPanel::default() };
            central.show(ctx, |ui| {
                if let Some((_, _, tex)) = &self.bg_tex {
                    let r = ui.max_rect();
                    ui.painter().image(
                        tex.id(),
                        r,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    let t = self.settings.bg_tint;
                    ui.painter().rect_filled(r, 0.0, egui::Color32::from_rgba_unmultiplied(t[0], t[1], t[2], t[3]));
                }
                // ---- ws:home-page ---- the Home page takes the panes' place while it shows
                if home_ctl::draw(self, ui) {
                    return;
                }
                let mut l = std::mem::replace(&mut self.layout, Layout::new(egui_tiles::Tree::empty("layout")));
                // cloned: the draw closure needs self mutably while the tab renderer reads the icons
                let icons = self.settings.icon_overrides.clone();
                let chrome = layout::Chrome {
                    icons: &icons,
                    tab_bar,
                    cozy: self.settings.ui_look != "sharp",
                    // ---- ws:pages ----
                    editing: self.project.editing.and_then(|id| self.project.sequence(id)).map(|s| s.name.clone()),
                    // ---- ws:timeline-tabs ----
                    timelines: (self.project.timeline_tabs().into_iter())
                        .map(|t| (timeline_tabs::tab_name(&self.project, t), t.is_some(), t == self.project.editing))
                        .collect(),
                    locked: self.settings.panels_locked,
                    // ---- ws:panels-multiscreen ----
                    monitors: self.screens.monitors.len().clamp(1, 3) as u8,
                };
                // ---- ws:layout-modes-onboarding ----
                // Both closures need `self` (draw: mutably; on_viewport: the hotkey table, then
                // pending_actions), and layout::show calls them strictly one after the other - never
                // nested - so a RefCell hands the borrow back and forth at runtime, the same shape
                // `App::fire_hook` already uses for its tool-call closure.
                let cell = std::cell::RefCell::new(&mut *self);
                let shown = layout::show(
                    ctx,
                    ui,
                    &mut l,
                    &chrome,
                    &mut |ui, pane| cell.borrow_mut().draw_pane(ui, pane),
                    // ---- ws:registries-schema-hooks ----
                    // filled by ws:layout-modes-onboarding: poll the action table on the popped
                    // viewport's own ctx, so Space/J/K/L work in a torn-off Preview (each viewport
                    // has its own input state, so nothing double-fires with the root poll above)
                    &mut |vctx| {
                        if confirm::pauses_keys(&cell.borrow().confirm_active) {
                            return;
                        }
                        let acts = layout_ctl::poll_popout(&cell.borrow().hotkeys, vctx);
                        cell.borrow_mut().pending_actions.extend(acts);
                    },
                );
                self.layout = l;
                crate::perf::frame_trace("@layout", perf_t0);
                self.layout_dirty |= shown.changed;
                // ---- ws:panels-multiscreen ----
                if let Some(p) = shown.drag_out {
                    screens_ctl::drop_outside(self, p, ctx.pixels_per_point());
                }
                for pane in std::mem::take(&mut self.deferred_surface) {
                    if pane == Pane::Source {
                        self.surface_source();
                    } else if pane == Pane::Preview {
                        self.layout_dirty |= layout_ctl::show_over(&mut self.layout, Pane::Preview, Pane::Source);
                    } else {
                        self.surface(pane);
                    }
                }
                if shown.moved {
                    push_undo_json(&mut self.undo, &mut self.redo, LAYOUT_STEP.to_owned());
                }
                self.pending_actions.extend(shown.actions);
                timeline_tabs::apply(self, shown.tabs); // ws:timeline-tabs
                if !shown.set_icon.is_empty() {
                    for (pane, pick) in shown.set_icon {
                        let key = format!("pane.{}", pane.title());
                        match pick {
                            Some(name) => drop(self.settings.icon_overrides.insert(key, name)),
                            None => drop(self.settings.icon_overrides.remove(&key)),
                        }
                    }
                    self.settings.save();
                }
            });
            // undecorated: the edges resize (last, so the resize cursor wins over the panes')
            if !ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
                crate::ui::titlebar::resize_edges(ctx, ctx.content_rect());
            }
        }

        // clipboard and Delete last: the curve and node editors claim those while the pointer is over
        // them, and only what they leave behind should reach the timeline
        // Backspace (Lift) is swallowed over the panes that own Delete, so it never reaches the clips there
        let bksp = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Backspace);
        if !crate::ui::typing(ctx) && !Self::backspace_is_delete(self.layout.hovered) {
            ctx.input_mut(|i| crate::hotkeys::consume_exact(i, &bksp));
        }
        actions.extend(self.hotkeys.poll_late(ctx));
        // ---- ws:assistant-chat ---- over the Assistant, Ctrl+C / Ctrl+X are about its text, never the clips
        if self.layout.hovered == Some(Pane::Assistant) {
            actions.retain(|a| !matches!(a, Action::CopyClips | Action::CutClips));
        }
        if let Some(text) = self.os_clipboard.take() {
            ctx.copy_text(text);
        }
        actions.append(&mut self.pending_actions);
        for a in actions {
            if a == Action::Fullscreen {
                // the viewport command needs the ctx; keep act() ctx-free
                self.act(a);
                crate::ui::titlebar::set_fullscreen(ctx, self.fullscreen);
            } else {
                self.act(a);
            }
        }

        crate::perf::frame_trace("@acts", perf_t0);
        // also in fullscreen: an export's progress + Cancel must not disappear behind it
        self.windows(ctx);
        crate::perf::frame_trace("@windows", perf_t0);

        // persist the layout when it changed, debounced to the end of drag gestures
        if self.layout_dirty && !ctx.input(|i| i.pointer.any_down()) {
            let json = self.layout.to_json();
            if json != self.layout_json {
                self.layout_json = json.clone();
                self.settings.layout = json;
                self.settings.save();
            }
            self.layout_dirty = false;
        }

        // toasts: drawn by feedback::draw, a WINDOW_DRAWER (ws:forgiveness) - this used to be an inline
        // block here; see windows() -> WINDOW_DRAWERS.
        let hits = self.player.cache_hits(); // ws:perf-baseline
        crate::perf::frame_trace_end(perf_t0, &self.settings.page); // ws:page-switch-freeze
        self.hud.end_frame(perf_t0, self.gpu.as_mut(), hits);
    }

    // ---- ws:ui-kit ----
    /// `ui.input`: one queued synthetic step per frame (see tools_uikit.rs).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        tools_uikit::input_hook(self, ctx, raw_input);
    }
}

// =====================================================================================
// ---- ws:registries-schema-hooks ----
// The five append-only dispatch registries every later workstream plugs into: a `// ---- ws:<name>
// ----` marker line per workstream (wave-then-name order), so a PR that fills its own line never
// shares a hunk with another workstream's. See the "Shared-registry protocol" section of
// plans/ui-overhaul/README.md. Only TOOL_TABLES carries real content this wave (the existing tool
// groups, flattened for `mcp::tools::all()`); the other four start empty - nothing to migrate yet,
// since `act()`/`draw_pane_inner()`/`windows()`/`update()` keep every existing arm unchanged and only
// gained a small prelude loop (or, for `draw_pane_inner`, a trailing catch-all) that tries the
// registry first.
pub(crate) const TOOL_TABLES: &[&[mcp::tools::ToolDef]] = &[
    tools_timeline::TOOLS,
    tools_media::TOOLS,
    tools_clip::TOOLS,
    tools_playback::TOOLS,
    tools_subtitles::TOOLS,
    tools_ui::TOOLS,
    // ---- ws:registries-schema-hooks ----
    whatsnew::TOOLS,
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    tools_audio::TOOLS,
    // ---- ws:audio-dsp-automation ----
    tools_mixer::TOOLS,
    // ---- ws:color-engine ----
    tools_color::TOOLS,
    // ---- ws:command-palette ----
    tools_commands::TOOLS,
    // ---- ws:forgiveness ----
    tools_project::TOOLS,
    // ---- ws:player-rate-loop ----
    // already registered above (tools_playback::TOOLS predates the marker system; wave-0a wired it in
    // directly) - this workstream appends new rows into that same const, not a second registration.
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    tools_trim::TOOLS,
    // ---- ws:canvas-handles-monitor ----
    tools_preview::TOOLS,
    // ---- ws:export-deliver ----
    tools_export::TOOLS,
    // ---- ws:inspector-gallery ----
    tools_gallery::TOOLS,
    // ---- ws:layout-modes-onboarding ----
    tools_layout::TOOLS,
    // ---- ws:media-library ----
    // already registered above (tools_media::TOOLS predates the marker system; wave-0a wired it in
    // directly) - this workstream appends its rows into that same const, not a second registration.
    // ---- ws:source-monitor ----
    tools_source::TOOLS,
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    tools_transcript::TOOLS,
    // ---- ws:pro-monitor ----
    tools_monitor::TOOLS,
    // ---- ws:pro-timeline ----
    tools_timeline_pro::TOOLS,
    // ---- ws:text-titles ----
    tools_titles::TOOLS,
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    tools_jobs::TOOLS,
    // ---- ws:ui-kit ----
    tools_uikit::TOOLS,
    // ---- ws:pages ----
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:color-page ----
    color_page::TOOLS,
    // ---- ws:keyframe-blocks ----
    tools_keyblocks::TOOLS,
    // ---- ws:perf-baseline ----
    // ---- ws:pro-schema ----
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    tools_interchange::TOOLS,
    // ---- ws:assistant-pane ----
    assistant_ctl::TOOLS,
    // ---- ws:mcp-permissions ----
    assistant_ctl::PERM_TOOLS,
    // ---- ws:mcp-context ----
    tools_context::TOOLS,
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    voice_ctl::TOOLS,
    recorder_pane::TOOLS, // fix/screen-record: capture.screen
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    tools_html::TOOLS,
    // ---- ws:thread-viewers ----
    tools_thread::TOOLS,
    // ---- ws:shader-library ----
    tools_shader::TOOLS,
    // ---- ws:skills ----
    tools_skills::TOOLS,
    // ---- ws:online-library ----
    tools_library::TOOLS,
    // ---- ws:browser-layer ----
    browser_ctl::TOOLS,
    // ---- ws:social-guides ----
    tools_social::TOOLS,
    // ---- ws:ai-enhancer ----
    enhance_ctl::TOOLS,
    // ---- ws:addon-deepfilternet ----
    denoise_ctl::TOOLS,
    // ---- ws:addon-demucs ----
    stems_ctl::TOOLS,
    // ---- ws:visualizer-helper ----
    vizhelp_ctl::TOOLS,
    // ---- ws:addon-sam2 ----
    object_mask_ctl::TOOLS,
    // ---- ws:addon-bg-removal ----
    bgremove_ctl::TOOLS,
    // ---- ws:addon-voice ----
    speech_ctl::TOOLS,
    // ---- ws:perf-window ----
    perf_ctl::TOOLS,
    // ---- ws:quick-export ----
    quick_export::TOOLS,
    // ---- ws:animator ----
    animator_ctl::TOOLS,
    tools_animate_bulk::TOOLS,
    // ---- ws:panels-multiscreen ----
    screens_ctl::TOOLS,
    // ---- ws:animator-templates ----
    template_ctl::TOOLS,
    // ---- ws:beat-aligner ----
    beats_ctl::TOOLS,
    // ---- ws:music-burn ----
    music_ctl::TOOLS,
    // ---- ws:device-emulator ----
    emulator_ctl::TOOLS,
    // ---- ws:preview-audio-only ----
    audio_only::TOOLS,
    // ---- ws:time-remap ----
    tools_timeremap::TOOLS,
    // ---- ws:timeline-tabs ----
    timeline_tabs::TOOLS,
    // ---- ws:assistant-luau ----
    media_api::TOOLS,
    // ---- ws:home-page ----
    home_ctl::TOOLS,
    script_ctl::TOOLS,
    // ---- ws:forum-export ----
    export_fix::TOOLS,
    // ---- ws:forum-preview ----
    health_ctl::TOOLS,
    // ---- ws:forum-ui ----
    tools_findability::TOOLS,
    // ---- ws:gap-group-sync ----
    group_sync::TOOLS,
    // ---- ws:zones-markers ----
    tools_zones::TOOLS,
    styles_ctl::TOOLS, // feat/styles-context
    // ---- ws:gallery-stock ----
    stock_ctl::TOOLS,
    // ---- feat/reference-clips ----
    reference_ctl::TOOLS,
    // ---- feat/scripts-editor ----
    scripts_ctl::TOOLS,
    // ---- feat/plugins ----
    plugins_ctl::TOOLS,
    // ---- feat-retro-2000s-pack ----
    retro_ctl::TOOLS,
    // ---- ws:parity-audio ----
    tools_audio_parity::TOOLS,
    // ---- ws:parity-formats ----
    formats_ctl::TOOLS,
    // ---- ws:parity-360 ----
    vr360_ctl::TOOLS,
    // ---- ws:parity-io ----
    io_ctl::TOOLS,
];

pub(crate) const ACT_HANDLERS: &[fn(&mut App, Action) -> bool] = &[
    // ---- ws:registries-schema-hooks ----
    whatsnew::act,
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    audio_actions::act,
    // ---- ws:audio-dsp-automation ----
    // ---- ws:color-engine ----
    tools_color::act,
    // ---- ws:command-palette ----
    palette_ctl::act,
    // ---- ws:forgiveness ----
    // ---- ws:player-rate-loop ----
    playback_ctl::act,
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    trim_actions::act,
    // ---- ws:canvas-handles-monitor ----
    monitor::act,
    // ---- ws:export-deliver ----
    tools_export::act,
    // ---- ws:inspector-gallery ----
    // ---- ws:layout-modes-onboarding ----
    layout_ctl::act,
    // ---- ws:media-library ----
    media_sync::act,
    // ---- ws:source-monitor ----
    source_ctl::act,
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    transcript_ctl::act,
    // ---- ws:pro-monitor ----
    tools_monitor::act,
    // ---- ws:pro-timeline ----
    tools_timeline_pro::act,
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    jobs_pane::act,
    // ---- ws:pages ----
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    preview_pane::act,
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:perf-baseline ----
    tools_playback::act_hud,
    // ---- ws:pro-schema ----
    assistant_ctl::act,
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    tools_interchange::act,
    // ---- ws:assistant-pane ----
    // ---- ws:mcp-context ----
    tools_context::act,
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    voice_ctl::act,
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    html_ctl::act,
    // ---- ws:thread-viewers ----
    tools_thread::act,
    // ---- ws:shader-library ----
    tools_shader::act,
    // ---- ws:skills ----
    // ---- ws:online-library ----
    library_ctl::act,
    // ---- ws:browser-layer ----
    browser_ctl::act,
    // ---- ws:ai-enhancer ----
    enhance_ctl::act,
    // ---- ws:addon-demucs ----
    stems_ctl::act,
    // ---- ws:addon-sam2 ----
    object_mask_ctl::act,
    // ---- ws:addon-bg-removal ----
    bgremove_ctl::act,
    // ---- ws:perf-window ----
    perf_ctl::act,
    // ---- ws:quick-export ----
    quick_export::act,
    // ---- ws:animator ----
    animator_ctl::act,
    // ---- ws:panels-multiscreen ----
    screens_ctl::act,
    // ---- ws:animator-templates ----
    template_ctl::act,
    // ---- ws:music-burn ----
    music_ctl::act,
    // ---- ws:preview-audio-only ----
    audio_only::act,
    // ---- ws:timeline-tabs ----
    timeline_tabs::act,
    // ---- ws:home-page ----
    home_ctl::act,
    // ---- ws:forum-export ----
    export_fix::act,
    // ---- ws:gap-group-sync ----
    group_sync::act,
    // ---- ws:zones-markers ----
    tools_zones::act,
    // ---- feat/scripts-editor ----
    scripts_ctl::act,
    // ---- ws:parity-audio ----
    tools_audio_parity::act,
    // ---- ws:parity-io ----
    io_ctl::act,
];

pub(crate) const FRAME_HOOKS: &[fn(&mut App, &egui::Context)] = &[
    #[cfg(target_os = "macos")]
    mac_ctl::tick,
    // ---- ws:registries-schema-hooks ----
    whatsnew::tick,
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    // ---- ws:audio-dsp-automation ----
    tools_mixer::sync_buses,
    #[cfg(target_os = "macos")]
    capture_access_ctl::tick,
    // ---- ws:color-engine ----
    // ---- ws:command-palette ----
    palette_ctl::tick,
    // ---- ws:forgiveness ----
    autosave::autosave_tick,
    #[cfg(target_os = "macos")]
    replaced_ctl::tick,
    // ---- ws:player-rate-loop ----
    playback_ctl::tick,
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    // ---- ws:canvas-handles-monitor ----
    monitor::tick,
    // ---- ws:export-deliver ----
    tools_export::frame_tick,
    // ---- ws:inspector-gallery ----
    // ---- ws:layout-modes-onboarding ----
    frame::tick,
    // ---- ws:media-library ----
    media_sync::tick,
    // ---- ws:source-monitor ----
    source_pane::tick,
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    transcript_ctl::tick,
    // ---- ws:pro-monitor ----
    monitor::monitor_tick,
    // ---- ws:pro-timeline ----
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    jobs_pane::tick,
    // ---- ws:pages ----
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:color-page ----
    color_page::tick,
    // ---- ws:gap-group-sync ----
    group_sync::tick,
    // ---- ws:perf-baseline ----
    // ---- ws:pro-schema ----
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    // ---- ws:assistant-pane ----
    assistant_ctl::tick,
    os_paste::tick,
    // ---- ws:mcp-context ----
    tools_context::tick,
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    voice_ctl::tick,
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    html_ctl::tick,
    // ---- ws:shader-library ----
    tools_shader::tick,
    // ---- ws:skills ----
    // ---- ws:online-library ----
    library_ctl::tick,
    // ---- ws:my-gallery ----
    gallery_mine::frame,
    // ---- ws:browser-layer ----
    browser_ctl::tick,
    // ---- ws:cache-budget ----
    caches::tick,
    // ---- ws:ai-enhancer ----
    enhance_ctl::tick,
    // ---- ws:addon-deepfilternet ----
    denoise_ctl::tick,
    // ---- ws:addon-demucs ----
    stems_ctl::tick,
    // ---- ws:visualizer-helper ----
    vizhelp_ctl::tick,
    // ---- ws:addon-sam2 ----
    object_mask_ctl::tick,
    // ---- ws:addon-bg-removal ----
    bgremove_ctl::tick,
    // ---- ws:addon-voice ----
    speech_ctl::tick,
    // ---- ws:perf-window ----
    #[cfg(target_os = "macos")]
    awake_ctl::tick,
    perf_ctl::tick,
    // ---- ws:animator ----
    animator_ctl::frame,
    // ---- ws:panels-multiscreen ----
    screens_ctl::tick,
    // ---- ws:beat-aligner ----
    beats_ctl::frame,
    // ---- ws:music-burn ----
    music_ctl::frame,
    // ---- ws:preview-audio-only ----
    audio_only::tick,
    // ---- ws:forum-export ----
    export_fix::tick,
    // ---- ws:forum-preview ----
    health_ctl::tick,
    // ---- ws:zones-markers ----
    tools_zones::frame,
    // ---- ws:gallery-stock ----
    stock_ctl::frame,
    // ---- feat/reference-clips ----
    reference_ctl::tick,
    // ---- feat/scripts-editor ----
    scripts_ctl::tick,
    addons_ctl::tick,
    // ---- feat/plugins ----
    plugins_ctl::tick,
    // ---- ws:parity-formats ----
    formats_ctl::tick,
    // ---- ws:parity-360 ----
    vr360_ctl::tick,
    // ---- ws:parity-io ----
    io_ctl::tick,
];

pub(crate) const WINDOW_DRAWERS: &[fn(&mut App, &egui::Context)] = &[
    // ---- ws:registries-schema-hooks ----
    whatsnew::window,
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    // ---- ws:audio-dsp-automation ----
    // ---- ws:color-engine ----
    // ---- ws:command-palette ----
    palette_ctl::windows,
    #[cfg(target_os = "macos")]
    capture_access_ctl::windows,
    // ---- ws:forgiveness ----
    feedback::draw,
    confirm::draw,
    recovery::restore_window,
    // ---- ws:player-rate-loop ----
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    // ---- ws:canvas-handles-monitor ----
    // ---- ws:export-deliver ----
    // ---- ws:inspector-gallery ----
    // ---- ws:layout-modes-onboarding ----
    layout_ctl::windows,
    // ---- ws:media-library ----
    // (media_sync::windows removed by ws:jobs-panel - its job window lives in the Jobs pane now)
    // ---- ws:source-monitor ----
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    // (transcript_ctl::window became the Transcript pane - ws:panels-multiscreen)
    // ---- ws:pro-monitor ----
    // (tools_monitor::window_scopes became the Scopes pane - ws:pages)
    tools_monitor::window_multicam,
    // ---- ws:pro-timeline ----
    tools_timeline_pro::window,
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:pages ----
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:perf-baseline ----
    // ---- ws:pro-schema ----
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    // ---- ws:assistant-pane ----
    assistant_ctl::approvals,
    // ---- ws:mcp-context ----
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    html_ctl::windows,
    // ---- ws:shader-library ----
    tools_shader::windows,
    // ---- ws:skills ----
    assistant_ctl::skill_windows,
    // ---- ws:online-library ----
    library_ctl::windows,
    // ---- ws:my-gallery ----
    gallery_mine::windows,
    // ---- ws:browser-layer ----
    browser_ctl::windows,
    // ---- ws:perf-window ---- (the Performance window became a pane: PANE_DRAWERS)
    // ---- ws:panels-multiscreen ----
    screens_ctl::window,
    // ---- ws:animator-templates ----
    template_ctl::windows,
    // ---- ws:music-burn ----
    music_ctl::windows,
    // ---- ws:project-color-fps ----
    project_match::window,
    // ---- feat/styles-context ----
    styles_ctl::windows,
    // ---- ws:timeline-tabs ----
    timeline_tabs::windows,
    // ---- feat/scripts-editor ----
    scripts_ctl::windows,
    // ---- feat/plugins ----
    plugins_ctl::windows,
    // ---- ws:parity-audio ----
    tools_audio_parity::tick,
    // ---- ws:parity-formats ----
    formats_ctl::windows,
    // ---- ws:parity-io ----
    io_ctl::windows,
];

pub(crate) const PANE_DRAWERS: &[fn(&mut App, &mut egui::Ui, Pane) -> bool] = &[
    // ---- ws:registries-schema-hooks ----
    // ---- ws:size-diet ----
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    // ---- ws:audio-dsp-automation ----
    // ---- ws:color-engine ----
    // ---- ws:command-palette ----
    // ---- ws:forgiveness ----
    // ---- ws:player-rate-loop ----
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    // ---- ws:canvas-handles-monitor ----
    // ---- ws:export-deliver ----
    // ---- ws:inspector-gallery ----
    gallery_ctl::draw,
    // ---- ws:layout-modes-onboarding ----
    // ---- ws:media-library ----
    // ---- ws:source-monitor ----
    source_pane::draw,
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    // ---- ws:pro-monitor ----
    // ---- ws:pro-timeline ----
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    jobs_pane::draw,
    // ---- ws:pages ----
    tools_monitor::draw_scopes,
    tools_export::draw_pane,
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:color-page ----
    color_page::draw,
    // ---- ws:perf-baseline ----
    perf_ctl::draw, // ws:perf-window
    // ---- ws:pro-schema ----
    assistant_ctl::draw,
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    // ---- ws:assistant-pane ----
    // ---- ws:mcp-context ----
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    // ---- ws:shader-library ----
    // ---- ws:skills ----
    // ---- ws:online-library ----
    // ---- ws:animator ----
    animator_ctl::draw,
    // ---- ws:panels-multiscreen ----
    voiceover_pane::draw,
    recorder_pane::draw, // fix/screen-record
    transcript_pane::draw,
    render_pane::draw,
    // ---- ws:beat-aligner ----
    beats_ctl::draw,
    // ---- ws:music-burn ----
    music_ctl::draw,
    // ---- ws:device-emulator ----
    emulator_ctl::draw,
    // ---- ws:zones-markers ----
    tools_zones::draw_inspector,
    styles_ctl::draw, // feat/styles-context
    // ---- feat/reference-clips ----
    reference_ctl::draw,
    // ---- feat/scripts-editor ----
    scripts_ctl::draw,
    // ---- feat/plugins ----
    plugins_ctl::draw,
    // ---- ws:parity-audio ----
    tools_audio_parity::draw,
];

/// The dominant kind of the current selection, for a contextual inspector/palette to key off without
/// re-deriving it from `App.selection` itself (ws:inspector-gallery, wave 2). `Mixed` covers a
/// selection spanning more than one kind; `EditPoint`/`Cue` are placeholders for selections this
/// wave's App state doesn't track yet (edit-point set, subtitle cue).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // unused until ws:inspector-gallery (wave 2) reads it
pub(crate) enum SelectionKind {
    None,
    Video,
    Audio,
    Text,
    Shape,
    Sequence,
    Adjustment,
    Transition,
    Cue,
    EditPoint,
    Mixed,
}

impl App {
    /// The dominant kind of the current clip/transition selection.
    #[allow(dead_code)] // unused until ws:inspector-gallery (wave 2)
    pub(crate) fn selection_kind(&self) -> SelectionKind {
        if !self.sel_transitions.is_empty() && self.selection.is_empty() {
            return SelectionKind::Transition;
        }
        let kinds: Vec<ClipKind> =
            self.selection.iter().filter_map(|&id| self.project.clip(id)).map(|c| c.kind).collect();
        match &kinds[..] {
            [] => SelectionKind::None,
            [first, rest @ ..] if rest.iter().all(|k| k == first) => match first {
                ClipKind::Video | ClipKind::Image => SelectionKind::Video,
                ClipKind::Audio => SelectionKind::Audio,
                ClipKind::Text => SelectionKind::Text,
                ClipKind::Shape => SelectionKind::Shape,
                ClipKind::Sequence => SelectionKind::Sequence,
                ClipKind::Adjustment => SelectionKind::Adjustment,
                ClipKind::Browser => SelectionKind::Shape, // ws:browser-layer: Inspector, like a shape
            },
            _ => SelectionKind::Mixed,
        }
    }

    /// Bring `pane` to the front, explicitly (palette "Show X", Ctrl+E's Export pane): `Layout::reveal`
    /// + marking the layout dirty so it persists. Selection-driven surfacing is the pin/follow-aware
    /// `layout_ctl::surface`.
    /// True while `layout::show` runs: `self.layout` is an empty placeholder then (the real tree is
    /// borrowed by the draw), so a reveal would be lost when the real one is put back.
    fn layout_swapped_out(&self) -> bool {
        self.layout.tree.root.is_none()
    }

    pub(crate) fn surface(&mut self, pane: Pane) {
        if self.layout_swapped_out() {
            self.deferred_surface.push(pane);
            return;
        }
        self.layout.reveal(pane);
        self.layout_dirty = true;
    }

    /// Real but partial: only the handful of guards worth centralising this wave (an export already
    /// running, exporting an empty timeline, pasting attributes with nothing copied yet). The ~80
    /// other `has_sel`/`has_clips` checks stay inline in `menu_bar` - command-palette (wave 1)
    /// migrates them here when the palette actually needs to grey out rows. `Err`'s text is the toast
    /// reason a caller (`ui.action`, and `act()`'s own prelude) shows the user.
    pub(crate) fn enabled(&self, a: Action) -> Result<(), &'static str> {
        Self::enabled_for(a, self.export.is_some(), self.timeline_is_empty(), self.attrs.is_none())?;
        // ---- ws:command-palette ----
        // A second small guard match, not a bigger `enabled_for` signature: `enabled_for` (and its
        // 3-bool call site) is pre-existing wave-0b code with its own test
        // (`tools_registry_tests::action_enabled_toasts_reason`) already pinned to that exact 3-arg
        // shape - growing it to 6 args would force an edit to a test outside this workstream's owned
        // files for guards only this ws's rows table needs. See `enabled_for2`.
        Self::enabled_for2(
            a,
            // ws:mcp-context: an open agent group has no entry until tools_context::act closes it
            self.undo.is_empty() && self.mcp_ctx.group.is_none(),
            self.redo.is_empty(),
            self.timeline_is_empty(),
            // a clicked transition clears the clip selection; Delete removes `sel_transitions` too
            self.selection.is_empty() && self.sel_transitions.is_empty(),
        )
    }

    /// Backspace lifts clips, except over the panes whose own Delete handling (keyframes, nodes,
    /// transcript words) would otherwise lose it to the timeline's clip delete.
    pub(crate) fn backspace_is_delete(hovered: Option<Pane>) -> bool {
        !matches!(hovered, Some(Pane::Curves | Pane::Nodes | Pane::Subtitles))
    }

    /// ---- ws:command-palette ----
    /// The pure guards this workstream's palette/menu/hotkey dispatch needs beyond wave-0b's
    /// `enabled_for`: an empty undo/redo stack, and Delete/RippleDelete with nothing selected. Split
    /// into its own small match (see `enabled`'s doc comment) rather than growing `enabled_for`'s
    /// signature.
    pub(crate) fn enabled_for2(
        a: Action,
        undo_empty: bool,
        redo_empty: bool,
        timeline_empty: bool,
        no_selection: bool,
    ) -> Result<(), &'static str> {
        match a {
            Action::Undo if undo_empty => Err("Nothing to undo"),
            Action::Redo if redo_empty => Err("Nothing to redo"),
            Action::Split if timeline_empty => Err("Nothing to split - the timeline is empty"),
            Action::Delete | Action::RippleDelete if no_selection => Err("Select something to delete first"),
            _ => Ok(()),
        }
    }

    /// The pure match behind `enabled`, split out so `action_enabled_toasts_reason` can exercise every
    /// arm directly (plain bools in, no live `App` - see that test's doc comment for why one isn't
    /// buildable here today).
    pub(crate) fn enabled_for(
        a: Action,
        export_running: bool,
        timeline_empty: bool,
        no_attrs_copied: bool,
    ) -> Result<(), &'static str> {
        match a {
            Action::Save | Action::SaveProjectAs | Action::ExportVideo | Action::ExportLossless if export_running => {
                Err("An export is running - try again when it finishes")
            }
            Action::ExportVideo | Action::ExportLossless if timeline_empty => {
                Err("Nothing to export - the timeline is empty")
            }
            Action::PasteAttributes if no_attrs_copied => Err(crate::hotkeys::words("Copy attributes from a clip first (Ctrl+Alt+C)")),
            _ => Ok(()),
        }
    }

    /// Set an undo entry's label directly (mirrors the existing `LAYOUT_STEP` sentinel path), so the
    /// History panel skips `describe_change`'s lazy diff for a labelled edit and shows `label` instead
    /// of the derived one. Callers push the entry themselves (this only sets the label on the last
    /// one) - see `push_undo_json`. First real caller: ws:forgiveness (Delete/RippleDelete, History
    /// panel restore).
    pub(crate) fn push_undo_labeled(&mut self, before: impl Into<Snap>, label: &'static str) {
        push_undo_json(&mut self.undo, &mut self.redo, before);
        if let Some(e) = self.undo.last_mut() {
            e.label = label.to_string();
        }
    }

    // ---- ws:forgiveness ----
    /// Resolve a queued `confirm::ConfirmAction` on Yes - the two `Project`-touching variants push a
    /// labeled undo first (mirrors every other project edit); the two `Settings`-touching variants just
    /// save (Settings isn't part of the undo stack). The actual field mutation is the pure
    /// `confirm::apply_to_project`/`apply_to_settings` pair, so it's testable without a live `App`.
    pub(crate) fn resolve_confirm(&mut self, action: confirm::ConfirmAction) {
        match action {
            confirm::ConfirmAction::ClearSubtitles => {
                let before = self.project.to_json();
                if confirm::apply_to_project(&mut self.project, &action) {
                    self.push_undo_labeled(before, "Clear subtitles");
                    self.after_edit();
                }
            }
            confirm::ConfirmAction::ReplaceSubtitles(_) => {
                let before = self.project.to_json();
                if confirm::apply_to_project(&mut self.project, &action) {
                    self.push_undo_labeled(before, "Replace subtitles");
                    self.after_edit();
                }
            }
            confirm::ConfirmAction::ClearRecent | confirm::ConfirmAction::DeleteTemplate(_) => {
                if confirm::apply_to_settings(&mut self.settings, &action) {
                    self.settings.save();
                }
            }
            confirm::ConfirmAction::Custom(f) => f(self),
        }
    }

    /// The one sanctioned funnel for a NEW timed-repaint request (`ctx.request_repaint_after` at a
    /// computed instant rather than a fixed duration). This is not a retroactive migration: 17
    /// pre-existing raw `ctx.request_repaint_after(...)` call sites (app.rs-descended files ~12,
    /// planner.rs:740, preview.rs:694/709, subtitles_ui.rs:616/741) stay as they are - narrowing the
    /// idle-CPU-0% principle to "the only path for new code", not an invariant already true of the
    /// whole crate today.
    /// ponytail: the 17 existing sites are an accepted, un-migrated ceiling - a follow-up cleanup
    /// (size-diet or its own pass) can fold them into this fn; not a wave-0b blocker.
    ///
    /// First caller: `whatsnew::tick` (size-diet), routing winpos's window-rect debounce through here.
    pub(crate) fn animate_until(&mut self, ctx: &egui::Context, at: Instant) {
        if let Some(dt) = at.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(dt);
        } else {
            ctx.request_repaint();
        }
    }

    // ---- ws:audio-analysis ----
    /// `marker_added` once per id in `ids` - the one call site every marker-creation path in this
    /// workstream (autocut_ui's silence "Mark instead", Detect Beats/Split at Beats, Scene cuts'
    /// "Mark instead", and their MCP-tool twins) funnels through, so the event fires exactly once
    /// regardless of entry point. See `fire_marker_added_for_each` for the plain, App-free half this
    /// delegates to (and that a test exercises directly).
    pub(crate) fn fire_markers_added(&mut self, ids: &[Id]) {
        // made inside an agent's undo group (`edit.begin`): the agent's, not the user's
        if let Some(author) = self.mcp_ctx.group.as_ref().and_then(|g| g.label.split_once(": ")).map(|(a, _)| a.to_string()) {
            sign_markers(&mut self.project, ids, &author);
        }
        fire_marker_added_for_each(ids, &mut |event, payload| self.fire_hook(event, payload));
    }
}

/// Give every marker in `ids` that has no author yet `author` (an empty author means the user).
pub(crate) fn sign_markers(project: &mut Project, ids: &[Id], author: &str) {
    for &id in ids {
        if let Some(m) = project.marker_mut(id).filter(|m| m.author.is_empty()) {
            m.author = author.to_string();
        }
    }
}

/// The pure half of `fire_markers_added`: call `hook("marker_added", {"marker_id": id})` once per id,
/// in order. Split out so a test can assert "exactly once per marker" without a live `App` - mirrors
/// `mcp_exec.rs`'s `snapshot_if_mutate`/`rollback_project` split for the identical reason.
pub(crate) fn fire_marker_added_for_each(ids: &[Id], hook: &mut dyn FnMut(&'static str, Value)) {
    for &id in ids {
        hook("marker_added", json!({"marker_id": id}));
    }
}

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;

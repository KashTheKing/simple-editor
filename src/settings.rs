//! App settings - one JSON file at %APPDATA%\SimpleEditor\settings.json.

use crate::model::TextStyle;
use crate::theme::PaletteOverride;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecentAsset {
    pub path: String,
    /// Unix seconds.
    pub last_used: u64,
    pub tags: Vec<String>,
    /// 0 = none, 1..=8 = LABEL_COLORS index + 1.
    pub label: u8,
    /// Pinned entries stay at the top and are never evicted by the cap.
    pub pinned: bool,
}

impl Default for RecentAsset {
    fn default() -> Self {
        Self { path: String::new(), last_used: 0, tags: Vec::new(), label: 0, pinned: false }
    }
}

/// A saved editor layout (egui_tiles tree + popped-out panes), as JSON (see ui/layout.rs).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct LayoutProfile {
    pub name: String,
    pub json: String,
}

/// A shareable theme - what "Export theme…" writes to a `.sedit-theme` file and
/// "Import theme…" reads back (palette override + look + the base theme pref).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThemeFile {
    pub name: String,
    /// "system" | "dark" | "light" (Settings::theme)
    pub theme: String,
    /// "cozy" | "sharp" (Settings::ui_look)
    pub ui_look: String,
    pub palette: PaletteOverride,
    /// Background image settings ride along (the path only makes sense on machines that have the file).
    pub bg_image: String,
    pub bg_tint: [u8; 4],
    pub bg_blur: u8,
    pub panel_opacity: u8,
}

impl Default for ThemeFile {
    fn default() -> Self {
        Self {
            name: String::new(),
            theme: String::new(),
            ui_look: String::new(),
            palette: PaletteOverride::default(),
            bg_image: String::new(),
            bg_tint: [0, 0, 0, 120],
            bg_blur: 0,
            panel_opacity: 255,
        }
    }
}

/// A saved keyframe curve for one property. Key times are normalised to 0..1 of the clip length unless
/// `absolute` (seconds from the clip start); values are absolute.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct CurvePreset {
    pub name: String,
    pub keys: Vec<crate::model::Keyframe>,
    pub absolute: bool,
}

/// A saved motion: curves for several properties at once ("slide in", "Ken Burns", …).
/// Property names as in `Clip::props_mut` labels ("Position X", "Scale", …) or "<Effect>: <Param>".
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct MotionPreset {
    pub name: String,
    pub props: Vec<(String, CurvePreset)>,
}

/// A saved effect chain (a `Vec<Effect>` as JSON) or node graph (a `NodeGraph`), captured from a clip
/// by engine::presets. Machine-local like the other presets: it lives here, never in the project file.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct EffectPreset {
    pub name: String,
    pub json: String,
}

impl EffectPreset {
    /// Which of the two it holds - a graph serialises to an object, an effect stack to an array.
    pub fn is_graph(&self) -> bool {
        self.json.trim_start().starts_with('{')
    }
}

/// A reusable group of clips (relative times) + the assets they need, serialised by engine::presets.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct Template {
    pub name: String,
    pub json: String,
}

/// A saved text look (font/size/bold/italic/colour/letter-spacing) applied to a whole text clip or to
/// a selected range within one (as a `crate::model::TextSpan`). Only the fields the rasterizer actually
/// honours per-span are captured here - outline/shadow stay clip-wide (see `TextSpan`'s doc comment).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TextPreset {
    pub name: String,
    pub font: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 4],
    pub letter_spacing: f32,
}

impl Default for TextPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            #[cfg(windows)]
            font: "Segoe UI".into(),
            #[cfg(target_os = "macos")]
            font: crate::engine::text::mac::DEFAULT_FAMILY.into(),
            size: 72.0,
            bold: false,
            italic: false,
            color: [255, 255, 255, 255],
            letter_spacing: 0.0,
        }
    }
}

/// A saved project format ("My podcast 4K"): applied from the inspector's Presets section.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProjectTemplate {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

// ---- ws:export-deliver ----
/// What Quick Export re-runs: a platform tile by name, or the custom size/container the Export
/// window was last confirmed with (`width`/`height` 0 = project size).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum ExportPresetRef {
    Preset(String),
    Custom { ext: String, width: u32, height: u32 },
}

fn default_loudnorm() -> bool {
    true
}

// ---- ws:pro-timeline ----
/// Named timeline view preset (toolbar combo, `Rows` glyph): which paint passes run and the row
/// height newly added tracks pick up. `Settings.timeline_views` holds the user's saved presets,
/// `TimelineState.view_idx` (ui/timeline/mod.rs) the active one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TimelineView {
    pub name: String,
    pub waves: bool,
    pub thumbs: bool,
    pub keys: bool,
    pub clip_text: bool,
    pub row_h: f32,
}

// ---- ws:jobs-panel ----
/// Out of the box: GitHub Dark, keeping the brand accent (#335FFF) rather than GitHub's blue.
pub fn default_palette() -> PaletteOverride {
    PaletteOverride { accent: None, ..crate::theme::preset("GitHub Dark").unwrap() }
}

fn default_waveform() -> String {
    "simple".into()
}

fn default_true() -> bool {
    true
}

fn default_boring_thr() -> (f32, f32) {
    (1.5, 20.0)
}

/// ws:page-switch-freeze: every `save` / `save_async` takes the next number; a write whose number is no
/// longer the newest is skipped, so an async save that lands late never overwrites a newer one.
static SAVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SAVE_DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The data folder name under %APPDATA% / %LOCALAPPDATA%. The dev (debug) build keeps its own, so the
/// installed release used for real projects and the dev build being worked on never share state.
pub const APP_DIR: &str = if cfg!(debug_assertions) { "SimpleEditor-Dev" } else { "SimpleEditor" };
/// The window / taskbar identity, separate per build for the same reason.
pub const APP_ID: &str = if cfg!(debug_assertions) { "SimpleEditorDev" } else { "SimpleEditor" };

/// `~/Library/<name>`: where macOS keeps what Windows has under %APPDATA% ("Application Support") and, for
/// caches, %LOCALAPPDATA% ("Caches"). Those two variables still win when set (tests point them at a scratch
/// folder). Windows: none.
fn os_library(name: &str) -> Option<PathBuf> {
    cfg!(target_os = "macos").then(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join(name))).flatten()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Directory containing ffmpeg.exe / ffprobe.exe. Empty = app dir, then PATH.
    pub ffmpeg_dir: String,
    /// Directory containing yt-dlp.exe (the optional URL import). Empty = app dir, then PATH.
    pub ytdlp_dir: String,
    /// Where URL downloads are written. Empty = the user's Videos folder.
    pub download_dir: String,
    /// "auto" (libx264 / libvpx-vp9 by extension) or an ffmpeg encoder name
    /// ("libx264", "h264_nvenc", "h264_qsv", "h264_amf", "libx265", "hevc_nvenc", ...).
    pub encoder: String,
    /// Quality (CRF / CQ), lower = better. 18 is visually lossless for x264.
    pub crf: u32,
    /// x264/x265 preset ("ultrafast".."veryslow"); NVENC/QSV/AMF map to their own presets.
    pub preset: String,
    pub confirm_overwrite: bool,
    /// Save (Ctrl+S) over the opened video uses the instant `-c copy` cut when the project is a plain cut
    /// (cuts snap to keyframes) instead of re-encoding.
    pub lossless_save: bool,
    /// Register "Edit with Simple Editor" in the Explorer context menu for videos.
    pub context_menu: bool,
    /// "system" | "dark" | "light"
    pub theme: String,
    /// "auto" | "mf" | "ffmpeg"  (auto = Media Foundation, ffmpeg fallback)
    pub decoder: String,
    /// Preview is rendered at most this wide (pixels) to keep CPU low.
    pub preview_max_width: u32,
    pub snap: bool,
    // ---- ws:simplicity ----
    /// The plain mouse wheel over the timeline zooms around the pointer (Ctrl+wheel scrolls up and down,
    /// Shift+wheel sideways). Off = the old way: the wheel scrolls, Ctrl+wheel zooms.
    pub timeline_wheel_zoom: bool,
    /// ws:simplicity (change 202): with nothing selected the Inspector shows a short empty state (and a
    /// Project settings button) instead of the project's fields. Off: the project card, as before.
    pub inspector_auto: bool,
    /// ws:simplicity (change 51): the status line along the bottom of the window.
    pub status_bar: bool,
    /// ws:simplicity (change 119): hold Alt alone to open the radial menu at the pointer.
    pub radial_menu: bool,
    /// ws:simplicity (change 137): the assistant bubble over the Preview while clips are selected.
    pub assistant_bubble: bool,
    /// It is folded to its Ask button (its × does that, the button brings it back).
    pub assistant_bubble_small: bool,
    /// Linked Selection (the timeline toolbar's chain): a click selects the clip's whole link group (its
    /// audio with its video). Off, a click selects just that clip; Alt+click inverts either way.
    pub linked_selection: bool,
    /// Magnetic timeline (CapCut-style): every edit packs each track's clips so no gap is left.
    pub auto_close_gaps: bool,
    pub show_library: bool,
    pub show_inspector: bool,
    /// Action id -> shortcut text ("Ctrl+Shift+B"); only non-default bindings are stored. "" = unbound.
    pub hotkeys: BTreeMap<String, String>,
    pub recent_assets: Vec<RecentAsset>,
    pub recent_projects: Vec<String>,
    /// The current page's editor layout as JSON (empty = that page's default; see `page`).
    pub layout: String,
    /// Saved layout profiles (also exportable to / importable from `.sedit-layout` files).
    pub layout_profiles: Vec<LayoutProfile>,
    /// Keyframe / motion presets, effect-chain / node-graph presets and clip templates
    /// (global, reusable across projects - the Presets pane lists all of them).
    pub curve_presets: Vec<CurvePreset>,
    pub motion_presets: Vec<MotionPreset>,
    /// The four Gallery kinds below live as files in the gallery folder (`engine::gallery_sync`): these
    /// vectors are the in-memory view, still READ from an older settings.json (imported once) but never written.
    #[serde(skip_serializing)]
    pub effect_presets: Vec<EffectPreset>,
    #[serde(skip_serializing)]
    pub templates: Vec<Template>,
    /// Saved text-clip looks (font/size/bold/italic/colour/letter-spacing), appliable to a whole clip
    /// or a selected span. Also exportable to / importable from `.sedit-textstyle` files.
    pub text_presets: Vec<TextPreset>,
    /// Extra font files (.ttf/.otf) imported by the user (loaded by the text rasterizer + font lists).
    pub user_fonts: Vec<String>,
    /// Export: output scaling when the output size differs from the project
    /// (ffmpeg scale flags: "neighbor" | "bilinear" | "bicubic" | "lanczos" | "area" | "spline").
    pub export_scaler: String,
    /// Export: "project" or "WxH".
    pub export_resolution: String,
    /// MCP server (AI co-editing) on 127.0.0.1:mcp_port/mcp.
    pub mcp_enabled: bool,
    pub mcp_port: u16,
    // ---- round 3 ----
    /// Render the preview on the GPU (OpenGL) when a context is available.
    pub gpu: bool,
    /// Preview render scale in percent (100 = full canvas; lower is faster). 0 = Auto: lowered while
    /// playing when frames drop, full while paused (`preview_pane::auto_res`).
    pub preview_quality: u32,
    /// "Movie mode": play back pre-rendered full-quality frames.
    pub movie_mode: bool,
    /// Preview plays background-built all-intra proxies instead of the originals.
    pub use_proxies: bool,
    /// Proxy height in pixels (width keeps aspect).
    pub proxy_height: u32,
    /// Playback cache RAM in MB; 0 = automatic (a quarter of installed RAM, clamped 512 MB-4 GB).
    /// See `playback::cache_budget_bytes`. The decoded-source cache rides at a quarter of this.
    pub cache_mb: u32,
    /// User icon picks: "action.<Action>" / "pane.<Pane>" -> glyph name, or "none" to remove.
    pub icon_overrides: BTreeMap<String, String>,
    /// Screen capture defaults.
    pub capture_fps: u32,
    pub capture_bitrate_kbps: u32,
    pub capture_mic: String,
    /// Retired with WASAPI loopback (kept so old settings files still load; `capture_audio` replaces it).
    pub capture_desktop_audio: bool,
    /// Screen recording sound: "system" | "mic" | "both" | "none" (`AudioMode::key`; "" = system).
    pub capture_audio: String,
    pub capture_cursor: bool,
    /// feat/recorder-2: the Screen Recording pane's live preview is on (right-click it to pause).
    pub capture_preview: bool,
    /// Output scale in percent of the captured size.
    pub capture_scale: u32,
    /// "x264" (CPU) or "gpu" (the fastest working hardware H.264 encoder).
    pub capture_encoder: String,
    /// The recording's audio streams, in order (`capture::default_tracks`).
    pub capture_tracks: Vec<crate::engine::capture::TrackSpec>,
    /// The Library bin finished recordings go into ("" = the top level).
    pub capture_bin: String,
    /// Import a finished recording into the library by itself.
    pub capture_auto_import: bool,
    /// File name pattern without extension: {time}, {source}.
    pub capture_name: String,
    /// Hide Simple Editor while recording (stop with the pill or the hotkey).
    pub capture_hide: bool,
    /// Global hotkey that stops a recording, e.g. "Ctrl+Shift+F9".
    pub capture_stop_hotkey: String,
    /// The Screen Recording pane's open sections.
    pub capture_folds: BTreeMap<String, bool>,
    /// Start/stop screen recording automatically when the editor loses/gains focus.
    pub capture_on_blur: bool,
    pub capture_dir: String,
    // ---- parity-webcam ----
    /// The webcam (DirectShow name; "" = the first one found), for the Webcam source and the bubble.
    pub cam_device: String,
    /// Its capture format (`webcam::CamFormat::key`; "" = what the camera starts with).
    pub cam_format: String,
    /// Flip the webcam left-right, like a mirror.
    pub cam_mirror: bool,
    /// Composite a round webcam picture into screen recordings.
    pub cam_bubble: bool,
    /// The bubble's diameter in pixels of the captured screen.
    pub cam_bubble_size: u32,
    /// The bubble's corner (`webcam::Corner::key`).
    pub cam_bubble_corner: String,
    /// Seconds Screen Snapshot waits before it takes the picture.
    pub snapshot_delay: u32,
    /// Voiceover defaults.
    pub voice_device: String,
    pub voice_channels: u32,
    /// Export-frame defaults ("project" | "2x" | "4x" | "WxH") and image format.
    pub frame_resolution: String,
    pub frame_format: String,
    pub frame_quality: u32,
    /// Stock image the effects panel renders its thumbnails from (empty = the embedded default).
    pub effect_thumb_image: String,
    /// Settings > Appearance: override for the custom-painted (timeline/preview/waveform) palette.
    /// Default ("system" mode, every colour unset) reproduces today's Windows-derived palette exactly.
    pub palette: PaletteOverride,
    /// Directory containing a whisper.cpp binary (whisper-cli.exe). Empty = the cache's `whisper`
    /// folder, then the app dir, then PATH. Speech-to-text is off until a model is downloaded.
    pub whisper_dir: String,
    /// Model the Subtitles pane offers first: a `engine::transcribe::MODELS` name or file name.
    pub transcribe_model: String,
    /// Library asset preview: draw the Neon Orb audio visualizer over audio-only files that have
    /// no thumbnail. Off = plain black, on = the ball. Toggled from the preview's right-click menu.
    pub audio_visualizer: bool,
    // ---- ws:audio-visualizer ----
    /// Which visualizer style the Source monitor draws (`engine::visualizer` name; empty = the default,
    /// Neon Orb). Picked from the preview's right-click menu.
    pub audio_visualizer_style: String,
    /// The visualizer style last added or picked on the timeline (empty = Neon Orb): what Add Audio
    /// Visualizer / Library ▸ Add with Audio Visualizer use next.
    pub visualizer_style: String,
    // ---- ws:player-visualizer-look ----
    /// How the visualizer reacts and looks (intensity, sensitivity, band preset, the style's params):
    /// set in the media player, used by Add Audio Visualizer too.
    pub visualizer_look: crate::engine::visualizer::Look,
    /// Social-guide platform drawn over the preview (None = off): an id from `ui::social`'s guides.json.
    /// A view preference, not project data. Settings from before the data-driven guides stored a
    /// variant name ("TikTok", "YtShorts"...); `legacy_guide` maps those.
    #[serde(deserialize_with = "legacy_guide")]
    pub guide: Option<String>,
    /// "Maintain Aspect Ratio": draw each guide at its platform's own aspect (TikTok 9:16 even on a
    /// 16:9 project), dimming what the platform crops. Off = stretched over the whole video.
    pub guides_keep_aspect: bool,
    /// User-saved project formats, applied from the inspector's Presets section.
    pub project_templates: Vec<ProjectTemplate>,
    /// UI look: "aero" (glossy gradients, clear outlines), "cozy" (rounded corners, soft button
    /// borders) or "sharp" (the old flat look).
    pub ui_look: String,
    /// ws:simplicity: "cozy" settings were moved to "aero" once (a missing field reads false).
    #[serde(default)]
    pub aero_migrated: bool,
    /// Editor background image (empty = none), its tint (RGBA over the image) and load-time blur radius.
    pub bg_image: String,
    pub bg_tint: [u8; 4],
    pub bg_blur: u8,
    /// Panel/tab background opacity over the background image (255 = opaque, ignored without an image).
    pub panel_opacity: u8,
    // ---- ws:registries-schema-hooks ----
    /// "dynamic" = a selection switches panel tabs to the pane that edits it (Settings ▸ General's
    /// "Switch panel tabs to follow the selection"), "granular" = tabs stay put and only glow.
    pub layout_mode: String,
    /// The first-run welcome window has been shown (or dismissed) once; consumed by
    /// ws:layout-modes-onboarding (wave 2).
    pub onboarded: bool,
    /// One window instead of pages: a single workspace (`layout_ctl::ONE_WINDOW`, a page outside `pages`)
    /// with no page tabs; `pages_page` is the page Pages mode comes back to.
    pub one_window: bool,
    pub pages_page: String,
    /// Autosave interval in seconds (0 = off); consumed by ws:forgiveness (wave 1).
    pub autosave_secs: u32,
    // ---- ws:size-diet ----
    /// Last window rect [x, y, w, h] in physical pixels - replaces eframe's removed `persistence`
    /// feature for the window rect specifically. `None` until the window has moved/resized once.
    /// Written (debounced) by `winpos::tick`; read once by `main.rs` to seed the `ViewportBuilder`.
    pub window_rect: Option<[i32; 4]>,
    /// Open the window maximised, on the monitor under the mouse (on by default). Off = reopen at
    /// `window_rect`, the way it was left. Read once by `main.rs`.
    pub start_maximized: bool,
    /// `env!("CARGO_PKG_VERSION")` last seen at startup - compared on the next launch to gate the
    /// What's New window (a version bump opens it once).
    pub last_seen_version: String,
    /// The graphics card the preview last ran on: a different one is said once.
    pub last_gpu: String,
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    /// Default ducking depth in dB, editable per-call in the Duck section / `audio.duck`'s `depth_db`.
    pub duck_depth_db: f32,
    /// Default fade length (ms) either side of a duck window.
    pub duck_ramp_ms: u32,
    /// Onset sensitivity: local-mean multiplier an envelope bucket must exceed to count as a beat.
    pub beat_thr: f32,
    // ---- ws:audio-dsp-automation ----
    // ---- ws:color-engine ----
    /// User-browsable folders scanned for `.cube` files by a later LUT-browser UI (inspector-gallery,
    /// wave 2) - this workstream only stores the setting, no UI reads it yet.
    pub lut_dirs: Vec<String>,
    // ---- ws:command-palette ----
    /// UI zoom factor (`ctx.set_zoom_factor`); the Hotkeys tab's scale slider.
    pub ui_scale: f32,
    /// Applied keymap preset name (`keymaps::PRESETS`).
    pub keymap_preset: String,
    /// Palette command ids (`Action::id()`, `"pane.<title>"`, a tool name, ...), most-recent-first,
    /// capped 20 - shown when the palette's query is empty instead of the full unsorted list.
    pub palette_recent: Vec<String>,
    // ---- ws:forgiveness ----
    /// Warn (toast, never block) when opening a project whose `.lock` sidecar shows another instance
    /// may already have it open. Not a real mutex - see the PR body's risks note.
    pub lock_warn: bool,
    // ---- forum-crash ----
    /// Start in compatibility graphics (`crate::graphics`): CPU preview, no vsync, a software
    /// OpenGL when one is installed. Ticked by answering Yes after a failed graphics start.
    pub compat_graphics: bool,
    // ---- ws:player-rate-loop ----
    /// Emit one BLOCK (~21 ms) of audio on every paused playhead change (scrub feedback); gates
    /// `playback_ctl::tick`'s scrub-on-paused-change hook.
    pub audio_scrub: bool,
    /// Symmetric pre/post roll (seconds) for Play Around Playhead.
    pub preroll_secs: f32,
    // ---- ws:play-gate ----
    /// Play waits (at most a few seconds) for the frames just ahead of the playhead to be ready
    /// before the clock starts, instead of starting at once and stuttering (`ui::app::playgate`).
    pub buffer_before_play: bool,
    // ---- ws:snap-engine ----
    /// Markers (project + clip-local) count as timeline snap candidates. No per-field serde
    /// attribute: `Settings`' container-level `#[serde(default)]` already back-fills old files,
    /// exactly like the sibling `snap` field.
    pub snap_markers: bool,
    // ---- ws:trim-model ----
    // ---- ws:canvas-handles-monitor ----
    /// Let an effect / transition / look hover (or `preview.hover`) drive the monitor's alt render.
    pub hover_preview: bool,
    /// Canvas centre / edge / third / other-clip snapping while dragging a clip on the preview.
    pub canvas_snap: bool,
    // ---- ws:export-deliver ----
    /// The platform tiles in the Export window (a Vec, not a const table, so they're editable).
    /// Per-field default fn on top of the container-level one: an old settings.json without this key
    /// backfills the 4 shipped tiles, never `[]`.
    #[serde(default = "crate::engine::export::default_export_presets")]
    pub export_presets: Vec<crate::engine::export::ExportPreset>,
    /// What the last export used - Quick Export (Ctrl+M) re-runs it without opening the window.
    pub last_export: Option<ExportPresetRef>,
    /// Loudness-normalise exports to −14 LUFS (`export::LOUDNORM`). Default on, including for a
    /// settings.json upgrading from before this key existed (`default_loudnorm`, not bool's false).
    #[serde(default = "default_loudnorm")]
    pub loudnorm: bool,
    /// The user's own export presets (Export ▸ "Save current settings as preset…"), after the built-ins
    /// and the platform tiles; Quick Export finds them by name too (`Settings::export_preset`).
    #[serde(default)]
    pub export_user_presets: Vec<crate::engine::export::ExportPreset>,
    /// Which Export pane sections are open ("video" / "audio" / "advanced"); a missing key = the
    /// section's own default (Video open, Audio open, Advanced closed).
    #[serde(default)]
    pub export_folds: BTreeMap<String, bool>,
    // ---- ws:inspector-gallery ----
    /// Which inspector `section()` blocks are expanded, keyed by the section's `id` string (stable
    /// across sessions - not the clip/effect it currently belongs to). Missing key = that section's own
    /// `default_open` wins, so a fresh install still opens the primary section per `ClipKind`.
    #[serde(default)]
    pub inspector_folds: BTreeMap<String, bool>,
    /// User-saved caption styles (Gallery ▸ Captions, "Save current style…"), alongside the built-in
    /// ones from `engine::presets::builtin_caption_styles()`.
    #[serde(default, skip_serializing)]
    pub caption_presets: Vec<TextStyle>,
    /// Last open Gallery tab (`GalleryTab`'s name), remembered across restarts.
    #[serde(default)]
    pub gallery_tab: String,
    // ---- ws:gallery-audio ----
    /// The Gallery shows its Audio side (the Video | Audio switch), and the last Audio tab.
    #[serde(default)]
    pub gallery_audio: bool,
    #[serde(default)]
    pub gallery_audio_tab: String,
    /// "Apply to All" (Gallery ▸ Transitions) leaves a clip that already has a transition at that spot
    /// alone instead of replacing it. Off by default: the new transition replaces the old one.
    #[serde(default)]
    pub transition_skip_existing: bool,
    // ---- ws:layout-modes-onboarding ----
    /// The pre-pages workspace name (Simple / Edit / Color / Audio / Text / Deliver). Read once by
    /// `layout_ctl::migrate_to_pages` to pick the starting page; never written back.
    #[serde(skip_serializing)]
    pub workspace: String,
    /// Show the Open / Import / Templates / Recent cards over an empty project (the home screen).
    pub home_screen: bool,
    // ---- ws:home-page ----
    /// Open on the Home page (recent projects + New cards) instead of the start-screen card; File ▸ New and
    /// File ▸ Quit to Project List go there too. Off = the `home_screen` card behaves exactly as before.
    pub home_page: bool,
    // ---- ws:media-library ----
    /// Extra cells a Library list row shows after the name, in order - any of
    /// `library::COLUMNS` ("kind" | "duration" | "fps" | "size" | "label" | "tags" | "proxy").
    pub library_columns: Vec<String>,
    // ---- ws:source-monitor ----
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    /// Filler words/phrases the Transcript section's "Mark / Remove fillers" looks for - matched
    /// case- and punctuation-insensitively, multi-word phrases allowed. Seeded from
    /// `engine::transcribe::FILLER_WORDS`; the chip list in the section edits it in place.
    pub filler_words: Vec<String>,
    /// Padding (ms) added on both sides of every filler hit before it is cut.
    pub filler_pad_ms: u32,
    // ---- ws:addon-voice ----
    /// Text to speech (Voiceover pane ▸ Speech): the engine, the voice picked per engine (engine id ->
    /// voice id), speed (0.5..2), pitch (semitones) and Chatterbox's intensity.
    pub tts_engine: crate::engine::tts::Engine,
    pub tts_voices: std::collections::BTreeMap<String, String>,
    pub tts_speed: f32,
    pub tts_pitch: f32,
    pub tts_intensity: f32,
    // ---- ws:pro-monitor ----
    /// Preview shows the dual-frame trim view when an edit point is selected.
    #[serde(default)]
    pub trim_view: bool,
    /// Which Scopes tabs were last open ("Waveform"/"Parade"/"Vectorscope"/"Histogram").
    #[serde(default)]
    pub scopes: Vec<String>,
    // ---- ws:pro-timeline ----
    /// Saved timeline view presets (toolbar combo). Bare default (missing key on an old
    /// settings.json) = empty, not the two builtins below - only a genuinely fresh install
    /// (`Default::default()`) seeds them, matching `export_presets`' own migration note.
    #[serde(default)]
    pub timeline_views: Vec<TimelineView>,
    /// (short_s, long_s): clips shorter than `.0` or longer than `.1` get a pacing tint on the ruler.
    #[serde(default = "default_boring_thr")]
    pub boring_thr: (f32, f32),
    /// Inline overview minimap strip above the ruler.
    #[serde(default)]
    pub overview: bool,
    /// Audio clips on the timeline: "simple" (dB envelope, loudness body) or "detailed" (frequency
    /// colours, onset ticks, spectrogram on tall tracks). A track's own `Track.waveform` wins.
    #[serde(default = "default_waveform")]
    pub timeline_waveform: String,
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    /// A newly started background job surfaces the Jobs tab (Dynamic layout) or glows it (Granular).
    #[serde(default = "default_true")]
    pub jobs_auto_reveal: bool,
    // ---- ws:pages ----
    /// The page on screen (`ui::layout::PAGES`); `layout` is its tree. Empty = a settings file from
    /// before pages (or a fresh one): `layout_ctl::migrate_to_pages` fills it in once at startup.
    pub page: String,
    /// Per page: (show video tracks, show audio tracks) on the timeline. Missing = `track_kinds`' default.
    pub track_kinds: BTreeMap<String, (bool, bool)>,
    /// The pages in switcher order (Alt+1..6 = the first six): built-ins (`ui::layout::PAGES` names)
    /// and custom ones, any of them deletable. Missing in an older file = the six built-ins.
    pub pages: Vec<String>,
    /// ws:simplicity (change 41): pages kept off the page bar (Window ▸ Pages ticks them back on). Their
    /// layouts and keys stay. Missing in an older file = Media, Plan and Animate, like a fresh install.
    #[serde(default = "default_hidden_pages")]
    pub hidden_pages: Vec<String>,
    /// The other pages' trees as JSON, by page name - the current page's own lives in `layout`.
    pub page_layouts: BTreeMap<String, String>,
    /// Window ▸ Layout ▸ Lock panels: a tab only clicks. Off (the default) a tab drags to re-dock;
    /// dividers resize and Undock works either way. (Replaced 0c's `panels_unlocked`, so a settings file
    /// from the locked-by-default build starts unlocked too.)
    pub panels_locked: bool,
    /// Window ▸ Layout ▸ Save as this page's default: a page's own starting tree (Layout JSON) by page
    /// name - what Reset page layout and a first visit come back to instead of the built-in one.
    pub page_defaults: BTreeMap<String, String>,
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    /// Show / Hide Tools (`Action::ToggleTools`) hid the viewer's tool rail.
    pub tool_rail_hidden: bool,
    /// tools-panel: ids (`tools::PANEL`) of the Tools panel entries the user hid (right-click ▸ Hide).
    pub hidden_tools: Vec<String>,
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:keyframe-blocks ----
    /// Keyframe blocks the user saved from a clip's keys (Gallery ▸ Animate, after the builtins).
    #[serde(skip_serializing)]
    pub key_blocks: Vec<crate::model::KeyBlock>,
    // ---- ws:animator ----
    /// The Animate page has been added to `pages` once (a settings file from before it gets it after Edit;
    /// deleting it afterwards sticks).
    pub animate_page: bool,
    /// The Animator's property list: properties hidden by kind (`x`, `opacity`, ...) and the groups folded
    /// (`Transform`, ...). A view choice, the same on every clip.
    pub anim_hidden_props: Vec<String>,
    pub anim_folded: Vec<String>,
    // ---- ws:beat-aligner ----
    /// Beat Aligner tap latency (ms taken off every tap; Calibrate measures it).
    pub beat_latency_ms: f64,
    /// How late the speakers / headphones play the sound (Bluetooth: often 100-300 ms). Playback sends the
    /// sound this much early so it matches the picture (`playback::set_audio_delay_ms`). Exports unchanged.
    pub audio_delay_ms: u32,
    // ---- ws:perf-baseline ----
    // ---- ws:pro-schema ----
    // (no per-field `#[serde(default)]`: the container-level one back-fills a missing field from
    // `Default for Settings` below, which a field-level attribute would override with "" / false)
    /// Show the performance HUD over the Preview (ws:perf-baseline draws it).
    pub hud: bool,
    /// Which agent the Assistant pane drives: "claude" (the `claude` CLI), "codex" (`codex exec`), "custom" (the
    /// `assistant_command` template) or "external" (requests wait for an MCP client's `assistant.wait`).
    pub assistant_backend: String,
    /// The "custom" backend's command line; `{prompt}` and `{mcp_url}` are substituted. Empty = unset.
    pub assistant_command: String,
    /// Model passed to the assistant CLI. Empty = the CLI's own default.
    pub assistant_model: String,
    /// Effort passed to the assistant CLI (`low` .. `max`). Empty = the model's own default.
    pub assistant_effort: String,
    /// A finished dictation sends the prompt straight away instead of leaving it in the box.
    pub voice_autosend: bool,
    /// Export audio layout: "mix" (one stereo track), "streams" (one stream per stem) or "stems"
    /// (separate files) - mirrors `engine::export::AudioLayout`.
    pub export_audio: String,
    /// What a stem is when `export_audio` isn't "mix": "track", "bus" or "role" (`StemBy`).
    pub export_stem_by: String,
    /// Encoder trade-off: "speed", "balanced" or "small".
    pub export_speed: String,
    /// Copy unchanged GOPs instead of re-encoding them (ships off until it is proven).
    pub export_smart_render: bool,
    // ---- ws:export-size ----
    /// Target size in MB (the Export pane's Target size field); 0 = off, quality (`crf`) decides.
    pub export_target_mb: f64,
    /// Which export defaults this file has seen: below `EXPORT_DEFAULTS_V`, `migrate_export_defaults`
    /// moves a still-untouched old default (CRF 18, the shipped tiles' CRFs) to the new one once.
    /// Field-level default 0: a file from before it migrates, a fresh install starts current.
    #[serde(default)]
    pub export_defaults_v: u32,
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    // ---- ws:assistant-pane ----
    /// The Assistant pane's quick-prompt buttons: (label, prompt), editable in Settings ▸ Assistant.
    pub assistant_quick: Vec<(String, String)>,
    /// Hold an agent's MCP calls that leave the project (export, open/new project, settings, scripts,
    /// convert) until the user clicks Allow.
    pub assistant_guard: bool,
    // ---- ws:mcp-permissions ----
    /// Settings ▸ Permissions: the user's per-tool states (tool name, or `ui.action:<id>`); a tool not
    /// listed has its default (`mcp::perms::default_perm`). Only the user's clicks write it.
    pub mcp_perms: BTreeMap<String, crate::mcp::perms::Perm>,
    /// The permission mode for MCP clients other than an Assistant chat (each chat has its own).
    pub mcp_client_mode: crate::mcp::perms::Mode,
    // ---- ws:browser-layer ----
    /// Most megapixels one zoomed part of a web page is drawn with (browser layer ▸ sharp zoom).
    /// Set in settings.json.
    pub page_zoom_megapixels: f32,
    /// The environment variable the "custom" backend gets the stored API key in.
    pub assistant_key_env: String,
    /// Agent session id per project path (no longer written: each Assistant conversation keeps its own,
    /// in the conversation store). Kept so stored settings still load.
    pub assistant_sessions: BTreeMap<String, String>,
    /// The timeline toolbar's "Assistant follows the selection": the composer attaches the live
    /// selection / In-Out / playhead (off = only what the user pins).
    pub assistant_follow: bool,
    // ---- ws:mcp-context ----
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    // ---- ws:docs-release ----
    // ---- ws:html-layer ----
    /// The program "Open in code editor" starts for an HTML layer's file; empty = VS Code if installed, else Notepad.
    pub html_editor: String,
    /// Seconds of an HTML layer rendered first, at the project's frame rate, around the playhead (or
    /// from the start of the part of the layer the clip uses), so a long layer plays at full rate there
    /// while the rest renders. Every frame is always rendered before an export. Set in settings.json.
    pub html_render_window_secs: f64,
    // ---- ws:shader-library ----
    // ---- ws:skills ----
    /// `assistant_quick` was turned into user skills once (`engine::skills::migrate_in`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skills_migrated: bool,
    /// Library skills whose text the user read and ran: name -> `skills::content_hash` (a changed file
    /// asks again).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub skills_accepted: BTreeMap<String, String>,
    /// Skills the user ran, most recent first (the Assistant's chip row).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skills_recent: Vec<String>,
    // ---- ws:online-library ----
    /// Where the online library is read from: the URL of the repo's `library/` folder (raw files).
    pub library_url: String,
    /// A local folder read INSTEAD of `library_url` when not empty (testing before `library/` is on `main`).
    pub library_dir: String,
    /// The user clicked "Browse online library" once: from then on the Gallery lists the online library
    /// (the small index only; an item is downloaded when it is clicked). Off until then, so a fresh
    /// install fetches nothing.
    pub library_online: bool,
    /// How often each Gallery card was applied ("Tab:name" -> count), for the "Most used" order.
    pub gallery_used: std::collections::BTreeMap<String, u32>,
    // ---- ws:social-guides ----
    /// The Platform Emulator's platform while its guide is hidden on the Preview (`guide` is the pick while
    /// it is shown): read it through `ui::social::platform`.
    pub platform: String,
    /// What the guide shows: "safe" (zones), "ui" (silhouettes with the profile) or "device" (phone frame).
    pub guide_mode: String,
    /// Device class of the guide / device preview: an id from guides.json `devices`.
    pub guide_device: String,
    /// Safe-zone mode: the worst case across every platform of the same shape.
    pub guide_worst: bool,
    /// Draw the guide in `render.frame` / `render.contact_sheet` (and `frame.export` never): opt-in.
    pub guide_render: bool,
    /// Desktop long-form player view: "default", "theatre" or "fullscreen".
    pub guide_view: String,
    /// Export ▸ "Burn in platform guide": exports draw the chosen guide over every frame (UI overlay; a
    /// Device preview burns as its UI overlay), its bar and time following the exported frame. Off by default.
    pub export_guide: bool,
    /// Export ▸ "Burn in captions": None = follow the preview's subtitle toggle (what exports always did).
    pub export_captions: Option<bool>,
    /// The user's fake accounts (Settings ▸ Social). No credentials, ever.
    pub social_profiles: Vec<crate::ui::social::profile::SocialProfile>,
    /// The profile used per network (id), when more than one exists.
    pub social_active: BTreeMap<String, String>,
    // ---- ws:cache-budget ----
    /// One disk budget (GB) for the html, prerender, proxy and peaks caches; least recently used files go
    /// first. 0 = unlimited. Models and the library are not counted.
    pub cache_disk_gb: u32,
    // ---- ws:neutral-web ----
    /// Where the caches live (Settings ▸ General ▸ Cache folder); empty = `default_cache_dir()`.
    /// Applied with `set_cache_folder`, read through `cache_dir()`.
    pub cache_folder: String,
    /// A cache move still to finish (the old folder): set when one starts, cleared when it ends, so a
    /// move cut short by a crash or a quit picks up at the next start.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cache_move_from: String,
    /// The browser the app sends the user to (an exe path); empty = the Windows default browser.
    pub web_browser: String,
    // ---- ws:panels-multiscreen ----
    /// Screens the editor is laid out for: 1 (one window), 2 or 3 (the pages' extra windows on the other
    /// monitors). The current count's trees are `layout` / `page_layouts`; the others' are in `screen_layouts`.
    pub screen_mode: u8,
    /// How many monitors there were when "Use 2-screen mode?" was last answered (0 = never asked): it asks
    /// again only when more monitors than that are connected.
    pub screens_answered: u8,
    /// The pages' trees for the screen counts not in use, as `"<count>|<page>"` -> Layout JSON.
    pub screen_layouts: BTreeMap<String, String>,
    /// The Audio page's "new default layout" note was shown (a saved Audio layout is never replaced).
    pub audio_layout_offered: bool,
    // ---- ws:device-emulator ----
    /// The Platform Emulator's orientation and gallery, per project file ("" = an unsaved project); its platform
    /// and device are the shared `platform` / `guide_device`.
    pub emulator: BTreeMap<String, crate::ui::emulator::Prefs>,
    // ---- ws:project-color-fps ----
    /// Ask "Match project to this video?" when an import differs from the project.
    #[serde(default = "default_true")]
    pub match_import: bool,
    // ---- ws:mixed-footage ----
    /// "Make proxies?" when heavy footage lands: 0 = ask, 1 = yes without asking, 2 = never ask.
    pub footage_proxies: u8,
    // ---- ws:player-metadata ----
    /// Saved tag sets (Settings ▸ Metadata), applied in one click in the player, the Library and Export.
    pub metadata_presets: Vec<crate::engine::tags::MetaPreset>,
    // ---- ws:forum-export ----
    /// How fast this PC exports, in megapixel-frames per second, learned from finished exports
    /// (0 = not measured yet): the Export pane's time estimate.
    pub export_mpx_rate: f64,
    /// The preset card each project file last exported with (project path -> preset name).
    pub export_tile_by_project: BTreeMap<String, String>,
    // ---- ws:forum-ui ----
    /// Width of the timeline's track-name column in points (0 = the default); drag its right edge.
    pub timeline_header_w: f32,
    /// Stronger lines between panels (Settings ▸ Appearance ▸ Clear borders).
    pub clear_borders: bool,
    /// The timeline playhead's line width in points (0 = the default 1.5).
    pub playhead_w: f32,
    // ---- ws:addon-faster-whisper ----
    /// Settings ▸ General ▸ Transcription: "whisper.cpp" | "faster-whisper"; "" = faster-whisper once the
    /// add-on is installed (`engine::fast_whisper::resolve`).
    pub transcribe_engine: String,
    /// faster-whisper's "Precise word timing": pin each word to the audio with the aligner (on by default).
    #[serde(default = "default_true")]
    pub transcribe_align: bool,
    // ---- ws:gallery-stock ----
    /// Gallery ▸ Stock: keyless sources the user switched off (`engine::stock::Source::id`).
    pub stock_off: Vec<String>,
    /// Keyed sources the user switched on (their key lives in Windows Credential Manager, never here).
    pub stock_on: Vec<String>,
    /// Downloads go to `Stock Footage` beside a saved project (else the app's own `Stock Footage` folder).
    #[serde(default = "default_true")]
    pub stock_in_project: bool,
    /// Hovering a stock card previews it (a few frames, or a quiet sound snippet).
    #[serde(default = "default_true")]
    pub stock_preview: bool,
    // ---- feat/reference-clips ----
    /// Find a Reference: the user's own free GIPHY / Tenor API keys ("" = in-app search off for that
    /// service; the browser search buttons work without them).
    pub giphy_key: String,
    pub tenor_key: String,
    /// The one-time fair-use note was shown (and accepted) before the first reference import.
    pub reference_note_seen: bool,
    /// Transcribe each reference once imported (whisper + a downloaded model), so it is found by quote.
    #[serde(default = "default_true")]
    pub reference_transcribe: bool,
    // ---- feat/scripts-editor ----
    /// Settings ▸ General ▸ "Open scripts externally": Open and Add Script launch the program Windows uses
    /// for `.luau` (Notepad when none) instead of the Script Editor pane.
    pub scripts_external: bool,
    // ---- ws:parity-editing ----
    /// How times are shown (Settings ▸ General ▸ Time display): "smpte" (HH:MM:SS:FF), "clock"
    /// (HH:MM:SS.mmm) or "frames". Applied app-wide through `ui::set_time_format`.
    pub time_format: String,
    /// Export ▸ "Chapters from markers": embed the timeline markers as chapters in MP4/MOV/MKV exports.
    #[serde(default = "default_true")]
    pub export_chapters: bool,
    // ---- ws:parity-formats ----
    /// Export ▸ Subtitle track: MP4 / MOV / MKV / WebM exports carry the subtitles as a track viewers
    /// switch on (`engine::formats::embed_subtitles`), whether or not they are burnt in.
    pub export_subtitle_track: bool,
    // ---- ws:parity-preview-tools ----
    /// The Preview's grid and action-safe / title-safe overlay (viewer-only; also snap targets).
    pub preview_overlay: crate::ui::guides::Overlay,
    // ---- ws:parity-io ----
    /// Settings ▸ Performance ▸ GPU: "" = Automatic, "power", "performance", or an adapter's name
    /// (`engine::gpu_pick`). Applies at the next start.
    pub gpu_adapter: String,
    /// Settings ▸ Export ▸ Levels ▸ Full range: SDR 4:2:0 exports at 0-255 (tagged full) instead of 16-235.
    pub export_full_range: bool,
    /// Read a Contour ShuttlePRO / ShuttleXpress when one is plugged in (`engine::shuttle`).
    #[serde(default = "default_true")]
    pub shuttle: bool,
    /// The Shuttle's buttons, button 1 first: an `Action` id each ("" = nothing).
    #[serde(default = "crate::engine::shuttle::default_buttons")]
    pub shuttle_buttons: Vec<String>,
    /// Open Network Stream's recent addresses, newest first.
    pub stream_urls: Vec<String>,
    // ---- ws:parity-color-pipeline ----
    /// Bit depth and light model of the GPU compositor (Settings ▸ Performance ▸ Processing mode).
    pub processing_mode: ProcessingMode,
    // ---- usability ----
    /// Keep controls visible: hover-only controls and the full-screen bars stay up, icon buttons show their
    /// names. Read through `ui::always_show`; whoever changes it calls `ui::set_always_show`.
    pub keep_controls: bool,
}

// ---- ws:parity-color-pipeline ----
/// How the GPU compositor stores and mixes pictures (`plans/color-pipeline.md`). The CPU compositor is
/// 8-bit whatever this says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessingMode {
    /// RGBA8 targets, blending on gamma-encoded values: the fast default, today's pipeline unchanged.
    #[default]
    Fast8,
    /// RGBA16F targets (no rounding between passes), still blending gamma-encoded values; 10-bit exports
    /// get 16-bit frames.
    Float16,
    /// `Float16` with linear-light compositing: blends, opacity, scaling and crossfades on linear values.
    Linear16,
}

impl ProcessingMode {
    pub const ALL: [ProcessingMode; 3] = [ProcessingMode::Fast8, ProcessingMode::Float16, ProcessingMode::Linear16];
    /// The Settings label.
    pub fn name(self) -> &'static str {
        match self {
            ProcessingMode::Fast8 => "8-bit",
            ProcessingMode::Float16 => "16-bit float",
            ProcessingMode::Linear16 => "16-bit float, linear",
        }
    }
    /// The tooltip under the label.
    pub fn help(self) -> &'static str {
        match self {
            ProcessingMode::Fast8 => "The fastest. Every effect pass and blend is rounded to 8 bits.",
            ProcessingMode::Float16 => {
                "Effects and blends keep 16-bit float precision, and HEVC, AV1 and HDR exports are written \
                 with 10 bits. Uses twice the GPU memory."
            }
            ProcessingMode::Linear16 => {
                "16-bit float, and layers, opacity, scaling and crossfades mix in linear light, as light does. \
                 Fades and soft edges look more natural. The most GPU work."
            }
        }
    }
    /// The HUD's short form.
    pub fn short(self) -> &'static str {
        match self {
            ProcessingMode::Fast8 => "8-bit",
            ProcessingMode::Float16 => "16f",
            ProcessingMode::Linear16 => "16f lin",
        }
    }
    /// Targets are RGBA16F and 10-bit exports read back 16 bits.
    pub fn is_float(self) -> bool {
        self != ProcessingMode::Fast8
    }
    pub fn is_linear(self) -> bool {
        self == ProcessingMode::Linear16
    }
}

/// `guide` as stored by builds before the guides became data: the old enum's variant name.
fn legacy_guide<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s: Option<String> = Option::deserialize(d)?;
    Ok(s.map(|s| {
        match s.as_str() {
            "TikTok" => "tiktok",
            "IgReels" => "ig_reels",
            "YtShorts" => "yt_shorts",
            "IgPost" => "ig_feed",
            "YouTube" => "yt_long",
            other => other,
        }
        .to_string()
    }))
}

/// ws:assistant-pane: the built-in quick prompts (also what "Reset" restores).
pub fn default_assistant_quick() -> Vec<(String, String)> {
    [
        ("Remove silences", "Remove the silent parts of the selected clips (or the whole timeline if nothing is selected). Keep short natural pauses."),
        ("Cut filler words", "Using the transcript, cut filler words (um, uh, like, you know) from the selected clips, cutting between words."),
        ("Caption this", "Transcribe the selected clips (or the timeline) and add subtitles for them."),
        ("Tighten selection", "Tighten the edit in the selection or In/Out range: trim dead air and long pauses without cutting words."),
        ("Add chapter markers", "Add a chapter marker at each topic change, named after the topic, using the transcript."),
    ]
    .iter()
    .map(|(l, p)| (l.to_string(), p.to_string()))
    .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ffmpeg_dir: String::new(),
            ytdlp_dir: String::new(),
            download_dir: String::new(),
            encoder: "auto".into(),
            crf: crate::engine::export::DEFAULT_CRF,
            // "auto" follows `export_speed`; a stored explicit preset (old files: "veryfast") keeps winning
            preset: "auto".into(),
            confirm_overwrite: true,
            lossless_save: false,
            context_menu: true,
            theme: "system".into(),
            decoder: "auto".into(),
            preview_max_width: 1280,
            snap: true,
            timeline_wheel_zoom: true,
            inspector_auto: true,
            status_bar: true,
            radial_menu: true,
            assistant_bubble: true,
            assistant_bubble_small: false,
            auto_close_gaps: false,
            show_library: true,
            show_inspector: true,
            hotkeys: BTreeMap::new(),
            recent_assets: Vec::new(),
            recent_projects: Vec::new(),
            layout: String::new(),
            layout_profiles: Vec::new(),
            curve_presets: Vec::new(),
            motion_presets: Vec::new(),
            effect_presets: Vec::new(),
            templates: Vec::new(),
            text_presets: Vec::new(),
            user_fonts: Vec::new(),
            export_scaler: "lanczos".into(),
            export_resolution: "project".into(),
            mcp_enabled: false,
            mcp_port: 7337,
            gpu: true,
            preview_quality: 100,
            movie_mode: false,
            use_proxies: true,
            proxy_height: 720,
            cache_mb: 0,
            icon_overrides: BTreeMap::new(),
            capture_fps: 30,
            capture_bitrate_kbps: 8000,
            capture_mic: String::new(),
            capture_desktop_audio: true,
            capture_audio: String::new(),
            capture_cursor: true,
            capture_preview: true,
            capture_scale: 100,
            #[cfg(windows)]
            capture_encoder: "x264".into(),
            #[cfg(target_os = "macos")] // every Mac has one, and x264 at a Retina screen's size is a fan at full speed
            capture_encoder: "gpu".into(),
            capture_tracks: crate::engine::capture::default_tracks(),
            capture_bin: "Recordings".into(),
            capture_auto_import: true,
            capture_name: "screen-{time}".into(),
            capture_hide: false,
            #[cfg(windows)]
            capture_stop_hotkey: "Ctrl+Shift+F9".into(),
            #[cfg(target_os = "macos")] // beside the system's own ⌘⇧3 / 4 / 5, and no fn key
            capture_stop_hotkey: "Cmd+Shift+9".into(),
            capture_folds: BTreeMap::new(),
            capture_on_blur: false,
            capture_dir: String::new(),
            // ---- parity-webcam ----
            cam_device: String::new(),
            cam_format: String::new(),
            cam_mirror: false,
            cam_bubble: false,
            cam_bubble_size: 280,
            cam_bubble_corner: "br".into(),
            snapshot_delay: 0,
            voice_device: String::new(),
            voice_channels: 1,
            frame_resolution: "project".into(),
            frame_format: "png".into(),
            frame_quality: 92,
            effect_thumb_image: String::new(),
            palette: default_palette(),
            whisper_dir: String::new(),
            transcribe_model: String::new(),
            audio_visualizer: true,
            audio_visualizer_style: String::new(),
            visualizer_style: String::new(),
            visualizer_look: Default::default(), // ws:player-visualizer-look
            guide: None,
            project_templates: Vec::new(),
            ui_look: "aero".into(),
            aero_migrated: true,
            bg_image: String::new(),
            bg_tint: [0, 0, 0, 120],
            bg_blur: 0,
            panel_opacity: 255,
            // ---- ws:registries-schema-hooks ----
            layout_mode: "dynamic".into(),
            onboarded: false,
            one_window: false,
            pages_page: String::new(),
            autosave_secs: 30,
            // ---- ws:size-diet ----
            window_rect: None,
            start_maximized: true,
            last_seen_version: String::new(),
            last_gpu: String::new(),
            // ---- ws:split-god-files ----
            // ---- ws:audio-analysis ----
            duck_depth_db: -12.0,
            duck_ramp_ms: 200,
            beat_thr: 1.6,
            // ---- ws:audio-dsp-automation ----
            // ---- ws:color-engine ----
            lut_dirs: Vec::new(),
            // ---- ws:command-palette ----
            ui_scale: 1.0,
            keymap_preset: "Simple Editor".into(),
            palette_recent: Vec::new(),
            // ---- ws:forgiveness ----
            lock_warn: true,
            // ---- forum-crash ----
            compat_graphics: false,
            // ---- ws:player-rate-loop ----
            audio_scrub: true,
            preroll_secs: 2.0,
            // ---- ws:play-gate ----
            buffer_before_play: true,
            // ---- ws:snap-engine ----
            snap_markers: true,
            linked_selection: true,
            // ---- ws:trim-model ----
            // ---- ws:canvas-handles-monitor ----
            hover_preview: true,
            canvas_snap: true,
            guides_keep_aspect: true,
            // ---- ws:export-deliver ----
            export_presets: crate::engine::export::default_export_presets(),
            last_export: None,
            loudnorm: default_loudnorm(),
            export_user_presets: Vec::new(),
            export_folds: BTreeMap::new(),
            // ---- ws:inspector-gallery ----
            inspector_folds: BTreeMap::new(),
            caption_presets: Vec::new(),
            gallery_tab: "Looks".into(),
            gallery_audio: false,
            gallery_audio_tab: String::new(),
            transition_skip_existing: false,
            // ---- ws:layout-modes-onboarding ----
            workspace: "Edit".into(),
            home_screen: true,
            // ---- ws:home-page ----
            home_page: true,
            // ---- ws:media-library ----
            // "tags" too, so a fresh install's rows look exactly as they did before columns existed
            library_columns: vec!["kind".into(), "duration".into(), "tags".into()],
            // ---- ws:source-monitor ----
            // ---- ws:timeline-trim-gestures ----
            // ---- ws:transcript-captions ----
            filler_words: crate::engine::transcribe::FILLER_WORDS.iter().map(|s| s.to_string()).collect(),
            filler_pad_ms: 120,
            // ---- ws:addon-voice ----
            tts_engine: Default::default(),
            tts_voices: Default::default(),
            tts_speed: 1.0,
            tts_pitch: 0.0,
            tts_intensity: 0.5,
            // ---- ws:pro-monitor ----
            trim_view: false,
            scopes: Vec::new(),
            // ---- ws:pro-timeline ----
            timeline_views: vec![
                TimelineView {
                    name: "Detailed".into(),
                    waves: true,
                    thumbs: true,
                    keys: true,
                    clip_text: true,
                    row_h: 64.0,
                },
                TimelineView {
                    name: "Compact".into(),
                    waves: false,
                    thumbs: false,
                    keys: false,
                    clip_text: true,
                    row_h: 32.0,
                },
            ],
            boring_thr: default_boring_thr(),
            overview: false,
            timeline_waveform: default_waveform(),
            // ---- ws:text-titles ----
            // ---- ws:docs-refresh ----
            // ---- ws:jobs-panel ----
            jobs_auto_reveal: true,
            // ---- ws:pages ----
            page: String::new(),
            track_kinds: BTreeMap::new(),
            pages: crate::ui::layout::PAGES.iter().map(|p| p.to_string()).collect(),
            hidden_pages: default_hidden_pages(),
            page_layouts: BTreeMap::new(),
            panels_locked: false,
            page_defaults: BTreeMap::new(),
            // ---- ws:timeline-surface ----
            // ---- ws:viewer-surface ----
            tool_rail_hidden: false,
            hidden_tools: Vec::new(),
            // ---- ws:library-surface ----
            // ---- ws:inspector-surface ----
            // ---- ws:side-panels ----
            // ---- ws:keys-actions ----
            // ---- ws:keyframe-blocks ----
            key_blocks: Vec::new(),
            // ---- ws:animator ----
            animate_page: false,
            anim_hidden_props: Vec::new(),
            anim_folded: Vec::new(),
            // ---- ws:beat-aligner ----
            beat_latency_ms: 0.0,
            audio_delay_ms: 0,
            // ---- ws:perf-baseline ----
            // ---- ws:pro-schema ----
            hud: false,
            assistant_backend: "claude".into(),
            assistant_command: String::new(),
            assistant_model: String::new(),
            assistant_effort: String::new(),
            voice_autosend: false,
            export_audio: "mix".into(),
            export_stem_by: "track".into(),
            export_speed: "balanced".into(),
            export_smart_render: false,
            // ---- ws:export-size ----
            export_target_mb: 0.0,
            export_defaults_v: EXPORT_DEFAULTS_V,
            // ---- ws:play-decode-path ----
            // ---- ws:play-render-thread ----
            // ---- ws:play-source-monitor ----
            // ---- ws:export-audio-tracks ----
            // ---- ws:export-encoders ----
            // ---- ws:export-pipeline ----
            // ---- ws:interchange ----
            // ---- ws:assistant-pane ----
            assistant_quick: default_assistant_quick(),
            assistant_guard: true,
            mcp_perms: BTreeMap::new(),
            mcp_client_mode: Default::default(),
            page_zoom_megapixels: 16.0,
            assistant_key_env: "OPENAI_API_KEY".into(),
            assistant_sessions: BTreeMap::new(),
            assistant_follow: true,
            // ---- ws:mcp-context ----
            // ---- ws:transcribe-islands ----
            // ---- ws:voice-input ----
            // ---- ws:docs-release ----
            // ---- ws:html-layer ----
            html_editor: String::new(),
            html_render_window_secs: 10.0,
            // ---- ws:shader-library ----
            // ---- ws:skills ----
            skills_migrated: false,
            skills_accepted: BTreeMap::new(),
            skills_recent: Vec::new(),
            // ---- ws:online-library ----
            library_url: "https://raw.githubusercontent.com/KashTheKing/simple-editor/main/library".into(),
            library_dir: String::new(),
            library_online: false,
            gallery_used: Default::default(),
            // ---- ws:social-guides ----
            platform: "tiktok".into(),
            guide_mode: "safe".into(),
            guide_device: "iphone".into(),
            guide_worst: false,
            guide_render: false,
            guide_view: "default".into(),
            export_guide: false,
            export_captions: None,
            social_profiles: Vec::new(),
            social_active: BTreeMap::new(),
            // ---- ws:cache-budget ----
            cache_disk_gb: 30,
            // ---- ws:neutral-web ----
            cache_folder: String::new(),
            cache_move_from: String::new(),
            web_browser: String::new(),
            // ---- ws:panels-multiscreen ----
            screen_mode: 1,
            screens_answered: 0,
            screen_layouts: BTreeMap::new(),
            audio_layout_offered: false,
            // ---- ws:device-emulator ----
            emulator: BTreeMap::new(),
            match_import: true, // ws:project-color-fps
            footage_proxies: 0, // ws:mixed-footage
            metadata_presets: Vec::new(), // ws:player-metadata
            // ---- ws:forum-export ----
            export_mpx_rate: 0.0,
            export_tile_by_project: BTreeMap::new(),
            timeline_header_w: 0.0, // ws:forum-ui
            clear_borders: false,
            playhead_w: 0.0,
            // ---- ws:addon-faster-whisper ----
            transcribe_engine: String::new(),
            transcribe_align: true,
            // ---- ws:gallery-stock ----
            stock_off: Vec::new(),
            stock_on: Vec::new(),
            stock_in_project: true,
            stock_preview: true,
            // ---- feat/reference-clips ----
            giphy_key: String::new(),
            tenor_key: String::new(),
            reference_note_seen: false,
            reference_transcribe: true,
            scripts_external: false, // feat/scripts-editor
            // ---- ws:parity-editing ----
            time_format: "smpte".into(),
            export_chapters: true,
            export_subtitle_track: false, // ws:parity-formats
            preview_overlay: Default::default(), // ws:parity-preview-tools
            // ---- ws:parity-io ----
            gpu_adapter: String::new(),
            export_full_range: false,
            shuttle: true,
            shuttle_buttons: crate::engine::shuttle::default_buttons(),
            stream_urls: Vec::new(),
            processing_mode: ProcessingMode::Fast8, // ws:parity-color-pipeline
            keep_controls: false,                   // usability
        }
    }
}

/// `Settings.cache_folder` as applied (None = the default): a process global so `cache_dir()` stays a
/// plain function every cache module can call.
static CACHE_FOLDER: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

// ---- ws:export-size ----
/// Bumped when the shipped export quality defaults change (see `migrate_export_defaults`).
pub const EXPORT_DEFAULTS_V: u32 = 1;

impl Settings {
    /// Target size in bytes when the Target size field is on.
    pub fn export_target_bytes(&self) -> Option<u64> {
        (self.export_target_mb > 0.0).then(|| (self.export_target_mb * 1_000_000.0) as u64)
    }

    /// v0 -> v1: the old defaults (CRF 18 everywhere, 20 for the vertical/square tiles) made NVENC
    /// exports 5x bigger than needed. Values still at the old shipped number move to the new default;
    /// anything the user changed stays.
    pub fn migrate_export_defaults(&mut self) {
        if self.export_defaults_v >= EXPORT_DEFAULTS_V {
            return;
        }
        if self.crf == 18 {
            self.crf = crate::engine::export::DEFAULT_CRF;
        }
        let shipped = crate::engine::export::default_export_presets();
        for p in &mut self.export_presets {
            let old = if p.name.starts_with("YouTube") { 18 } else { 20 };
            if let Some(new) = shipped.iter().find(|n| n.name == p.name).filter(|_| p.crf == old) {
                p.crf = new.crf;
            }
        }
        self.export_defaults_v = EXPORT_DEFAULTS_V;
    }

    /// Every export preset card in order: built-ins, platform tiles, the user's own.
    pub fn all_export_presets(&self) -> Vec<crate::engine::export::ExportPreset> {
        crate::engine::export::all_export_presets(&self.export_presets, &self.export_user_presets)
    }

    /// An export preset by name (case-insensitive), wherever it lives - what the Export pane, Quick
    /// Export and the `export.*` tools look presets up with.
    pub fn export_preset(&self, name: &str) -> Option<crate::engine::export::ExportPreset> {
        use crate::engine::export::{PRESET_MAX_QUALITY, PRESET_MAX_QUALITY_OLD};
        let name = if name == PRESET_MAX_QUALITY_OLD { PRESET_MAX_QUALITY } else { name };
        self.all_export_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// This page's (show video, show audio) timeline rows: the Audio page hides video by default.
    pub fn track_kinds(&self) -> (bool, bool) {
        self.track_kinds.get(&self.page).copied().unwrap_or((self.page != "Audio", true))
    }

    /// Show or hide one track kind on this page. False (nothing changes) if it would hide both kinds.
    pub fn set_track_kind(&mut self, video: bool, show: bool) -> bool {
        let (mut v, mut a) = self.track_kinds();
        *(if video { &mut v } else { &mut a }) = show;
        if !(v || a) {
            return false;
        }
        self.track_kinds.insert(self.page.clone(), (v, a));
        true
    }

    /// %APPDATA%\SimpleEditor
    pub fn dir() -> PathBuf {
        #[cfg(test)]
        if let Some(d) = TEST_DIR.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return d;
        }
        let base = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| os_library("Application Support")).unwrap_or_else(|| PathBuf::from("."));
        base.join(APP_DIR)
    }
    /// A dev build's first launch: copy the release's settings.json over once, so it starts set up like
    /// the user's real install (caches, add-ons, autosaves and projects stay separate). Release: no-op.
    pub fn seed_dev_from_release() {
        if !cfg!(debug_assertions) || cfg!(test) {
            return;
        }
        let dev = Self::path();
        let Some(base) = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| os_library("Application Support")) else { return };
        let release = base.join("SimpleEditor").join("settings.json");
        if !dev.exists() && release.is_file() {
            let _ = std::fs::create_dir_all(Self::dir());
            let _ = std::fs::copy(&release, &dev);
        }
    }
    /// The cache folder (html renders, pre-render, proxies, peaks, models, library cache): the one
    /// picked in Settings ▸ General ▸ Cache folder, else `default_cache_dir()`. Every cache path is
    /// built from this (a test greps `src/` for any other).
    pub fn cache_dir() -> PathBuf {
        CACHE_FOLDER.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(Self::default_cache_dir)
    }
    /// %LOCALAPPDATA%\SimpleEditor\cache
    pub fn default_cache_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| os_library("Caches")).unwrap_or_else(Self::dir);
        base.join(APP_DIR).join("cache")
    }
    /// Point `cache_dir()` at `folder` ("" = the default) from now on, for this whole process.
    pub fn set_cache_folder(folder: &str) {
        let f = folder.trim();
        *CACHE_FOLDER.write().unwrap_or_else(|e| e.into_inner()) = (!f.is_empty()).then(|| PathBuf::from(f));
    }
    /// ---- ws:forgiveness ----
    /// %LOCALAPPDATA%\SimpleEditor\autosave (rolling per-project backups; see `ui::app::autosave`).
    /// Deliberately under %LOCALAPPDATA%, not the roaming %APPDATA% `dir()` - these can be multi-MB.
    pub fn autosave_dir() -> PathBuf {
        // (macOS may empty ~/Library/Caches: backups never go there)
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| os_library("Application Support")).unwrap_or_else(Self::dir);
        base.join(APP_DIR).join("autosave")
    }
    pub fn path() -> PathBuf {
        Self::dir().join("settings.json")
    }
    /// Parses `settings.json`; on a parse failure, best-effort renames it to `settings.json.bad` (so
    /// the corrupt file isn't silently overwritten by the next save) and returns
    /// `(Self::default(), Some(reason))`. A MISSING file (first run) is not an error: `(default, None)`.
    fn load_inner() -> (Self, Option<String>) {
        #[allow(unused_mut)]
        let (mut s, bad) = Self::load_from(&Self::path());
        // (a test never touches the real gallery folder)
        #[cfg(not(test))]
        crate::engine::gallery_sync::load_into(&mut s, &crate::engine::gallery::root());
        (s, bad)
    }
    /// The actual quarantine logic, over an explicit path - split out so a test can point it at a temp
    /// file instead of the real %APPDATA%\SimpleEditor\settings.json.
    fn load_from(path: &std::path::Path) -> (Self, Option<String>) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return (Self::default(), None); // no file yet - first run, not corruption
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(mut s) => {
                s.rename_cut_page();
                s.migrate_export_defaults();
                if !s.aero_migrated {
                    s.ui_look = look_now(&s.ui_look, false).into();
                    s.aero_migrated = true;
                    s.rename_panes();
                    s.color_strip();
                }
                (s, None)
            }
            Err(e) => {
                let bad = path.with_extension("json.bad");
                let _ = std::fs::rename(path, &bad);
                (Self::default(), Some(e.to_string()))
            }
        }
    }
    /// ws:simplicity (change 35) gave some panes plain names; an icon the user picked for one is kept under its name.
    fn rename_panes(&mut self) {
        for (old, new) in [("Platform Emulator", "Device Preview"), ("Rendering", "Export Progress"), ("Project Context", "Project Notes"), ("Find a Reference", "References")] {
            if let Some(icon) = self.icon_overrides.remove(&format!("pane.{old}")) {
                self.icon_overrides.entry(format!("pane.{new}")).or_insert(icon);
            }
        }
    }
    /// ws:simplicity (change 42): the Color page as it was last left, if nobody rearranged its bottom row.
    fn color_strip(&mut self) {
        let now = (self.page == "Color").then_some(&mut self.layout);
        for json in now.into_iter().chain(self.page_layouts.get_mut("Color")) {
            if let Some(new) = crate::ui::layout::Layout::color_strip(json) {
                *json = new;
            }
        }
    }
    /// The "Cut" page was renamed "Plan": carry the page list, the current page and the saved
    /// arrangements over so nobody loses their layout.
    pub fn rename_cut_page(&mut self) {
        for p in &mut self.pages {
            if p == "Cut" {
                *p = "Plan".into();
            }
        }
        if self.page == "Cut" {
            self.page = "Plan".into();
        }
        for map in [&mut self.page_layouts, &mut self.page_defaults] {
            if let Some(v) = map.remove("Cut") {
                map.entry("Plan".into()).or_insert(v);
            }
        }
    }
    /// Unchanged signature (`src/engine/transcribe.rs:46` is a real second caller) - now quarantines a
    /// corrupt file as a side effect of factoring `load_inner` out, for free.
    pub fn load() -> Self {
        Self::load_inner().0
    }
    /// Only new public surface: used solely by `App::new` so it can toast the quarantine reason.
    pub fn load_reporting() -> (Self, Option<String>) {
        Self::load_inner()
    }
    /// Writes a temp file then renames, so a failed write can't destroy the previous settings.
    pub fn save(&self) {
        let gen = SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        self.write_out(gen);
    }

    /// ws:page-switch-freeze: `save` off the calling thread, for the UI paths that must not wait on the
    /// disk (switching pages: a busy or sleeping drive held the first frame of the new page 40-300 ms).
    /// The newest save wins: one queued here is dropped if any later `save` / `save_async` came first.
    pub fn save_async(&self) {
        let gen = SAVE_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let snapshot = self.clone();
        if std::thread::Builder::new().name("settings-save".into()).spawn(move || snapshot.write_out(gen)).is_err() {
            self.write_out(gen);
        }
    }

    /// A `save_async` has not reached the disk yet (the app is closing: `save` now instead).
    pub fn save_pending() -> bool {
        SAVE_DONE.load(std::sync::atomic::Ordering::SeqCst) != SAVE_GEN.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn write_out(&self, gen: u64) {
        // one writer at a time (they share the temp file), and only the newest save's contents land
        let _one = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if SAVE_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
            return;
        }
        SAVE_DONE.store(gen, std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        crate::engine::gallery_sync::mirror(self, &crate::engine::gallery::root());
        let _ = std::fs::create_dir_all(Self::dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let tmp = Self::dir().join("settings.json.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(tmp, Self::path());
            }
        }
    }
    pub fn now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    /// Record a media file as recently used (most recent first; pinned entries first; capped).
    /// Keeps the entry's tags/label/pin if it already existed.
    pub fn touch_recent(&mut self, path: &str) {
        let existing = self.recent_assets.iter().position(|r| r.path.eq_ignore_ascii_case(path));
        let mut entry = existing.map(|i| self.recent_assets.remove(i)).unwrap_or_default();
        entry.path = path.to_string();
        entry.last_used = Self::now();
        self.recent_assets.insert(0, entry);
        self.sort_recent();
        // evict oldest unpinned beyond the cap
        let mut n = self.recent_assets.len();
        while n > 200 {
            if let Some(i) = self.recent_assets.iter().rposition(|r| !r.pinned) {
                self.recent_assets.remove(i);
                n -= 1;
            } else {
                break;
            }
        }
    }
    pub fn remove_recent(&mut self, path: &str) {
        self.recent_assets.retain(|r| !r.path.eq_ignore_ascii_case(path));
    }
    /// Pinned first, then most recently used.
    pub fn sort_recent(&mut self) {
        self.recent_assets.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_used.cmp(&a.last_used)));
    }
    pub fn touch_recent_project(&mut self, path: &str) {
        self.recent_projects.retain(|r| !r.eq_ignore_ascii_case(path));
        self.recent_projects.insert(0, path.to_string());
        self.recent_projects.truncate(20);
    }
}

/// A test that builds a whole `App` points `Settings::dir()` here for its duration (a scratch folder),
/// so it never reads or writes the real profile.
#[cfg(test)]
pub static TEST_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The look a settings file means: "cozy" from before Aero was there (`migrated` not set) is Aero now, once. The
/// player reads the file by itself, maybe before the editor has saved it.
pub fn look_now(look: &str, migrated: bool) -> &str {
    if !migrated && matches!(look, "" | "cozy") {
        "aero"
    } else {
        look
    }
}

/// The pages a first start keeps off the page bar: four pages, each one clear task (Edit, Color, Audio,
/// Export). See `Settings::hidden_pages`.
fn default_hidden_pages() -> Vec<String> {
    ["Media", "Plan", "Animate"].iter().map(|p| p.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- ws:export-size ----
    #[test]
    fn old_export_defaults_migrate_once_and_keep_user_choices() {
        use crate::engine::export::DEFAULT_CRF;
        let tiles = |crf_yt: u32, crf_short: u32| {
            serde_json::json!([
                {"name": "YouTube 1080p", "ext": "mp4", "width": 1920, "height": 1080, "crf": crf_yt, "loudnorm": true},
                {"name": "Shorts / Reels / TikTok", "ext": "mp4", "width": 1080, "height": 1920, "crf": crf_short, "loudnorm": true}
            ])
        };
        let old = serde_json::json!({"crf": 18, "export_presets": tiles(18, 20)}).to_string();
        let mut s: Settings = serde_json::from_str(&old).unwrap();
        assert_eq!(s.export_defaults_v, 0, "a file from before the field reads as v0");
        s.migrate_export_defaults();
        assert_eq!(s.crf, DEFAULT_CRF);
        assert_eq!((s.export_presets[0].crf, s.export_presets[1].crf), (DEFAULT_CRF - 2, DEFAULT_CRF));
        // a user's own numbers stay, and it only ever runs once
        let mine = serde_json::json!({"crf": 26, "export_presets": tiles(17, 30)}).to_string();
        let mut s: Settings = serde_json::from_str(&mine).unwrap();
        s.migrate_export_defaults();
        assert_eq!((s.crf, s.export_presets[0].crf, s.export_presets[1].crf), (26, 17, 30));
        s.crf = 18;
        s.migrate_export_defaults();
        assert_eq!(s.crf, 18, "v1 never migrates again");
        assert_eq!(Settings::default().export_defaults_v, EXPORT_DEFAULTS_V);
        assert_eq!(Settings::default().export_target_bytes(), None);
        let t = Settings { export_target_mb: 50.0, ..Settings::default() };
        assert_eq!(t.export_target_bytes(), Some(50_000_000));
    }

    /// ws:neutral-web: Settings ▸ General ▸ Cache folder only works if every cache path is built from
    /// `Settings::cache_dir()`: no other file may spell out the cache folder itself.
    #[test]
    fn every_cache_path_goes_through_cache_dir() {
        fn walk(d: &std::path::Path, bad: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, bad);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("settings.rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let code: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
                    let own_folder = code.iter().any(|l| l.contains("LOCALAPPDATA")) && code.iter().any(|l| l.contains("\"SimpleEditor\")"));
                    for l in &code {
                        if l.contains(".join(\"cache\")") || (own_folder && l.contains("LOCALAPPDATA")) {
                            bad.push(format!("{}: {}", p.display(), l.trim()));
                        }
                    }
                }
            }
        }
        let mut bad = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad);
        assert!(bad.is_empty(), "build cache paths from Settings::cache_dir():\n{}", bad.join("\n"));
        assert_eq!(Settings::cache_dir(), Settings::default_cache_dir(), "tests never move the cache");
    }

    #[test]
    fn recent_keeps_tags_and_pins() {
        let mut s = Settings::default();
        s.touch_recent("a.mp4");
        s.recent_assets[0].tags.push("x".into());
        s.recent_assets[0].pinned = true;
        s.touch_recent("b.mp4");
        s.touch_recent("A.MP4"); // same file, case-insensitive
        assert_eq!(s.recent_assets.len(), 2);
        assert_eq!(s.recent_assets[0].path, "A.MP4");
        assert!(s.recent_assets[0].pinned && s.recent_assets[0].tags == vec!["x"]);
        s.remove_recent("b.mp4");
        assert_eq!(s.recent_assets.len(), 1);
    }

    #[test]
    fn effect_thumb_image_round_trips() {
        assert!(Settings::default().effect_thumb_image.is_empty(), "empty = the embedded default");
        let mut s = Settings::default();
        s.effect_thumb_image = r"C:\pics\stock.png".into();
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.effect_thumb_image, s.effect_thumb_image);
        // an old settings file without the field still loads, back to the default
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.effect_thumb_image.is_empty());
    }

    // ---- ws:parity-color-pipeline ----
    #[test]
    fn processing_mode_defaults_to_8_bit_and_round_trips() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.processing_mode, ProcessingMode::Fast8, "old settings files stay on the fast path");
        assert!(!old.processing_mode.is_float() && !old.processing_mode.is_linear());
        for m in ProcessingMode::ALL {
            let mut s = Settings::default();
            s.processing_mode = m;
            let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back.processing_mode, m);
            assert!(!m.name().is_empty() && !m.help().is_empty() && !m.short().is_empty());
        }
        assert!(ProcessingMode::Float16.is_float() && !ProcessingMode::Float16.is_linear());
        assert!(ProcessingMode::Linear16.is_float() && ProcessingMode::Linear16.is_linear());
        let v = serde_json::to_value(ProcessingMode::Linear16).unwrap();
        assert_eq!(v, serde_json::json!("Linear16"), "stored by name, so settings.set takes the name");
    }

    // ---- ws:forgiveness ----
    #[test]
    fn corrupt_settings_are_quarantined_not_overwritten() {
        let path = std::env::temp_dir().join(format!("se-settings-test-{}.json", std::process::id()));
        let bad = path.with_extension("json.bad");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bad);

        let default_json = serde_json::to_string(&Settings::default()).unwrap();
        std::fs::write(&path, "{ not valid json").unwrap();
        let (s, reason) = Settings::load_from(&path);
        assert_eq!(serde_json::to_string(&s).unwrap(), default_json);
        assert!(reason.is_some(), "a parse failure must report a reason");
        assert!(!path.exists(), "the corrupt file must be moved out of the way");
        assert!(bad.exists(), "…to settings.json.bad");

        // a second load (nothing left at `path`) is just a fresh-install default - no re-corruption
        let (s2, reason2) = Settings::load_from(&path);
        assert_eq!(serde_json::to_string(&s2).unwrap(), default_json);
        assert!(reason2.is_none());

        let _ = std::fs::remove_file(&bad);
    }

    #[test]
    fn palette_override_round_trips() {
        assert_eq!(Settings::default().palette, default_palette(), "GitHub Dark out of the box");
        let mut s = Settings::default();
        s.palette.mode = "custom".into();
        s.palette.accent = Some([200, 30, 40]);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.palette, s.palette);
        // an old settings file without the field still loads, to the default (GitHub Dark)
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.palette, default_palette());
    }

    #[test]
    fn look_and_background_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.ui_look, "aero");
        assert!(!old.aero_migrated, "an old file is offered Aero once on load");
        assert!(old.bg_image.is_empty());
        assert_eq!(old.panel_opacity, 255);
        let mut s = Settings::default();
        s.ui_look = "sharp".into();
        s.bg_image = r"C:\pics\bg.jpg".into();
        s.bg_tint = [10, 20, 30, 90];
        s.bg_blur = 8;
        s.panel_opacity = 180;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(
            (back.ui_look, back.bg_image, back.bg_tint, back.bg_blur, back.panel_opacity),
            (s.ui_look, s.bg_image, s.bg_tint, s.bg_blur, s.panel_opacity)
        );
    }

    /// The settings of a build before Aero, on any system: they open in Aero once, and Cozy picked after that stays.
    #[test]
    fn an_older_files_look_moves_to_aero_once() {
        let path = std::env::temp_dir().join(format!("se-aero-{}.json", std::process::id()));
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        let o = old.as_object_mut().unwrap();
        for k in ["aero_migrated", "hidden_pages", "timeline_wheel_zoom", "status_bar", "radial_menu"] {
            assert!(o.remove(k).is_some(), "{k}");
        }
        o.insert("ui_look".into(), "cozy".into());
        o.insert("theme".into(), "dark".into());
        o.insert("icon_overrides".into(), serde_json::json!({"pane.Rendering": "star"}));
        let load = |v: &serde_json::Value| {
            std::fs::write(&path, v.to_string()).unwrap();
            Settings::load_from(&path).0
        };
        let mut s = load(&old);
        assert_eq!((s.ui_look.as_str(), s.aero_migrated), ("aero", true));
        assert_eq!(s.hidden_pages, ["Media", "Plan", "Animate"]);
        assert!(s.timeline_wheel_zoom && s.status_bar && s.radial_menu);
        assert_eq!(s.icon_overrides.get("pane.Export Progress").map(String::as_str), Some("star"));
        s.ui_look = "cozy".into();
        assert_eq!(load(&serde_json::to_value(&s).unwrap()).ui_look, "cozy");
        old["ui_look"] = "sharp".into();
        assert_eq!(load(&old).ui_look, "sharp", "a look somebody chose stays");
        let _ = std::fs::remove_file(&path);
        assert_eq!((look_now("cozy", false), look_now("cozy", true), look_now("", false)), ("aero", "cozy", "aero"));
    }

    #[test]
    fn window_rect_and_version_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.window_rect, None, "no persistence feature yet = never moved");
        assert!(old.last_seen_version.is_empty(), "empty = nothing seen yet");
        let mut s = Settings::default();
        s.window_rect = Some([10, 20, 1400, 860]);
        s.last_seen_version = "0.2.0".into();
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.window_rect, s.window_rect);
        assert_eq!(back.last_seen_version, s.last_seen_version);
    }

    #[test]
    fn audio_scrub_and_preroll_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.audio_scrub, "default on");
        assert_eq!(old.preroll_secs, 2.0);
        let mut s = Settings::default();
        s.audio_scrub = false;
        s.preroll_secs = 0.5;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.audio_scrub, s.audio_scrub);
        assert_eq!(back.preroll_secs, s.preroll_secs);
    }

    // ---- ws:canvas-handles-monitor ----
    #[test]
    fn track_kinds_default_per_page_and_never_both_hidden() {
        let mut s = Settings::default();
        for (page, want) in [("Edit", (true, true)), ("Color", (true, true)), ("Audio", (false, true))] {
            s.page = page.into();
            assert_eq!(s.track_kinds(), want, "{page}");
        }
        assert!(!s.set_track_kind(false, false), "Audio page: hiding audio too would hide both");
        assert_eq!(s.track_kinds(), (false, true));
        assert!(s.set_track_kind(true, true) && s.set_track_kind(false, false));
        assert_eq!(s.track_kinds(), (true, false));
        s.page = "Edit".into();
        assert_eq!(s.track_kinds(), (true, true), "per page: Audio's choice stays on Audio");
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.track_kinds.get("Audio"), Some(&(true, false)));
    }

    #[test]
    fn hover_preview_and_canvas_snap_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.hover_preview && old.canvas_snap, "both default on");
        assert!(old.snap && !old.auto_close_gaps, "snapping on, auto close gaps off by default");
        let mut s = Settings::default();
        s.hover_preview = false;
        s.canvas_snap = false;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!back.hover_preview && !back.canvas_snap);
    }

    #[test]
    fn theme_file_round_trips() {
        let tf = ThemeFile {
            name: "Mine".into(),
            theme: "dark".into(),
            ui_look: "cozy".into(),
            palette: crate::theme::preset("Dracula").unwrap(),
            bg_image: r"C:\pics\bg.jpg".into(),
            bg_tint: [10, 20, 30, 90],
            bg_blur: 6,
            panel_opacity: 200,
        };
        let back: ThemeFile = serde_json::from_str(&serde_json::to_string(&tf).unwrap()).unwrap();
        assert_eq!(back, tf);
        // an old theme file without the background fields still loads with sane defaults
        let old: ThemeFile = serde_json::from_str("{}").unwrap();
        assert_eq!(old.panel_opacity, 255);
    }

    // ---- ws:command-palette ----
    #[test]
    fn command_palette_settings_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.ui_scale, 1.0);
        assert_eq!(old.keymap_preset, "Simple Editor");
        assert!(old.palette_recent.is_empty());
        let mut s = Settings::default();
        s.ui_scale = 1.25;
        s.keymap_preset = "Premiere".into();
        s.palette_recent = vec!["command_palette".into(), "pane.Library".into()];
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.ui_scale, s.ui_scale);
        assert_eq!(back.keymap_preset, s.keymap_preset);
        assert_eq!(back.palette_recent, s.palette_recent);
    }

    // ---- ws:export-deliver ----
    /// A settings.json from before this workstream (no `export_presets` / `loudnorm` / `last_export`
    /// keys) backfills the 4 tiles and loudnorm=true - never `[]` / false.
    #[test]
    fn settings_backfill_on_upgrade() {
        let old: Settings = serde_json::from_str(r#"{"crf": 20, "theme": "dark"}"#).unwrap();
        assert_eq!(old.export_presets, crate::engine::export::default_export_presets());
        assert_eq!(old.export_presets.len(), 4);
        assert!(old.loudnorm);
        assert_eq!(old.last_export, None);
        assert_eq!(old.crf, 20, "the keys that WERE there still load");
        // an explicit choice round-trips (a user who turned it off, or edited the tiles, keeps that)
        let mut s = Settings::default();
        s.loudnorm = false;
        s.export_presets.truncate(1);
        s.last_export = Some(ExportPresetRef::Custom { ext: "webm".into(), width: 640, height: 360 });
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(!back.loudnorm);
        assert_eq!(back.export_presets.len(), 1);
        assert_eq!(back.last_export, s.last_export);
    }

    // ---- ws:layout-modes-onboarding ----
    #[test]
    fn layout_mode_settings_round_trip() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.home_screen, "default on");
        assert_eq!(old.layout_mode, "dynamic");
        assert!(!old.onboarded, "a settings file without the flag sees the welcome once");
        let mut s = Settings::default();
        s.home_screen = false;
        s.layout_mode = "granular".into();
        s.onboarded = true;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!((back.home_screen, back.layout_mode.as_str(), back.onboarded), (false, "granular", true));
    }

    // ---- ws:pages ----
    /// The pages fields round-trip; the legacy workspace name is read but never written back.
    #[test]
    fn page_settings_round_trip() {
        let old: Settings = serde_json::from_str(r#"{"workspace": "Deliver"}"#).unwrap();
        assert_eq!((old.page.as_str(), old.workspace.as_str()), ("", "Deliver"), "a pre-pages file");
        assert_eq!(old.pages, crate::ui::layout::PAGES, "an older file gets the six built-ins");
        assert!(old.page_layouts.is_empty() && old.page_defaults.is_empty() && !old.panels_locked);
        // the locked-by-default build's opt-in is ignored: everyone starts unlocked
        let locked_build: Settings = serde_json::from_str(r#"{"panels_unlocked": false}"#).unwrap();
        assert!(!locked_build.panels_locked);
        let mut s = old;
        s.page = "Color".into();
        s.page_layouts.insert("Edit".into(), "{}".into());
        s.page_defaults.insert("Cut".into(), "[]".into());
        s.panels_locked = true;
        s.pages = vec!["Color".into(), "Mine".into()];
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("\"workspace\""), "the legacy name is not written back");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!((back.page.as_str(), back.panels_locked), ("Color", true));
        assert_eq!(back.page_layouts.get("Edit").map(String::as_str), Some("{}"));
        assert_eq!(back.page_defaults.get("Cut").map(String::as_str), Some("[]"));
        assert_eq!(back.pages, ["Color", "Mine"], "order and custom pages persist");
    }
}

impl Settings {
    /// The screen recorder's audio choice (an unset or unknown value is system audio).
    pub fn capture_audio_mode(&self) -> crate::engine::capture::AudioMode {
        crate::engine::capture::AudioMode::from_key(self.capture_audio.trim()).unwrap_or_default()
    }
}

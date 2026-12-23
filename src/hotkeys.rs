//! Keyboard shortcuts: a fixed list of actions, default bindings, user overrides (stored in Settings),
//! and per-frame polling. Tool selection (the `Action::Tool*` entries below) lives here too, fully
//! rebindable; `ui::tools::handle_hotkeys` polls its own binding for each one and sets the active tool
//! directly, since the tool strip owns that state. Every poll matches modifiers EXACTLY (`consume_exact`),
//! so K never fires from Shift+K. Only Shift+S (cycling the shape tools) stays hardcoded in `ui::tools`,
//! ahead of everything here.
//! Mouse modifiers (Ctrl+Scroll zoom, Alt+Scroll track height, Shift+Scroll pan) are fixed and not part
//! of this table.

use crate::settings::Settings;
use crate::ui::Keyboard;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use std::collections::HashMap;

macro_rules! actions {
    ($($v:ident => $id:literal, $label:literal, $sc:expr;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Action { $($v),* }
        impl Action {
            pub const ALL: &'static [Action] = &[$(Action::$v),*];
            /// Stable id used in settings.json.
            pub fn id(self) -> &'static str { match self { $(Action::$v => $id),* } }
            pub fn label(self) -> &'static str { match self { $(Action::$v => $label),* } }
            #[cfg(windows)]
            pub fn default_shortcut(self) -> Option<KeyboardShortcut> { match self { $(Action::$v => $sc),* } }
            /// The table's own default, before `mac::keys::default_shortcut` has its say.
            #[cfg(target_os = "macos")]
            pub fn windows_shortcut(self) -> Option<KeyboardShortcut> { match self { $(Action::$v => $sc),* } }
            #[cfg(target_os = "macos")]
            pub fn default_shortcut(self) -> Option<KeyboardShortcut> {
                crate::mac::keys::default_shortcut(self).or_else(|| self.windows_shortcut())
            }
            pub fn from_id(s: &str) -> Option<Action> { Self::ALL.iter().copied().find(|a| a.id() == s) }
        }
    };
}

const fn sc(m: Modifiers, k: Key) -> Option<KeyboardShortcut> {
    Some(KeyboardShortcut::new(m, k))
}
const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::CTRL;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ALT: Modifiers = Modifiers::ALT;
const CTRL_SHIFT: Modifiers = Modifiers { alt: false, ctrl: true, shift: true, mac_cmd: false, command: false };
const CTRL_ALT: Modifiers = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: false };

/// Canonical form so `Ctrl` and `Command` (egui sets both on Windows) compare equal.
fn canon(ks: &KeyboardShortcut) -> (bool, bool, bool, Key) {
    (ks.modifiers.ctrl || ks.modifiers.command, ks.modifiers.shift, ks.modifiers.alt, ks.logical_key)
}
fn same(a: Option<KeyboardShortcut>, b: Option<KeyboardShortcut>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => canon(&a) == canon(&b),
        _ => false,
    }
}

actions! {
    NewProject => "new_project", "New Project", sc(CTRL, Key::N);
    OpenFile => "open", "Open Video / Media…", sc(CTRL, Key::O);
    OpenProject => "open_project", "Open Project…", sc(CTRL_SHIFT, Key::O);
    Save => "save", "Save", sc(CTRL, Key::S);
    SaveProjectAs => "save_project_as", "Save Project As…", sc(CTRL_SHIFT, Key::S);
    ExportVideo => "export", "Export Video As…", sc(CTRL, Key::E);
    ExportLossless => "export_lossless", "Fast Lossless Cut…", sc(CTRL_ALT, Key::E);
    ExportXml => "export_xml", "Export Premiere / Resolve XML…", sc(CTRL_SHIFT, Key::E);
    // ---- ws:forum-export ----
    ExportRetrySoftware => "export_retry_software", "Retry Export in Software", None;
    ExportFindProblem => "export_find_problem", "Find Export Problem", None;
    PlayLastExport => "play_last_export", "Play Last Export", None;
    ImportMedia => "import", "Import Media…", sc(CTRL, Key::I);
    ImportFolder => "import_folder", "Import Folder as Bin…", None;
    Settings => "settings", "Settings…", sc(CTRL, Key::Comma);
    Undo => "undo", "Undo", sc(CTRL, Key::Z);
    Redo => "redo", "Redo", sc(CTRL_SHIFT, Key::Z);
    PlayPause => "play_pause", "Play / Pause", sc(NONE, Key::Space);
    Stop => "stop", "Stop", sc(NONE, Key::K);
    StepBack => "step_back", "Step Back 1 Frame", sc(NONE, Key::ArrowLeft);
    StepForward => "step_fwd", "Step Forward 1 Frame", sc(NONE, Key::ArrowRight);
    GoStart => "go_start", "Go to Start", sc(NONE, Key::Home);
    GoEnd => "go_end", "Go to End", sc(NONE, Key::End);
    PrevCut => "prev_cut", "Previous Cut", sc(NONE, Key::ArrowUp);
    NextCut => "next_cut", "Next Cut", sc(NONE, Key::ArrowDown);
    Split => "split", "Split at Playhead", sc(CTRL, Key::B);
    // Resolve-style: Backspace lifts (leaves the gap), Delete ripple-deletes (closes it)
    Delete => "delete", "Delete and Leave Gap", sc(NONE, Key::Backspace);
    // ws:forum-ui: named for what it does (was "Ripple Delete"; the id stays for saved bindings)
    RippleDelete => "ripple_delete", "Delete and Close Gap", sc(NONE, Key::Delete);
    SelectAll => "select_all", "Select All", sc(CTRL, Key::A);
    Deselect => "deselect", "Deselect All", sc(CTRL_SHIFT, Key::A);
    MarkIn => "mark_in", "Mark In", sc(NONE, Key::I);
    MarkOut => "mark_out", "Mark Out", sc(NONE, Key::O);
    ClearInOut => "clear_in_out", "Clear In / Out", sc(ALT, Key::X);
    TrimToInOut => "trim_in_out", "Trim to In / Out", sc(CTRL_SHIFT, Key::I);
    RippleDeleteInOut => "ripple_in_out", "Ripple Delete In / Out", sc(CTRL_SHIFT, Key::Delete);
    AddText => "add_text", "Add Text Clip", sc(SHIFT, Key::T);
    ZoomIn => "zoom_in", "Zoom In", sc(CTRL, Key::Equals);
    ZoomOut => "zoom_out", "Zoom Out", sc(CTRL, Key::Minus);
    ZoomFit => "zoom_fit", "Zoom to Fit", sc(SHIFT, Key::Z);
    // ws:simplicity: Z frames the selection (or In→Out); again goes back. The Zoom tool gave up Z.
    ZoomToSelection => "zoom_selection", "Zoom to Selection", sc(NONE, Key::Z);
    LinkToggle => "link", "Link / Unlink", sc(CTRL, Key::L);
    ToggleEnabled => "toggle_enabled", "Enable / Disable Clip", sc(SHIFT, Key::D);
    NudgeLeft => "nudge_left", "Nudge Left 1 Frame", sc(NONE, Key::Comma);
    NudgeRight => "nudge_right", "Nudge Right 1 Frame", sc(NONE, Key::Period);
    ToggleSnap => "snap", "Toggle Snapping", sc(NONE, Key::S);
    ToggleAutoCloseGaps => "auto_close_gaps", "Toggle Auto Close Gaps", None;
    ToggleLinkedSelection => "linked_selection", "Toggle Linked Selection", None;
    ToggleShowVideoTracks => "show_video_tracks", "Show Video Tracks", None;
    ToggleShowAudioTracks => "show_audio_tracks", "Show Audio Tracks", None;
    AddVideoTrack => "add_video_track", "Add Video Track", None;
    AddAudioTrack => "add_audio_track", "Add Audio Track", None;
    ToggleLibrary => "toggle_library", "Show / Hide Library", sc(CTRL, Key::Num1);
    ToggleInspector => "toggle_inspector", "Show / Hide Inspector", sc(CTRL, Key::Num2);
    ToggleEffects => "toggle_effects", "Gallery: Effects", sc(CTRL, Key::Num3);
    ToggleTransitions => "toggle_transitions", "Gallery: Transitions", sc(CTRL, Key::Num4);
    ToggleCurves => "toggle_curves", "Show / Hide Curve Editor", sc(CTRL, Key::Num5);
    ToggleSubtitles => "toggle_subtitles", "Show / Hide Subtitles", sc(CTRL, Key::Num6);
    Retime => "retime", "Speed / Retime…", sc(CTRL, Key::R);
    FreezeFrame => "freeze", "Freeze Frame at Playhead", sc(SHIFT, Key::R);
    Fullscreen => "fullscreen", "Fullscreen Playback", sc(NONE, Key::F11);
    AddTransition => "add_transition", "Add Transition at Selected Cut", sc(CTRL_SHIFT, Key::T);
    AddSubtitle => "add_subtitle", "Add Subtitle at Playhead", sc(ALT, Key::S);
    AddTransitionEnd => "add_transition_end", "Add Transition at Clip End", None;
    TogglePlanner => "toggle_planner", "Show / Hide Planner", sc(CTRL, Key::Num7);
    AutoCut => "auto_cut", "Auto-cut (silence) Panel", sc(CTRL_ALT, Key::A);
    NestSequence => "nest", "Nest Selection into a New Sequence", sc(ALT, Key::N);
    OpenParentSequence => "parent_sequence", "Back to Parent Timeline", sc(ALT, Key::ArrowUp);
    SaveTemplate => "save_template", "Save as Template…", None;
    ApplyFlow => "flow", "Flow Motion Between Selected Clips", None;
    // ---- round 3 ----
    AddLastTransition => "add_last_transition", "Add Last Used Transition", sc(CTRL, Key::T);
    CopyAttributes => "copy_attrs", "Copy Attributes", sc(CTRL_ALT, Key::C);
    PasteAttributes => "paste_attrs", "Paste Attributes…", sc(CTRL_ALT, Key::V);
    // Bare M, per the user's explicit ask ("adding a marker should be able to be done by clicking m");
    // the Marker *tool* sits on Shift+M below. Safe because the tool poll matches modifiers exactly.
    AddMarker => "add_marker", "Add Marker at Playhead", sc(NONE, Key::M);
    // ws:simplicity (change 222): M is always a timeline marker; a clip's own marker is this row
    AddClipMarker => "add_clip_marker_action", "Add Marker on Clip", None;
    ToggleMarkers => "toggle_markers", "Show / Hide Markers", sc(CTRL, Key::Num8);
    ToggleNodes => "toggle_nodes", "Show / Hide Node Editor", sc(CTRL, Key::Num9);
    ToggleMixer => "toggle_mixer", "Show / Hide Mixer", sc(CTRL, Key::Num0);
    ToggleTools => "toggle_tools", "Show / Hide Tools", None;
    // unbound: Shift+S is the shape-tool cycle (`ui::tools::handle_hotkeys`, RESERVED below)
    AddShape => "add_shape", "Add Shape", None;
    AddAdjustment => "add_adjustment", "Add Adjustment Layer", sc(CTRL_ALT, Key::L);
    AddMask => "add_mask", "Add Mask to Selection", sc(CTRL_SHIFT, Key::M);
    ExportFrame => "export_frame", "Export Frame…", sc(CTRL_SHIFT, Key::F);
    ScreenCapture => "screen_capture", "Screen Recording…", None;
    ScreenSnapshot => "screen_snapshot", "Screen Snapshot", None; // parity-webcam
    Voiceover => "voiceover", "Record Voiceover", sc(CTRL_ALT, Key::R);
    ImportTimeline => "import_timeline", "Import Timeline (Premiere / Resolve XML, EDL)…", None;
    MovieMode => "movie_mode", "Pre-render", None;
    // ws:preview-audio-only: unbound; Preview right-click, Playback menu, Ctrl+P, `preview.audio_only`
    AudioOnlyPreview => "audio_only_preview", "Audio Only", None;
    // ---- clip clipboard (Copy/Paste *Attributes* above is a different feature) ----
    CopyClips => "copy_clips", "Copy Clips", sc(CTRL, Key::C);
    CutClips => "cut_clips", "Cut Clips", sc(CTRL, Key::X);
    PasteClips => "paste_clips", "Paste Clips at Playhead", sc(CTRL, Key::V);
    PasteInPlace => "paste_in_place", "Paste Clips on the First Free Track", sc(CTRL_SHIFT, Key::V);
    PasteInsert => "paste_insert", "Paste Insert (ripple the rest right)", sc(NONE, Key::F10);
    PasteAtTop => "paste_at_top", "Paste on a New Track at the Top", sc(NONE, Key::F9);
    // ---- container clips ----
    AddContainer => "add_container", "Add Container Clip at Playhead", None;
    ReplaceContainerMedia => "replace_container", "Replace Container Media…", None;
    MakeContainer => "make_container", "Convert to Container", None;
    UnmakeContainer => "unmake_container", "Remove Container", None;
    // ---- ws:registries-schema-hooks ----
    // ---- ws:size-diet ----
    // Unbound by design: no free chord in the skeleton keymap. Opened by the What's New WINDOW_DRAWER
    // on a version bump, `ui.action("whats_new")`, or a later Help-menu entry (command-palette owns
    // menus.rs).
    WhatsNew => "whats_new", "What's New", None;
    // ---- ws:split-god-files ----
    // ---- ws:audio-analysis ----
    // Unbound by design (skeleton keymap): every row below is Mark-instead / editable-result first,
    // reached from the Auto-cut pane's Beats/Loudness/Duck sections or the command palette. AutoDuck
    // and Normalize are declared here (not a wave-0b stub) - audio-dsp-automation's inspector_audio.rs
    // dispatches both and must depend on this workstream landing first.
    DetectBeats => "detect_beats", "Detect Beats → Markers", None;
    SplitAtBeats => "split_at_beats", "Split at Beats", None;
    AutoDuck => "auto_duck", "Duck Music under Dialogue", None;
    Normalize => "normalize", "Normalize Selection", None;
    MatchLoudness => "match_loudness", "Match Loudness across Selection", None;
    // ---- ws:audio-visualizer ----
    AddAudioVisualizer => "add_audio_visualizer", "Add Audio Visualizer", None;
    ToggleKeepPitch => "toggle_keep_pitch", "Keep Pitch", None;
    // ---- ws:audio-dsp-automation ----
    // ---- ws:color-engine ----
    // Unbound by design: no free chord in the skeleton keymap (per the plan's Actions/hotkeys table).
    AutoColor => "auto_color", "Auto Colour", None;
    ColorMatch => "color_match", "Colour Match to Reference", None;
    BypassGrade => "bypass_grade", "Bypass Grade", None;
    // ---- ws:command-palette ----
    // Ctrl+P since 1.3.1 (was Ctrl+K, still an alias while nothing else holds it: `palette_ctl::tick`)
    CommandPalette => "command_palette", "Command Palette", sc(CTRL, Key::P);
    CheatSheet => "cheat_sheet", "Keyboard Shortcuts", sc(NONE, Key::F1);
    // Owned exclusively by this workstream (see plans/ui-overhaul/issues/command-palette.md's
    // "Actions and hotkeys" table): ws:layout-modes-onboarding (wave 2) consumes these two variants
    // through its own ACT_HANDLERS/WINDOW_DRAWERS arm but must NEVER redeclare them here - a second
    // `actions!` row for either identifier is a duplicate-enum-variant compile error. Both are inert
    // (fall through App::act's `_ => {}` catch-all) until that wave lands the real behaviour.
    // ws:pages: unbound (was Ctrl+Shift+G) - the Dynamic/Granular choice left the UI; this is Settings ▸
    // General's "Switch panel tabs to follow the selection", flipped from the palette.
    ToggleLayoutMode => "toggle_layout_mode", "Switch Panel Tabs to Follow the Selection", None;
    ShowWelcome => "show_welcome", "Show Welcome Again", None;
    // ---- ws:forgiveness ----
    // Unbound by design (no free chord in the skeleton keymap): Settings ▸ Performance button /
    // palette row / toast button only.
    ClearCaches => "clear_caches", "Clear Caches", None;
    RestoreBackup => "restore_backup", "Restore Autosave…", None;
    // ws:keys-actions: UndoSettings ("Undo Settings Change") went - nothing ever took the snapshot it
    // restored, and restoring Settings properly means re-applying theme/decoder/cache/hotkeys too.
    // ---- ws:player-rate-loop ----
    ShuttleBack => "shuttle_back", "Shuttle Reverse", sc(NONE, Key::J);
    ShuttleFwd => "shuttle_fwd", "Shuttle Forward", sc(NONE, Key::L);
    LoopInOut => "loop_in_out", "Loop In→Out", sc(CTRL_SHIFT, Key::L);
    PlayInOut => "play_in_out", "Play In→Out", sc(CTRL_SHIFT, Key::Space);
    PlayAround => "play_around", "Play Around Playhead", sc(NONE, Key::Slash);
    PlayToOut => "play_to_out", "Play to Out", sc(CTRL, Key::Space);
    StepBack10 => "step_back_10", "Step Back 10 Frames", sc(SHIFT, Key::ArrowLeft);
    StepFwd10 => "step_fwd_10", "Step Forward 10 Frames", sc(SHIFT, Key::ArrowRight);
    // Unbound by design: no free chord in the skeleton keymap (transport menu / palette only).
    FastReview => "fast_review", "Fast Review", None;
    // ---- ws:snap-engine ----
    // ---- ws:trim-model ----
    // 25 bound + 6 unbound = 31 (see plans/ui-overhaul/issues/trim-model.md's "Review trail" F7 -
    // the plan text's own earlier "22 bound"/"30 total" counts were a stale recount, corrected there).
    SelectEditPoint => "select_edit_point", "Select Nearest Edit Point", sc(NONE, Key::U);
    CycleEditSide => "cycle_edit_side", "Cycle Edit Point Side", sc(SHIFT, Key::U);
    TrimLeft1 => "trim_left_1", "Trim Edit -1 Frame", sc(NONE, Key::OpenBracket);
    TrimRight1 => "trim_right_1", "Trim Edit +1 Frame", sc(NONE, Key::CloseBracket);
    TrimLeft10 => "trim_left_10", "Trim Edit -10 Frames", sc(CTRL, Key::OpenBracket);
    TrimRight10 => "trim_right_10", "Trim Edit +10 Frames", sc(CTRL, Key::CloseBracket);
    ExtendEdit => "extend_edit", "Extend Edit to Playhead", sc(NONE, Key::E);
    TrimTop => "trim_top", "Trim Start to Playhead (Top)", sc(NONE, Key::Q);
    TrimTail => "trim_tail", "Trim End to Playhead (Tail)", sc(NONE, Key::W);
    SlipLeft => "slip_left", "Slip -1 Frame", sc(ALT, Key::Comma);
    SlipRight => "slip_right", "Slip +1 Frame", sc(ALT, Key::Period);
    MarkClip => "mark_clip", "Mark Clip (In/Out from clip under playhead)", sc(NONE, Key::X);
    GoToIn => "go_to_in", "Go to In", sc(SHIFT, Key::I);
    GoToOut => "go_to_out", "Go to Out", sc(SHIFT, Key::O);
    JoinThroughEdit => "join_through", "Join Through Edit", sc(CTRL, Key::J);
    DuplicateClips => "duplicate", "Duplicate Clips", sc(CTRL, Key::D);
    SelectForward => "select_forward", "Select Forward from Playhead", sc(NONE, Key::A);
    SelectBackward => "select_backward", "Select Backward from Playhead", sc(SHIFT, Key::A);
    SelectAtPlayhead => "select_at_playhead", "Select Clips Under Playhead", sc(CTRL_SHIFT, Key::D);
    PrevKeyframe => "prev_keyframe", "Previous Keyframe", sc(ALT, Key::ArrowLeft);
    NextKeyframe => "next_keyframe", "Next Keyframe", sc(ALT, Key::ArrowRight);
    // bare V is ToolSelect (exact-modifier tool poll); Shift+V is a distinct chord and passes through.
    SpliceInsert => "splice", "Splice (Insert) at Playhead", sc(SHIFT, Key::V);
    OverwriteAtPlayhead => "overwrite", "Overwrite at Playhead", sc(NONE, Key::B);
    LiftInOut => "lift", "Lift In->Out", sc(NONE, Key::Semicolon);
    ExtractInOut => "extract", "Extract In->Out", sc(NONE, Key::Quote);
    CloseGapAtPlayhead => "close_gap", "Close Gap at Playhead", None;
    UnnestClip => "unnest", "Un-nest Sequence Clip", None;
    ReplaceWithLibrarySelection => "replace_clip", "Replace with Library Selection", None;
    ToggleTrackLock => "toggle_track_lock", "Lock / Unlock Track under Cursor", None;
    ToggleTrackRipple => "toggle_track_ripple", "Toggle Ripple (Sync) on Track", None;
    ToggleTrackMagnetic => "toggle_track_magnetic", "Toggle Magnetic Track", None;
    // ---- ws:canvas-handles-monitor ----
    // Unbound by design (Shift+Z is the timeline's Zoom to Fit): palette / menu / ui.action only.
    AutoReframe => "auto_reframe", "Auto Reframe (follow tracked point)", None;
    ToggleProxies => "toggle_proxies", "Use Proxies", None;
    ViewerFit => "viewer_fit", "Fit Viewer", None;
    // ---- ws:export-deliver ----
    // bare M is AddMarker (ctrl=false) and Ctrl+Shift+M is AddMask, so Ctrl+M is free (exact match).
    QuickExport => "quick_export", "Quick Export", sc(CTRL, Key::M);
    RenderSelection => "render_selection", "Render Selection", None;
    BakeSelection => "bake_selection", "Render in Place", None;
    ShapesToHtml => "shapes_to_html", "Convert to HTML Layer", None;
    ExportMarkers => "export_markers", "Export Markers…", None;
    // ---- ws:inspector-gallery ----
    // ---- ws:layout-modes-onboarding ----
    // Alt+1..6 are free (Ctrl+1..0 is the pane-toggle row above); backtick is Premiere's maximise key.
    // ToggleLayoutMode / ShowWelcome are declared by ws:command-palette above and only CONSUMED here
    // (`ui::app::layout_ctl::act`) - never redeclare them. TogglePin / ToggleSource are unbound by
    // design: the tab's right-click ("Stay on this tab") and the Window menu / palette own them.
    // ws:pages: Workspace1..6 are the first six pages of `Settings.pages` (default: `layout::PAGES`). A rebind stored
    // under an id now names the page in that slot (workspace_1 was Edit before Media and Cut came).
    Workspace1 => "workspace_1", "Media page", sc(ALT, Key::Num1);
    Workspace2 => "workspace_2", "Plan page", sc(ALT, Key::Num2);
    Workspace3 => "workspace_3", "Edit page", sc(ALT, Key::Num3);
    // ws:animator: Animate came after Edit, so Export (Ctrl+E) is the seventh page, without an Alt+N
    Workspace4 => "workspace_4", "Animate page", sc(ALT, Key::Num4);
    Workspace5 => "workspace_5", "Color page", sc(ALT, Key::Num5);
    Workspace6 => "workspace_6", "Audio page", sc(ALT, Key::Num6);
    // 7th-9th pages (Export, then any the user adds): unbound by default so any chord can be given to
    // them in Settings ▸ Hotkeys (e.g. Export on Alt+7, or swap it onto Alt+6).
    Workspace7 => "workspace_7", "Export page", None;
    Workspace8 => "workspace_8", "Page 8", None;
    Workspace9 => "workspace_9", "Page 9", None;
    MaximizePane => "maximize_pane", "Maximise Pane under Cursor", sc(NONE, Key::Backtick);
    TogglePin => "toggle_pin", "Pin / Unpin Pane under Cursor", None;
    // ToggleSource is declared by ws:source-monitor below (both workstreams needed it; kept there
    // since that's the pane it actually toggles) - never redeclare it here.
    // ---- ws:media-library ----
    // Unbound by design (skeleton keymap): the library's asset menu / toolbar + the palette.
    RelinkMedia => "relink_media", "Relink Media…", None;
    ConsolidateMedia => "consolidate_media", "Consolidate Media…", None;
    NewSubclip => "new_subclip", "New Subclip from Marks", None;
    // ---- ws:source-monitor ----
    // F: free (F11 fullscreen, Ctrl+Shift+F export frame); Ctrl+Shift+R: free (Ctrl+R retime,
    // Shift+R freeze, Ctrl+Alt+R voiceover). The rest are Source-pane buttons / palette only.
    MatchFrame => "match_frame", "Match Frame", sc(NONE, Key::F);
    RevealInLibrary => "reveal_in_library", "Reveal in Library", sc(CTRL_SHIFT, Key::R);
    AppendAtEnd => "append_at_end", "Append at End", None;
    RippleOverwrite => "ripple_overwrite", "Ripple Overwrite", None;
    CloseUp => "close_up", "Close Up", None;
    PlaceOnTop => "place_on_top", "Place on Top", None;
    SourceTape => "source_tape", "Source Tape", None;
    ToggleSource => "toggle_source", "Show / Hide Source Monitor", None;
    // ---- ws:timeline-trim-gestures ----
    // ---- ws:transcript-captions ----
    // Unbound by design (skeleton keymap): reached from the Subtitles pane's buttons, the clip
    // right-click "Transcript" submenu and the command palette. Every one dispatches through
    // ui::app::transcript_ctl::act (ACT_HANDLERS).
    GetCaptions => "get_captions", "Get Captions (download whisper)", None;
    RemoveFillers => "remove_fillers", "Remove Filler Words", None;
    ToggleTranscript => "toggle_transcript", "Show / Hide Transcript", None;
    TranscribeClip => "transcribe_clip", "Transcribe Selected Clip", None;
    ViewTranscript => "view_transcript", "View Transcript", None;
    ExportTranscript => "export_transcript", "Export Transcript…", None;
    // ---- ws:pro-monitor ----
    ToggleTrimView => "toggle_trim_view", "Trim View in Preview", None;
    CompareWipe => "compare_wipe", "Wipe Compare", None;
    SaveStill => "save_still", "Save Still", None;
    // ---- ws:my-gallery ----
    SaveToGallery => "save_to_gallery", "Save to Gallery…", None;
    ToggleScopes => "toggle_scopes", "Show / Hide Scopes", None;
    MulticamCreate => "multicam_create", "Create Multicam from Selection", None;
    NextAngle => "next_angle", "Next Angle at Playhead", None;
    PrevAngle => "prev_angle", "Previous Angle at Playhead", None;
    // ---- ws:pro-timeline ----
    // Ctrl+F: free (Ctrl+Shift+F is ExportFrame, bare F is MatchFrame). ToggleOverview/RenameTrack
    // unbound by design (toolbar button / header double-click / palette only).
    Find => "find", "Find…", sc(CTRL, Key::F);
    ToggleOverview => "toggle_overview", "Toggle Overview Strip", None;
    WaveformsSimple => "waveforms_simple", "Waveforms: Simple", None;
    WaveformsDetailed => "waveforms_detailed", "Waveforms: Detailed", None;
    RenameTrack => "rename_track", "Rename Track", None;
    // ---- ws:text-titles ----
    // ---- ws:docs-refresh ----
    // ---- ws:jobs-panel ----
    // Unbound by design (View menu / palette / the menu-bar indicator), like ToggleScopes/ToggleSource.
    ToggleJobs => "toggle_jobs", "Show / Hide Jobs", None;
    // ---- ws:pages ----
    // Reopens the angle grid a × closed (Clip menu / palette); unbound by design.
    MulticamAngles => "multicam_angles", "Multicam Angles…", None;
    // ---- ws:home-page ----
    // Unbound by design: File ▸ Quit to Project List, the app icon, the top bar's Home button, the palette.
    GoHome => "home", "Quit to Project List", None;
    // ---- ws:timeline-surface ----
    // ---- ws:viewer-surface ----
    // ---- ws:library-surface ----
    // ---- ws:inspector-surface ----
    // ---- ws:side-panels ----
    // ---- ws:keys-actions ----
    // ---- ws:perf-baseline ----
    // Unbound by design (Playback menu / palette), like ToggleOverview.
    ToggleHud => "toggle_hud", "Performance HUD", None;
    // ---- ws:pro-schema ----
    // Unbound by design (Window menu / palette), like ToggleJobs/ToggleScopes.
    ToggleAssistant => "assistant", "Assistant", None;
    // ---- ws:play-decode-path ----
    // ---- ws:play-render-thread ----
    // ---- ws:play-source-monitor ----
    // ---- ws:export-audio-tracks ----
    // ---- ws:export-encoders ----
    // ---- ws:export-pipeline ----
    // ---- ws:interchange ----
    ExportEdl => "export_edl", "Export Avid EDL…", None;
    // ---- ws:assistant-pane ----
    // Pin the selection (clips, else transcript words, a marker, else In/Out) to the Assistant's next
    // message, and switch to its Chat. Unbound by design (right-click menus / palette).
    AssistantAddSelection => "assistant_add_selection", "Add to Assistant", None;
    // The timeline toolbar's toggle: the composer shows live chips for the selection / In-Out / playhead.
    ToggleAssistantFollow => "assistant_follow", "Assistant Follows the Selection", None;
    // ---- ws:mcp-context ----
    // A marker over In/Out (else the selected clips, else the playhead) with its note focused - a
    // review comment an agent can read (markers.list) and tick off (markers.set). Unbound by design.
    AddComment => "add_comment", "Add Comment", None;
    // ---- ws:transcribe-islands ----
    // ---- ws:voice-input ----
    // Hold to dictate into the Assistant prompt (a tap / the palette toggles). Unbound by design.
    PushToTalk => "push_to_talk", "Push to Talk", None;
    // ---- ws:docs-release ----
    // ---- ws:animator ----
    // The clip under the playhead (or the selection) and its overlays into one stack. Unbound by design.
    StackOverlays => "stack_overlays", "Stack Clip with Overlays", None;
    // Bring the Animator pane up on the selected clips (the timeline clip menu). Unbound by design.
    ShowAnimations => "show_animations", "Show Animations", None;
    // ---- ws:html-layer ----
    // HTML + CSS layers (Add menu / palette; the clip menu and a double-click edit them). Unbound by design.
    AddHtmlLayer => "add_html_layer", "Add HTML Layer", None;
    AddHtmlScene => "add_html_scene", "Add HTML Scene", None;
    // ---- ws:thread-viewers ----
    AddChatThread => "add_chat_thread", "Add Chat Thread", None;
    AddForumThread => "add_forum_thread", "Add Forum Thread", None;
    AddVideoComments => "add_video_comments", "Add Video Comments", None;
    ImportHtml => "import_html", "Import HTML File…", None;
    SnapshotWeb => "snapshot_web", "Web Page Snapshot…", None;
    EditHtml => "edit_html", "Edit HTML…", None;
    SaveHtmlToLibrary => "save_html_to_library", "Save to Library", None;
    // ---- ws:shader-library ----
    // ---- ws:skills ----
    // ---- ws:online-library ----
    // ---- ws:browser-layer ----
    // A drawn browser window over what is below it, and its fake mouse. Unbound by design.
    AddBrowser => "add_browser", "Add Browser Window", None;
    BrowserFitPages => "browser_fit_pages", "Browser: Fit Pages to the Window", None;
    BrowserNextPage => "browser_next_page", "Browser: Next Page Here", None;
    RecordMouse => "record_mouse", "Record Mouse (Browser Cursor)", None;
    CursorWaypoints => "cursor_waypoints", "Place Cursor Waypoints", None;
    CursorPress => "cursor_press", "Press What Is under the Cursor", None;
    ImportWebPage => "import_web_page", "Import Web Page…", None;
    // ---- ws:ai-enhancer ----
    // clip menu ▸ AI Upscale (the optional Real-ESRGAN add-on); ui::app::enhance_ctl::act. Unbound.
    AiUpscale2Game => "ai_upscale_2_game", "AI Upscale ×2 (Game / Animation)", None;
    AiUpscale2Real => "ai_upscale_2_real", "AI Upscale ×2 (Real-World)", None;
    AiUpscale4Game => "ai_upscale_4_game", "AI Upscale ×4 (Game / Animation)", None;
    AiUpscale4Real => "ai_upscale_4_real", "AI Upscale ×4 (Real-World)", None;
    // ---- ws:addon-demucs ----
    // clip menu ▸ Stems, Inspector ▸ Audio (the optional Demucs add-on); ui::app::stems_ctl::act. Unbound.
    SeparateStems => "separate_stems", "Separate Stems", None;
    SeparateStemsToTracks => "separate_stems_to_tracks", "Separate Stems to Tracks", None;
    RemoveVocals => "remove_vocals", "Remove Vocals", None;
    KeepOnlyVocals => "keep_only_vocals", "Keep Only Vocals", None;
    // ---- ws:addon-sam2 ----
    // Object Mask (the optional SAM 2 add-on): click the object in the Preview, Track follows it;
    // ui::app::object_mask_ctl::act. Unbound.
    ObjectMask => "object_mask", "Object Mask", None;
    ObjectMaskTrack => "object_mask_track", "Object Mask: Track", None;
    // ---- ws:addon-bg-removal ----
    // clip menu ▸ Remove Background (the optional MODNet / BiRefNet add-on); ui::app::bgremove_ctl::act. Unbound.
    RemoveBackgroundFast => "remove_background_fast", "Remove Background (Fast)", None;
    RemoveBackgroundBest => "remove_background_best", "Remove Background (Best)", None;
    RemoveBackgroundOff => "remove_background_off", "Turn Off Background Removal", None;
    SharpenZooms => "sharpen_zooms", "Browser: Sharpen Zooms", None;
    PageMakeEditable => "page_make_editable", "Browser: Make the Page Editable", None;
    // ---- ws:music-burn ----
    BurnDisc => "burn_disc", "Burn to Disc…", None;
    MakeVisualizerVideo => "make_visualizer_video", "Make Visualizer Video", None;
    NewPlaylist => "new_playlist", "New Playlist", None;
    // ---- ws:perf-window ----
    // Open / focus the Performance pane (Window menu, palette, top-bar button, `perf.window`). Unbound by design.
    PerfWindow => "performance", "Performance", None;
    // ---- ws:quick-export ----
    // The top bar's Quick Export button: Save As dialog with a type dropdown, then export. Unbound by design
    // (Ctrl+M is QuickExport, which re-runs the last export without a dialog).
    QuickExportAs => "quick_export_as", "Quick Export…", None;
    // ---- ws:panels-multiscreen ----
    // Window ▸ Layout ▸ Reset Page Layout (also the Audio page's "new layout" toast) and Window ▸ Screens…
    // (the 1 / 2 / 3-screen setup). Unbound by design.
    ResetPageLayout => "reset_page_layout", "Reset Page Layout", None;
    ScreenSetup => "screen_setup", "Screens…", None;
    // ---- ws:timeline-tabs ----
    // Cycle the timeline tabs (`ui::app::timeline_tabs`); new / close also have the strip's + and ×.
    NextTimeline => "next_timeline", "Next Timeline Tab", sc(CTRL, Key::Tab);
    PrevTimeline => "prev_timeline", "Previous Timeline Tab", sc(CTRL_SHIFT, Key::Tab);
    NewTimeline => "new_timeline", "New Timeline Tab", None;
    CloseTimeline => "close_timeline", "Close Timeline Tab", None;
    // ---- ws:gap-group-sync ----
    // Clip groups (`Clip.group`) and audio sync (`ui::app::group_sync`)
    GroupClips => "group", "Group", sc(CTRL, Key::G);
    UngroupClips => "ungroup", "Ungroup", sc(CTRL_SHIFT, Key::G);
    SyncByAudio => "sync_by_audio", "Sync by Audio", None;
    // ---- ws:zones-markers ----
    // Step through the markers of the Markers pane's category (all of them while it shows them all), the
    // way Up / Down step through cuts.
    NextMarker => "next_marker", "Next Marker", sc(SHIFT, Key::ArrowDown);
    PrevMarker => "prev_marker", "Previous Marker", sc(SHIFT, Key::ArrowUp);
    // An empty effect zone over In/Out (else the selected clips, else 5 s from the playhead), picked so the
    // Inspector shows it. Unbound by design.
    AddEffectZone => "add_effect_zone", "Add Effect Zone", None;
    // One export job per section between markers, named "<project> - <marker>". Unbound by design.
    ExportSections => "export_sections", "Export Each Section…", None;
    // ---- feat/scripts-editor ----
    // Unbound by design (Window menu, the top bar's Scripts button, the palette), like ToggleJobs.
    ToggleScriptEditor => "toggle_script_editor", "Show / Hide Script Editor", None;
    // ---- ws:parity-editing ----
    NudgeLeft10 => "nudge_left_10", "Nudge Left 10 Frames", sc(SHIFT, Key::Comma);
    NudgeRight10 => "nudge_right_10", "Nudge Right 10 Frames", sc(SHIFT, Key::Period);
    SaveClipAsFile => "save_clip_as_file", "Save Clip as File…", None;
    // ---- ws:parity-audio ----
    // Clip ▸ Add ▸ Tone Generator… / the palette: makes a test tone or noise as a WAV and places it. Unbound.
    ToneGenerator => "tone_generator", "Tone Generator…", None;
    // ---- ws:parity-io ----
    // File ▸ Open Network Stream… (toggles its window) and Media Properties… (the selected asset). Unbound.
    OpenStream => "open_stream", "Open Network Stream…", None;
    MediaProperties => "media_properties", "Media Properties…", None;
    // ---- usability ----
    // The drag to reorder clips and the drag from the Library, as commands. Unbound (menus / palette).
    MoveEarlier => "move_earlier", "Move Earlier", None;
    MoveLater => "move_later", "Move Later", None;
    AddToTimeline => "add_to_timeline", "Add to Timeline", None;
    // ---- tool selection (ui::tools) - polled and dispatched there, not through App::act ----
    ToolSelect => "tool_select", "Select Tool", sc(NONE, Key::V);
    ToolText => "tool_text", "Text Tool", sc(NONE, Key::T);
    ToolDraw => "tool_draw", "Draw Tool", sc(NONE, Key::D);
    // Mask used to be bare M; K (the obvious next pick) is already Stop's key, so this moves to G
    // instead, freeing M for "add marker at playhead" above (the Marker tool itself is on Shift+M).
    ToolMask => "tool_mask", "Mask Tool (repeat to cycle shape)", sc(NONE, Key::G);
    ToolMarker => "tool_marker", "Marker Tool", sc(SHIFT, Key::M);
    ToolCut => "tool_cut", "Cut Tool (Razor)", sc(NONE, Key::C);
    ToolStretch => "tool_stretch", "Stretch Tool", sc(NONE, Key::R);
    ToolSpacer => "tool_spacer", "Spacer Tool", None;
    // tools-panel: Premiere's tool keys where they are free. A / Shift+A (Select Forward / Backward from
    // playhead), B (Overwrite) and U (Select Edit Point) are taken, so those four tools ship unbound.
    ToolTrackForward => "tool_track_forward", "Track Select Forward Tool", None;
    ToolTrackBackward => "tool_track_backward", "Track Select Backward Tool", None;
    ToolRipple => "tool_ripple", "Ripple Edit Tool", None;
    ToolRolling => "tool_rolling", "Rolling Edit Tool", sc(NONE, Key::N);
    ToolSlip => "tool_slip", "Slip Tool", sc(NONE, Key::Y);
    ToolSlide => "tool_slide", "Slide Tool", None;
    ToolPen => "tool_pen", "Pen Tool", sc(NONE, Key::P);
    ToolHand => "tool_hand", "Hand Tool", sc(NONE, Key::H);
    ToolZoom => "tool_zoom", "Zoom Tool", None;
}

pub struct Hotkeys {
    map: HashMap<Action, Option<KeyboardShortcut>>,
    // ---- ws:command-palette ----
    /// Non-`Action` bindings shown alongside the table in the conflict UI - currently just live Luau
    /// `@hotkey` scripts (refreshed at the 1Hz script-meta poll, `ui::app::palette_ctl::tick`), keyed by
    /// the script's display name rather than a path (all the conflict UI needs is a label). Never
    /// persisted - `to_settings`/`from_settings` only round-trip `Action` bindings.
    extra: Vec<(String, KeyboardShortcut)>,
}

impl Hotkeys {
    pub fn defaults() -> Self {
        Self { map: Action::ALL.iter().map(|&a| (a, a.default_shortcut())).collect(), extra: Vec::new() }
    }
    // ---- ws:command-palette ----
    pub fn set_extra(&mut self, extra: Vec<(String, KeyboardShortcut)>) {
        self.extra = extra;
    }
    pub fn extra(&self) -> &[(String, KeyboardShortcut)] {
        &self.extra
    }
    pub fn from_settings(s: &Settings) -> Self {
        let mut h = Self::defaults();
        for (id, text) in &s.hotkeys {
            if let Some(a) = Action::from_id(id) {
                h.map.insert(a, Self::parse(text));
            }
        }
        // A default the user never touched yields to a chord they bound themselves: a newer version's
        // default (the palette moving to Ctrl+P) must not share a key the user already picked.
        let own: Vec<KeyboardShortcut> =
            Action::ALL.iter().filter(|a| s.hotkeys.contains_key(a.id())).filter_map(|&a| h.get(a)).collect();
        for &a in Action::ALL.iter().filter(|a| !s.hotkeys.contains_key(a.id())) {
            if own.iter().any(|&k| same(a.default_shortcut(), Some(k))) {
                h.map.insert(a, None);
            }
        }
        // ...and the palette then keeps its old Ctrl+K, when that is free
        let ctrl_k = KeyboardShortcut::new(CTRL, Key::K);
        if h.get(Action::CommandPalette).is_none() && !s.hotkeys.contains_key("command_palette") && h.conflict(ctrl_k).is_none() {
            h.map.insert(Action::CommandPalette, Some(ctrl_k));
        }
        h
    }
    /// Store only bindings that differ from the defaults.
    pub fn to_settings(&self, s: &mut Settings) {
        s.hotkeys.clear();
        for &a in Action::ALL {
            let cur = self.get(a);
            if !same(cur, a.default_shortcut()) {
                s.hotkeys.insert(a.id().to_string(), cur.map(|k| Self::format(&k)).unwrap_or_default());
            }
        }
    }
    pub fn get(&self, a: Action) -> Option<KeyboardShortcut> {
        self.map.get(&a).copied().flatten()
    }
    /// Bind `a` to `ks` (None = unbound). Any other action using the same shortcut is unbound.
    pub fn set(&mut self, a: Action, ks: Option<KeyboardShortcut>) {
        if let Some(k) = ks {
            for (_, v) in self.map.iter_mut() {
                if same(*v, Some(k)) {
                    *v = None;
                }
            }
        }
        self.map.insert(a, ks);
    }
    pub fn reset(&mut self, a: Action) {
        self.set(a, a.default_shortcut());
    }
    pub fn reset_all(&mut self) {
        *self = Self::defaults();
    }
    /// Which action (if any) already uses this shortcut.
    pub fn conflict(&self, ks: KeyboardShortcut) -> Option<Action> {
        Action::ALL.iter().copied().find(|&a| same(self.get(a), Some(ks)))
    }
    /// Display text for menus ("Ctrl+B" or ""; "⌘B" on a Mac).
    pub fn text(&self, a: Action) -> String {
        self.get(a).map(|k| Self::show(&k)).unwrap_or_default()
    }
    /// The same as stored in settings: "Ctrl+B" on every system.
    pub fn chord(&self, a: Action) -> String {
        self.get(a).map(|k| Self::format(&k)).unwrap_or_default()
    }
    /// `chord` for an agent, which tells people what to press: "Cmd+B" on a Mac. `parse` reads both.
    pub fn spoken(&self, a: Action) -> String {
        let c = self.chord(a);
        #[cfg(target_os = "macos")]
        let c = c.replace("Ctrl+", "Cmd+").replace("Alt+", "Option+");
        c
    }
    /// How a chord reads on screen; `format` is how it is stored.
    #[cfg(windows)]
    pub fn show(ks: &KeyboardShortcut) -> String {
        Self::format(ks)
    }
    #[cfg(target_os = "macos")]
    pub fn show(ks: &KeyboardShortcut) -> String {
        crate::mac::keys::symbols(ks)
    }
    pub fn format(ks: &KeyboardShortcut) -> String {
        let mut s = String::new();
        if ks.modifiers.ctrl || ks.modifiers.command {
            s.push_str("Ctrl+");
        }
        if ks.modifiers.shift {
            s.push_str("Shift+");
        }
        if ks.modifiers.alt {
            s.push_str("Alt+");
        }
        s.push_str(ks.logical_key.name());
        s
    }
    pub fn parse(s: &str) -> Option<KeyboardShortcut> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let mut m = Modifiers::NONE;
        let mut key = None;
        for part in s.split('+') {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => m = m.plus(Modifiers::CTRL),
                "shift" => m = m.plus(Modifiers::SHIFT),
                "alt" => m = m.plus(Modifiers::ALT),
                #[cfg(target_os = "macos")]
                "option" | "opt" => m = m.plus(Modifiers::ALT),
                other => key = Key::from_name(other).or_else(|| Key::from_name(part.trim())),
            }
        }
        key.map(|k| KeyboardShortcut::new(m, k))
    }
    /// Consume matching shortcuts this frame, but for those the focused widget keeps (`ui::Keyboard`).
    pub fn poll(&self, ctx: &egui::Context) -> Vec<Action> {
        self.poll_pass(ctx, false)
    }
    /// Second pass, run *after* the panes are drawn: the clip clipboard keys, which the curve and node
    /// editors also claim while the pointer is over them (whoever is hovered wins, the timeline is the
    /// fallback).
    pub fn poll_late(&self, ctx: &egui::Context) -> Vec<Action> {
        self.poll_pass(ctx, true)
    }
    fn poll_pass(&self, ctx: &egui::Context, late: bool) -> Vec<Action> {
        let kb = crate::ui::keyboard(ctx);
        if kb == Keyboard::Text {
            return Vec::new();
        }
        if !late {
            restore_clipboard_keys(ctx);
        }
        // exact matching: a chord fits at most one binding, so declaration order is as good as any
        let mut out = Vec::new();
        // text selected in a label (a chat message, a log): Ctrl+C / Ctrl+X copy that text - egui does it
        // at the end of the frame - and must not also copy the selected clips over it
        let text_selected = ctx
            .plugin_opt::<egui::text_selection::LabelSelectionState>()
            .is_some_and(|p| p.lock().has_selection());
        ctx.input_mut(|i| {
            for &a in Action::ALL.iter().filter(|&&a| is_late(a) == late) {
                // (a widget with keys of its own has something selected too: a transcript's words)
                if !fires_with_text_selected(a, text_selected || kb == Keyboard::Own) {
                    continue;
                }
                if self.get(a).is_some_and(|ks| !kb.keeps(&ks) && consume_exact(i, &ks)) {
                    out.push(a);
                }
            }
            #[cfg(target_os = "macos")]
            self.poll_aliases(i, late, kb, &mut out);
        });
        // ws:timeline-tabs: egui reads every Tab press (Ctrl ones too) as "move focus", which put the
        // keyboard into a text field and blocked the next Ctrl+Tab. The panes aren't drawn yet: cancel it.
        // (Shift+arrow on a focused widget too: the command ran, the focus stays)
        if out.iter().any(|a| matches!(a, Action::NextTimeline | Action::PrevTimeline)) || (kb != Keyboard::Free && !out.is_empty()) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        out
    }
}

/// A text that names keys ("Zoom in (Ctrl+wheel)"), as this system writes them.
#[cfg(windows)]
pub fn words(s: &'static str) -> &'static str {
    s
}
#[cfg(target_os = "macos")]
pub fn words(s: &'static str) -> &'static str {
    crate::mac::keys::words_static(s)
}

/// `words` for a text put together at run time.
#[cfg(windows)]
pub fn words_of(s: String) -> String {
    s
}
#[cfg(target_os = "macos")]
pub fn words_of(s: String) -> String {
    crate::mac::keys::words(&s)
}

/// The key that removes what a pane has selected, taken from this frame's input: Delete, and on a Mac the
/// delete key (egui's Backspace) as well.
pub fn take_delete(i: &mut egui::InputState) -> bool {
    #[cfg(target_os = "macos")]
    if i.consume_key(Modifiers::NONE, Key::Backspace) {
        return true;
    }
    i.consume_key(Modifiers::NONE, Key::Delete)
}

#[cfg(target_os = "macos")]
impl Hotkeys {
    /// The Windows default of an action still on its Mac default (`mac::keys::alias`), unless it is bound.
    fn poll_aliases(&self, i: &mut egui::InputState, late: bool, kb: Keyboard, out: &mut Vec<Action>) {
        if !i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. })) {
            return;
        }
        for &a in Action::ALL.iter().filter(|&&a| is_late(a) == late && same(self.get(a), a.default_shortcut())) {
            let free = |ks: &KeyboardShortcut| !kb.keeps(ks) && self.conflict(*ks).is_none();
            if crate::mac::keys::alias(a).is_some_and(|ks| free(&ks) && consume_exact(i, &ks)) {
                out.push(a);
            }
        }
    }
}

/// Copy / Cut of clips stand aside while text is selected in a label: Ctrl+C then copies that text.
fn fires_with_text_selected(a: Action, text_selected: bool) -> bool {
    !(text_selected && matches!(a, Action::CopyClips | Action::CutClips))
}

/// Like `InputState::consume_shortcut`, but the pressed modifiers must equal the binding's
/// (`Modifiers::matches_exact`). egui's own matching is "logical" and ignores EXTRA Shift/Alt, which made
/// Shift+K fire Stop and Alt+E fire Extend Edit. Shifted punctuation is already a different logical key
/// (Shift+[ arrives as `{`), so nothing bound on it changes.
/// ponytail: a layout that needs Shift to type a bound key (German `/` = Shift+7) must rebind it -
/// ignore Shift for keys whose logical key differs from the physical one if that ever matters.
pub fn consume_exact(i: &mut egui::InputState, ks: &KeyboardShortcut) -> bool {
    let mut hit = false;
    i.events.retain(|e| {
        let m = !hit
            && matches!(e, egui::Event::Key { key, modifiers, pressed: true, .. }
                if *key == ks.logical_key && modifiers.matches_exact(ks.modifiers));
        hit |= m;
        !m
    });
    hit
}

// ---- ws:command-palette ----
/// Chords the app hard-codes ahead of, or instead of, the `Action` table - `Shift+S` (shape-tool cycle,
/// `ui::tools::handle_hotkeys`), `Ctrl+Y` (Redo alias, polled directly in `App::update`), `Escape`
/// (fullscreen exit while `self.fullscreen`), `Tab`/`Shift+Tab` (egui's own focus traversal) and
/// `Alt+Space` (Windows' system menu). A rebindable UI that let a user pick one of these would silently
/// lose it to whichever poll runs first - `conflict_all` reports them so the Hotkeys tab can say so.
/// The F1 cheat sheet lists these as "Keys outside the table", so the names say what the key does.
#[cfg(windows)]
pub const RESERVED: &'static [(&'static str, Modifiers, Key)] = &[
    ("Cycle shape tool", SHIFT, Key::S),
    ("Redo (alias)", CTRL, Key::Y),
    ("Exit fullscreen", NONE, Key::Escape),
    ("Next field", NONE, Key::Tab),
    ("Previous field", SHIFT, Key::Tab),
    ("Windows system menu", ALT, Key::Space),
];
/// On a Mac: no window menu, but the app and Window menus' own keys.
#[cfg(target_os = "macos")]
pub const RESERVED: &'static [(&'static str, Modifiers, Key)] = &[
    ("Cycle shape tool", SHIFT, Key::S),
    ("Redo (alias)", CTRL, Key::Y),
    ("Exit fullscreen", NONE, Key::Escape),
    ("Next field", NONE, Key::Tab),
    ("Previous field", SHIFT, Key::Tab),
    ("Quit Simple Editor", CMD, Key::Q),
    ("Close the tab or window", CMD, Key::W),
    ("Minimise the window", CMD, Key::M),
    ("Hide Simple Editor", CMD, Key::H),
    ("Next window", CMD, Key::Backtick),
];
/// The Command key itself, so these show as ⌘ (a binding of ours on the same chord shows its ⌃).
#[cfg(target_os = "macos")]
const CMD: Modifiers = Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: true, command: true };

/// Who already claims a chord: a bound `Action`, or one of the hard-coded `RESERVED` rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Action(Action),
    Fixed(&'static str),
}

impl Hotkeys {
    /// Every claimant of `ks`: a bound `Action` first (`conflict`), else a `RESERVED` row, else free
    /// (`None`) - the honest, whole-app view `Settings ▸ Hotkeys`'s rebind UI needs (`conflict` alone
    /// would let a user "successfully" bind a key that a hard-coded poll would still eat first).
    pub fn conflict_all(&self, ks: KeyboardShortcut) -> Option<Claim> {
        if let Some(a) = self.conflict(ks) {
            return Some(Claim::Action(a));
        }
        RESERVED
            .iter()
            .find(|&&(_, m, k)| canon(&KeyboardShortcut::new(m, k)) == canon(&ks))
            .map(|&(name, ..)| Claim::Fixed(name))
    }
}

/// `group()`'s sections in the order F1 and Settings ▸ Hotkeys show them: the menu bar's order, then
/// the rest.
pub const GROUPS: &[&str] = &[
    "File",
    "Edit",
    "Playback",
    "Marking",
    "Trimming",
    "Timeline",
    "Clip",
    "Add",
    "Audio",
    "Color",
    "Captions",
    "Viewer",
    "Panels & Pages",
    "Media",
    "Tools",
    "General",
];

/// Section an Action belongs to (one of `GROUPS`), for the F1 cheat sheet, Settings ▸ Hotkeys and the
/// `hotkeys.get` tool. Every Action has an arm; `group_covers_every_action` fails when a new one lands in
/// the `_ => "Other"` fallback, which is only there so a new variant still compiles.
pub fn group(a: Action) -> &'static str {
    use Action::*;
    match a {
        NewProject | OpenFile | OpenProject | Save | SaveProjectAs | ImportMedia | ImportFolder | ImportTimeline
        | ExportVideo | QuickExport | ExportLossless | ExportXml | ExportFrame | ExportMarkers | ScreenCapture
        | ScreenSnapshot | Voiceover | RestoreBackup | Settings | GoHome => "File",
        ExportRetrySoftware | ExportFindProblem | PlayLastExport => "File", // ws:forum-export
        Undo | Redo | CutClips | CopyClips | PasteClips | PasteInsert | PasteAtTop | PasteInPlace | CopyAttributes
        | PasteAttributes | Delete | RippleDelete | SelectAll | Deselect | SelectForward | SelectBackward
        | SelectAtPlayhead | Find => "Edit",
        PlayPause | Stop | ShuttleBack | ShuttleFwd | PlayInOut | LoopInOut | PlayAround | PlayToOut | FastReview
        | StepBack | StepForward | StepBack10 | StepFwd10 | PrevCut | NextCut | GoStart | GoEnd | PrevKeyframe
        | NextKeyframe | Fullscreen | MovieMode | AudioOnlyPreview | ToggleProxies => "Playback",
        MarkIn | MarkOut | MarkClip | ClearInOut | GoToIn | GoToOut | AddMarker | AddClipMarker => "Marking",
        SelectEditPoint | CycleEditSide | TrimLeft1 | TrimRight1 | TrimLeft10 | TrimRight10 | ExtendEdit | TrimTop
        | TrimTail | SlipLeft | SlipRight | ToggleTrimView => "Trimming",
        LiftInOut | ExtractInOut | TrimToInOut | RippleDeleteInOut | CloseGapAtPlayhead | JoinThroughEdit
        | SpliceInsert | OverwriteAtPlayhead | ZoomIn | ZoomOut | ZoomFit | ZoomToSelection | ToggleSnap | ToggleOverview
        | WaveformsSimple | WaveformsDetailed
        | AddVideoTrack | AddAudioTrack | RenameTrack | ToggleTrackLock | ToggleTrackRipple | ToggleTrackMagnetic
        | OpenParentSequence | RenderSelection | BakeSelection | ShapesToHtml => "Timeline",
        ToggleAutoCloseGaps | ToggleLinkedSelection | ToggleShowVideoTracks | ToggleShowAudioTracks => "Timeline",
        Split | DuplicateClips | ToggleEnabled | LinkToggle | NudgeLeft | NudgeRight | Retime | FreezeFrame
        | AddTransition | AddLastTransition | AddTransitionEnd | ApplyFlow | AutoReframe | SaveTemplate => "Clip",
        NestSequence | UnnestClip | MakeContainer | UnmakeContainer | ReplaceContainerMedia => "Clip",
        MulticamCreate | MulticamAngles | NextAngle | PrevAngle | MatchFrame | RevealInLibrary => "Clip",
        ReplaceWithLibrarySelection => "Clip",
        AddText | AddShape | AddAdjustment | AddMask | AddSubtitle | AddContainer => "Add",
        AutoCut | DetectBeats | SplitAtBeats | AutoDuck | Normalize | MatchLoudness | AddAudioVisualizer | ToggleKeepPitch => "Audio",
        AutoColor | ColorMatch | BypassGrade | CompareWipe | SaveStill => "Color",
        GetCaptions | TranscribeClip | ViewTranscript => "Captions",
        ToggleTranscript | RemoveFillers | ExportTranscript => "Captions",
        ViewerFit | AppendAtEnd | RippleOverwrite | CloseUp | PlaceOnTop | SourceTape => "Viewer",
        // (a shared variant never sits right before `=>`: `no_duplicate_*` count "Name =>" in this file)
        Workspace1 | Workspace2 | Workspace3 | Workspace4 | Workspace5 | Workspace6 | Workspace7 | Workspace8 | Workspace9 | MaximizePane | TogglePin
        | ToggleLayoutMode | ToggleLibrary | ToggleInspector | ToggleEffects | ToggleTransitions | ToggleCurves
        | ToggleSubtitles | TogglePlanner | ToggleMarkers | ToggleNodes | ToggleMixer | ToggleTools | ToggleSource
        | ToggleJobs | ToggleAssistant | ToggleScopes => "Panels & Pages",
        RelinkMedia | ConsolidateMedia | NewSubclip => "Media",
        ToolSelect | ToolText | ToolDraw | ToolMask | ToolMarker | ToolCut | ToolStretch | ToolSpacer => "Tools",
        ToolTrackForward | ToolTrackBackward | ToolRipple | ToolRolling | ToolSlip | ToolSlide | ToolPen | ToolHand
        | ToolZoom => "Tools",
        CommandPalette | CheatSheet | ShowWelcome | WhatsNew | ClearCaches => "General",
        // ---- ws:pages ----
        // ---- ws:timeline-surface ----
        // ---- ws:viewer-surface ----
        // ---- ws:library-surface ----
        // ---- ws:inspector-surface ----
        // ---- ws:side-panels ----
        // ---- ws:keys-actions ----
        // ---- ws:perf-baseline ----
        ToggleHud => "Playback",
        // ---- ws:pro-schema ----
        // ---- ws:play-decode-path ----
        // ---- ws:play-render-thread ----
        // ---- ws:play-source-monitor ----
        // ---- ws:export-audio-tracks ----
        // ---- ws:export-encoders ----
        // ---- ws:export-pipeline ----
        // ---- ws:interchange ----
        ExportEdl => "File",
        // ---- ws:assistant-pane ----
        AssistantAddSelection => "Panels & Pages",
        ToggleAssistantFollow => "Panels & Pages",
        // ---- ws:mcp-context ----
        AddComment => "Marking",
        // ---- ws:transcribe-islands ----
        // ---- ws:voice-input ----
        PushToTalk => "Panels & Pages",
        // ---- ws:docs-release ----
        // ---- ws:animator ----
        StackOverlays | ShowAnimations => "Clip",
        // ---- ws:html-layer ----
        AddHtmlLayer | AddHtmlScene | AddChatThread | AddForumThread | AddVideoComments | ImportHtml | SnapshotWeb | EditHtml | SaveHtmlToLibrary => "Add",
        // ---- ws:my-gallery ----
        SaveToGallery => "Clip",
        // ---- ws:shader-library ----
        // ---- ws:skills ----
        // ---- ws:online-library ----
        // ---- ws:browser-layer ----
        AddBrowser | ImportWebPage => "Add",
        BrowserFitPages | BrowserNextPage | RecordMouse | CursorWaypoints | CursorPress | SharpenZooms | PageMakeEditable => "Clip",
        // ---- ws:music-burn ----
        BurnDisc => "File",
        MakeVisualizerVideo | NewPlaylist => "Add",
        // ---- ws:ai-enhancer ----
        AiUpscale2Game | AiUpscale2Real | AiUpscale4Game | AiUpscale4Real => "Clip",
        // ---- ws:addon-demucs ----
        SeparateStems | SeparateStemsToTracks | RemoveVocals | KeepOnlyVocals => "Clip",
        // ---- ws:addon-sam2 ----
        ObjectMask | ObjectMaskTrack => "Clip",
        // ---- ws:addon-bg-removal ----
        RemoveBackgroundFast | RemoveBackgroundBest | RemoveBackgroundOff => "Clip",
        // ---- ws:perf-window ----
        PerfWindow => "Playback",
        // ---- ws:quick-export ----
        QuickExportAs => "File",
        // ---- ws:panels-multiscreen ----
        ResetPageLayout | ScreenSetup => "Panels & Pages",
        // ---- ws:timeline-tabs ----
        NextTimeline | PrevTimeline | NewTimeline | CloseTimeline => "Timeline",
        // ---- ws:gap-group-sync ----
        GroupClips | UngroupClips | SyncByAudio => "Clip",
        // ---- ws:zones-markers ----
        NextMarker | PrevMarker => "Marking",
        AddEffectZone => "Add",
        ExportSections => "File",
        // ---- feat/scripts-editor ----
        ToggleScriptEditor => "Panels & Pages",
        // ---- ws:parity-editing ----
        NudgeLeft10 | NudgeRight10 | SaveClipAsFile => "Clip",
        // ---- ws:parity-audio ----
        ToneGenerator => "Audio",
        // ---- ws:parity-io ----
        OpenStream | MediaProperties => "File",
        // ---- usability ----
        MoveEarlier | MoveLater => "Clip",
        AddToTimeline => "Media",
        // unreachable today (every variant has an arm above); a new variant compiles into "Other" and
        // `group_covers_every_action` names it.
        #[allow(unreachable_patterns)]
        _ => "Other",
    }
}

/// Every Action by `group`, sections in `GROUPS` order (an unknown group last), actions in table order.
pub fn grouped() -> Vec<(&'static str, Vec<Action>)> {
    let mut out: Vec<(&'static str, Vec<Action>)> = Vec::new();
    for &a in Action::ALL {
        let g = group(a);
        match out.iter_mut().find(|(name, _)| *name == g) {
            Some((_, v)) => v.push(a),
            None => out.push((g, vec![a])),
        }
    }
    out.sort_by_key(|(g, _)| GROUPS.iter().position(|x| x == g).unwrap_or(usize::MAX));
    out
}

/// Actions the curve and node editors also claim while the pointer is over them, so the timeline only
/// gets them if no pane wanted them. Delete (and the node editor's Ctrl+D) are here for the same reason
/// the clipboard keys are: the early pass runs BEFORE any pane is drawn, so a global Delete would eat the
/// key and remove the selected CLIPS while the user was deleting keyframes or nodes.
fn is_late(a: Action) -> bool {
    use Action::*;
    matches!(a, CopyClips | CutClips | PasteClips | PasteInPlace | Delete | RippleDelete | DuplicateClips)
}

/// egui-winit swallows the clipboard keys: Ctrl+C / Ctrl+X / Ctrl+V (and Ctrl+Alt+C/V, Shift+Delete,
/// Ctrl+Insert) arrive as `Event::Copy` / `Cut` / `Paste` with the key event *dropped*, so no shortcut
/// on those keys can ever match. Put the key events back. The clipboard event no longer says which key
/// produced it, so the modifiers decide - with Shift down a Cut is Windows' Shift+Delete (Ctrl+Shift+X
/// is nobody's shortcut). Callers skip this while a text field has focus, so text copy/paste is untouched.
fn restore_clipboard_keys(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        let m = i.modifiers;
        let cmd = m.ctrl || m.command;
        let mut keys: Vec<Key> = Vec::new();
        for e in &i.events {
            match e {
                #[cfg(windows)] // (on a Mac only ⌘X cuts, so this would turn ⇧⌘X into a ripple delete)
                egui::Event::Cut if m.shift => keys.push(Key::Delete),
                egui::Event::Cut if cmd => keys.push(Key::X),
                egui::Event::Copy if cmd => keys.push(Key::C),
                egui::Event::Paste(_) if cmd => keys.push(Key::V),
                _ => {}
            }
        }
        for key in keys {
            i.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A settings file whose hotkeys bind tools that left the timeline toolbar (Pen, Spacer, Track Select,
    /// Stretch, Marker) still loads and keeps those bindings: the tools are off the toolbar, not gone.
    #[test]
    fn old_hotkeys_for_tools_off_the_toolbar_still_load() {
        let json = r#"{"hotkeys": {"tool_pen": "Shift+P", "tool_spacer": "X", "tool_track_forward": "A",
            "tool_stretch": "", "tool_marker": "Shift+M", "tool_keyframe": "K"}}"#;
        let s: Settings = serde_json::from_str(json).expect("old settings load");
        let h = Hotkeys::from_settings(&s);
        assert!(same(h.get(Action::ToolPen), Some(KeyboardShortcut::new(SHIFT, Key::P))));
        assert!(same(h.get(Action::ToolSpacer), Some(KeyboardShortcut::new(NONE, Key::X))));
        assert!(same(h.get(Action::ToolTrackForward), Some(KeyboardShortcut::new(NONE, Key::A))));
        assert_eq!(h.get(Action::ToolStretch), None, "an unbound tool stays unbound");
        assert!(same(h.get(Action::ToolMarker), Some(KeyboardShortcut::new(SHIFT, Key::M))));
        // an id no build knows is ignored, and the file round-trips
        let mut back = Settings::default();
        h.to_settings(&mut back);
        assert_eq!(back.hotkeys.get("tool_pen").map(String::as_str), Some("Shift+P"));
        assert!(!back.hotkeys.contains_key("tool_keyframe"));
    }
    #[test]
    fn parse_format_roundtrip() {
        for &a in Action::ALL {
            if let Some(k) = a.default_shortcut() {
                let txt = Hotkeys::format(&k);
                assert!(same(Hotkeys::parse(&txt), Some(k)), "{txt}");
            }
        }
    }
    /// Feed the events egui-winit *actually* delivers for these chords (the raw key event is gone) and
    /// check the actions still fire - and in the late pass for the clip clipboard, so a hovered curve /
    /// node editor gets first refusal.
    #[test]
    fn clipboard_chords_survive_winit_translation() {
        let h = Hotkeys::defaults();
        let run = |ev: egui::Event, m: Modifiers| {
            let ctx = egui::Context::default();
            let raw = egui::RawInput { modifiers: m, events: vec![ev], ..Default::default() };
            let (mut early, mut late) = (Vec::new(), Vec::new());
            ctx.run(raw, |ctx| {
                early = h.poll(ctx);
                late = h.poll_late(ctx);
            });
            (early, late)
        };
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let ctrl_shift = Modifiers { shift: true, ..ctrl };
        for (ev, m, want) in [
            (egui::Event::Copy, ctrl, Action::CopyClips),
            (egui::Event::Cut, ctrl, Action::CutClips),
            (egui::Event::Paste("x".into()), ctrl, Action::PasteClips),
            (egui::Event::Paste("x".into()), ctrl_shift, Action::PasteInPlace),
        ] {
            let (early, late) = run(ev, m);
            assert!(early.is_empty(), "{want:?} must wait for the late pass, got {early:?}");
            assert_eq!(late, vec![want]);
        }
    }

    /// Text selected in a label (a chat message) + Ctrl+C copies just that text: the clip Copy / Cut do
    /// not also fire and put the clips' template JSON on the clipboard over it. (egui only makes a label
    /// selection from a real drag, so the live check is in notes.md; this pins the gate.)
    #[test]
    fn clip_copy_waits_while_text_is_selected() {
        for a in [Action::CopyClips, Action::CutClips] {
            assert!(!fires_with_text_selected(a, true) && fires_with_text_selected(a, false), "{a:?}");
        }
        for a in [Action::PasteClips, Action::Delete, Action::DuplicateClips] {
            assert!(fires_with_text_selected(a, true), "{a:?}");
        }
    }

    /// A pressed chord fires only the binding whose modifiers equal the pressed ones (egui's logical
    /// matching let Shift+K Stop, Alt+E Extend Edit and Shift+C pick the Cut tool).
    #[test]
    fn bindings_match_modifiers_exactly() {
        let h = Hotkeys::defaults();
        let press = |key: Key, m: Modifiers| {
            let ctx = egui::Context::default();
            let ev = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m };
            let raw = egui::RawInput { modifiers: m, events: vec![ev], ..Default::default() };
            let (mut early, mut late) = (Vec::new(), Vec::new());
            ctx.run(raw, |ctx| {
                early = h.poll(ctx);
                late = h.poll_late(ctx);
            });
            (early, late)
        };
        let ctrl = Modifiers { ctrl: true, command: true, ..NONE };
        for (key, m, want) in [
            (Key::K, NONE, vec![Action::Stop]),
            (Key::K, SHIFT, vec![]),
            (Key::E, ALT, vec![]),
            (Key::F, SHIFT, vec![]),
            (Key::C, SHIFT, vec![]),
            (Key::S, NONE, vec![Action::ToggleSnap]),
            (Key::N, NONE, vec![Action::ToolRolling]),
            (Key::Z, ctrl, vec![Action::Undo]),
            (Key::Z, Modifiers { shift: true, ..ctrl }, vec![Action::Redo]),
            (Key::ArrowLeft, SHIFT, vec![Action::StepBack10]),
            (Key::ArrowLeft, NONE, vec![Action::StepBack]),
        ] {
            assert_eq!(press(key, m).0, want, "{key:?} with {m:?}");
        }
        // Ctrl+D waits for the late pass, so a hovered node editor duplicates its nodes instead
        assert_eq!(press(Key::D, ctrl), (vec![], vec![Action::DuplicateClips]));
        // Resolve-style: Delete ripple-deletes, Backspace lifts - both late, so a hovered pane goes first
        assert_eq!(press(Key::Delete, NONE), (vec![], vec![Action::RippleDelete]));
        assert_eq!(press(Key::Backspace, NONE), (vec![], vec![Action::Delete]));
    }

    /// ws:timeline-tabs: Ctrl+Tab / Ctrl+Shift+Tab cycle the timeline tabs again and again. egui took each
    /// Tab as "move focus", so the first chord put the keyboard in a text field and the next one was ignored.
    #[test]
    fn ctrl_tab_cycles_repeatedly_without_moving_focus() {
        let h = Hotkeys::defaults();
        let ctx = egui::Context::default();
        let ctrl = Modifiers { ctrl: true, command: true, ..NONE };
        let mut text = String::new();
        let mut got = Vec::new();
        for m in [ctrl, Modifiers { shift: true, ..ctrl }, ctrl] {
            let ev = egui::Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: m };
            let raw = egui::RawInput { modifiers: m, events: vec![ev], ..Default::default() };
            let _ = ctx.run(raw, |ctx| {
                got.extend(h.poll(ctx));
                egui::CentralPanel::default().show(ctx, |ui| ui.text_edit_singleline(&mut text));
            });
        }
        assert_eq!(got, vec![Action::NextTimeline, Action::PrevTimeline, Action::NextTimeline]);
        assert!(!ctx.wants_keyboard_input(), "no text field took the keyboard");
    }

    /// One frame with `key` pressed and `body` drawn after the poll, as the app does it.
    fn key_frame(ctx: &egui::Context, key: Option<Key>, m: Modifiers, body: &mut dyn FnMut(&mut egui::Ui)) -> Vec<Action> {
        let press = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m };
        let raw = egui::RawInput { modifiers: m, events: key.map(press).into_iter().collect(), ..Default::default() };
        let mut got = Vec::new();
        let _ = ctx.run(raw, |ctx| {
            got = Hotkeys::defaults().poll(ctx);
            egui::CentralPanel::default().show(ctx, |ui| body(ui));
        });
        got
    }

    /// After Tab reached a button the shortcuts still work (one Tab used to switch them all off); only the
    /// button's own keys (Space, Enter, the bare arrows) stay with it.
    #[test]
    fn shortcuts_work_after_tab() {
        let ctx = egui::Context::default();
        let (mut clicks, mut focus) = (0, false);
        let mut body = |ui: &mut egui::Ui| {
            let r = ui.button("a");
            clicks += r.clicked() as u32;
            focus = r.has_focus();
            let _ = ui.button("b");
        };
        let _ = key_frame(&ctx, Some(Key::Tab), NONE, &mut body);
        assert_eq!(key_frame(&ctx, Some(Key::I), NONE, &mut body), [Action::MarkIn]);
        assert_eq!(key_frame(&ctx, Some(Key::Space), NONE, &mut body), [], "Space is the button's");
        let _ = key_frame(&ctx, Some(Key::Enter), NONE, &mut body);
        assert_eq!(key_frame(&ctx, Some(Key::ArrowRight), SHIFT, &mut body), [Action::StepFwd10]);
        assert_eq!(key_frame(&ctx, None, NONE, &mut body), []);
        assert!(ctx.wants_keyboard_input() && !crate::ui::typing(&ctx));
        // the arrow walks on to the next button instead of moving the playhead
        assert_eq!(key_frame(&ctx, Some(Key::ArrowDown), NONE, &mut body), []);
        assert_eq!(key_frame(&ctx, None, NONE, &mut body), []);
        assert_eq!((clicks, focus), (2, false), "Space and Enter pressed it, Down left it");
    }

    /// The key capture of Settings ▸ Hotkeys (a focused label), a text box and a number are typing: the
    /// poll stays empty.
    #[test]
    fn rebind_capture_stays_quiet() {
        let (mut text, mut v) = (String::new(), 0.0);
        let mut label = |ui: &mut egui::Ui| ui.strong("Press keys").request_focus();
        let mut edit = |ui: &mut egui::Ui| ui.text_edit_singleline(&mut text).request_focus();
        let mut number = |ui: &mut egui::Ui| ui.add(egui::DragValue::new(&mut v)).request_focus();
        let bodies: [&mut dyn FnMut(&mut egui::Ui); 3] = [&mut label, &mut edit, &mut number];
        for body in bodies {
            let ctx = egui::Context::default();
            let _ = key_frame(&ctx, None, NONE, body);
            for key in [Key::I, Key::Space, Key::S] {
                assert_eq!(key_frame(&ctx, Some(key), NONE, body), []);
            }
        }
    }

    #[test]
    fn no_duplicate_defaults() {
        let mut seen = std::collections::HashSet::new();
        for &a in Action::ALL {
            if let Some(k) = a.default_shortcut() {
                assert!(seen.insert(Hotkeys::format(&k)), "duplicate default {}", Hotkeys::format(&k));
            }
        }
    }

    // ---- ws:command-palette ----

    #[test]
    fn reserved_chords_are_free() {
        for &a in Action::ALL {
            let Some(k) = a.default_shortcut() else { continue };
            for &(name, m, key) in RESERVED {
                assert!(
                    canon(&k) != canon(&KeyboardShortcut::new(m, key)),
                    "{:?}'s default {} collides with the reserved chord '{name}'",
                    a,
                    Hotkeys::format(&k)
                );
            }
        }
    }

    #[test]
    fn conflict_all_sees_reserved_and_actions() {
        let h = Hotkeys::defaults();
        // bare S is a normal, rebindable binding now; N is the Rolling Edit tool
        assert_eq!(h.conflict_all(KeyboardShortcut::new(NONE, Key::S)), Some(Claim::Action(Action::ToggleSnap)));
        assert_eq!(h.conflict_all(KeyboardShortcut::new(NONE, Key::N)), Some(Claim::Action(Action::ToolRolling)));
        assert_eq!(h.conflict_all(KeyboardShortcut::new(SHIFT, Key::S)), Some(Claim::Fixed("Cycle shape tool")));
        assert_eq!(h.conflict_all(KeyboardShortcut::new(CTRL, Key::Y)), Some(Claim::Fixed("Redo (alias)")));
        assert_eq!(h.conflict_all(KeyboardShortcut::new(NONE, Key::Backspace)), Some(Claim::Action(Action::Delete)));
        assert_eq!(h.conflict_all(KeyboardShortcut::new(NONE, Key::Escape)), Some(Claim::Fixed("Exit fullscreen")));
        // a bound action's own chord resolves to Claim::Action, checked ahead of RESERVED
        assert_eq!(h.conflict_all(KeyboardShortcut::new(CTRL, Key::Z)), Some(Claim::Action(Action::Undo)));
        // a genuinely free chord is neither
        assert_eq!(h.conflict_all(KeyboardShortcut::new(CTRL_ALT, Key::F9)), None);
    }

    #[test]
    fn no_duplicate_action_declarations_across_wave1_and_wave2() {
        // compile-time proxy for the audit-fixed blocker: this ws is the sole declaration site for
        // ToggleLayoutMode/ShowWelcome (ws:layout-modes-onboarding, wave 2, may only consume them via
        // ACT_HANDLERS) - a second `actions!` row for either identifier here is a duplicate-variant
        // compile error, so this just pins that today's file has exactly one declaration of each.
        let src = include_str!("hotkeys.rs");
        for name in ["ToggleLayoutMode", "ShowWelcome"] {
            let decl = format!("{name} =>");
            assert_eq!(
                src.matches(decl.as_str()).count(),
                1,
                "{name} must be declared exactly once in hotkeys.rs (found {})",
                src.matches(decl.as_str()).count()
            );
        }
    }

    /// Every Action has a real section (none falls into "Other"), and every section has something in it.
    #[test]
    fn group_covers_every_action() {
        for &a in Action::ALL {
            assert!(GROUPS.contains(&group(a)), "{a:?} is in '{}', not one of GROUPS - give it an arm", group(a));
        }
        let g = grouped();
        assert_eq!(g.iter().map(|(name, _)| *name).collect::<Vec<_>>(), GROUPS, "every group used, in GROUPS order");
        assert_eq!(g.iter().map(|(_, v)| v.len()).sum::<usize>(), Action::ALL.len());
    }

    // ---- ws:layout-modes-onboarding ----
    /// The audit-fix-2 guard from this side: the two shared variants this workstream CONSUMES exist
    /// exactly once crate-wide (declared by command-palette), this workstream's own rows exist exactly
    /// once each, and their chords are the keymap's (Alt+1..6 = the pages, backtick, the rest unbound) -
    /// with `no_duplicate_defaults` above still green over the whole table.
    #[test]
    fn no_duplicate_hotkey_rows_for_shared_actions() {
        let src = include_str!("hotkeys.rs");
        for name in
            ["ToggleLayoutMode", "ShowWelcome", "Workspace1", "Workspace6", "MaximizePane", "TogglePin", "ToggleSource"]
        {
            let decl = format!("{name} =>");
            assert_eq!(src.matches(decl.as_str()).count(), 1, "{name} must be declared exactly once");
        }
        // pages 7-9 (Export, then user pages) have actions too, unbound by default so the user picks the chord
        for a in [Action::Workspace7, Action::Workspace8, Action::Workspace9] {
            assert_eq!(Hotkeys::defaults().chord(a), "", "{a:?} is unbound by default");
        }
        assert_eq!(Action::Workspace7.label(), "Export page");
        let h = Hotkeys::defaults();
        assert_eq!(h.chord(Action::ToggleLayoutMode), "", "ws:pages: the Dynamic/Granular chord left the UI");
        assert_eq!(h.chord(Action::ShowWelcome), "");
        use Action::{Workspace1, Workspace2, Workspace3, Workspace4, Workspace5, Workspace6};
        let labels = [Workspace1, Workspace2, Workspace3, Workspace4, Workspace5, Workspace6].map(|a| a.label());
        assert_eq!(labels.map(|l| l.trim_end_matches(" page")), crate::ui::layout::PAGES[..6], "Alt+N is the Nth page");
        // a page action can be rebound, including Export (slot 7) - e.g. onto Alt+7
        let mut s = Settings::default();
        s.hotkeys.insert("workspace_7".into(), "Alt+7".into());
        s.hotkeys.insert("workspace_6".into(), "Alt+0".into());
        let rebound = Hotkeys::from_settings(&s);
        assert_eq!(
            (rebound.chord(Action::Workspace1), rebound.chord(Action::Workspace6)),
            ("Alt+1".into(), "Alt+0".into())
        );
        assert_eq!(rebound.chord(Action::Workspace7), "Alt+7", "the Export page takes a chord");
        for (a, want) in [
            (Action::Workspace1, "Alt+1"),
            (Action::Workspace2, "Alt+2"),
            (Action::Workspace3, "Alt+3"),
            (Action::Workspace4, "Alt+4"),
            (Action::Workspace5, "Alt+5"),
            (Action::Workspace6, "Alt+6"),
            // `Hotkeys::format` uses `Key::name()` (not `symbol_or_name()`), same as every other
            // punctuation-key action in this table (TrimLeft1's "[" shows as "OpenBracket", etc.) -
            // matching existing behaviour, not a new inconsistency introduced here.
            (Action::MaximizePane, "Backtick"),
            (Action::TogglePin, ""),
            (Action::ToggleSource, ""),
        ] {
            assert_eq!(h.chord(a), want, "{a:?}");
        }
        // the frozen keymap's own reasoning: Alt+N must not fire the Ctrl+N pane toggles, and vice versa
        assert_eq!(h.conflict(KeyboardShortcut::new(ALT, Key::Num1)), Some(Action::Workspace1));
        assert_eq!(h.conflict(KeyboardShortcut::new(CTRL, Key::Num1)), Some(Action::ToggleLibrary));
        assert_eq!(
            h.conflict_all(KeyboardShortcut::new(NONE, Key::Backtick)),
            Some(Claim::Action(Action::MaximizePane))
        );
    }
}
